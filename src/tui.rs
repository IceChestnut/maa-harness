use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use maa_harness::{
    Result,
    activity::Status,
    agent::{Offline, Session},
};
use ratatui::{
    Frame,
    layout::{
        Constraint::{Length, Min},
        Layout,
    },
    style::{Color, Stylize},
    text::Line,
    widgets::{Block, Paragraph, Wrap},
};
use std::{
    io::{self, IsTerminal},
    time::{Duration, Instant},
};

const MINT: Color = Color::Rgb(98, 224, 187);
const GOLD: Color = Color::Rgb(248, 193, 109);
const DIM: Color = Color::Rgb(143, 163, 188);

#[derive(Default)]
struct Screen {
    session: Session,
    selected: usize,
    paused: bool,
}

impl Screen {
    fn tick(&mut self) -> Result<()> {
        self.session.advance(&mut Offline)?;
        self.selected = self.session.events.len().saturating_sub(1);
        Ok(())
    }

    fn key(&mut self, code: KeyCode) -> Result<bool> {
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return Ok(false),
            KeyCode::Char('r') => *self = Self::default(),
            KeyCode::Char(' ') => self.paused = !self.paused,
            KeyCode::Char('n') => {
                self.paused = true;
                self.tick()?;
            }
            KeyCode::Up | KeyCode::Down => {
                self.paused = true;
                let end = self.session.events.len().saturating_sub(1);
                self.selected = if code == KeyCode::Up {
                    self.selected.saturating_sub(1)
                } else {
                    (self.selected + 1).min(end)
                };
            }
            _ => {}
        }
        Ok(true)
    }

    fn draw(&self, f: &mut Frame) {
        let area = f.area();
        if area.width < 74 || area.height < 22 {
            f.render_widget(
                Paragraph::new("请放大终端至 74 × 22 以上 · Q 退出").wrap(Wrap::default()),
                area,
            );
            return;
        }
        let [top, body, keys] = Layout::vertical([Length(2), Min(1), Length(2)]).areas(area);
        let [left, right] = Layout::horizontal([Length(34), Min(1)]).areas(body);
        let [progress, timeline] = Layout::vertical([Length(6), Min(1)]).areas(left);
        let game = &self.session.game;
        let events = &self.session.events;
        let mode = match self.session.outcome() {
            Some("completed") => "演练完成",
            Some(_) => "已停止",
            None if self.paused => "单步",
            None => "执行中",
        };
        f.render_widget(
            Line::from(vec![
                " MAA HARNESS  ".bold().fg(MINT),
                "DRY RUN   /   ".fg(DIM),
                "离线演练   ".bold(),
                format!("{mode}   ·   {} 步", events.len()).fg(GOLD),
            ]),
            top,
        );
        let mut rows = Vec::new();
        for (name, stage) in &game.state.stages {
            let label = match stage.status {
                Status::Pending => "等待",
                Status::InProgress => "重试",
                Status::Cleared3star => "三星",
                Status::FailedBlocked => "已阻止",
            };
            rows.push(Line::from(vec![
                format!("  {name}   ").bold(),
                label.fg(if label == "三星" { MINT } else { GOLD }),
                format!("     尝试 {}/3", stage.attempts).fg(DIM),
            ]));
        }
        let farm = if game.state.daily_config_switched {
            "EV-2"
        } else {
            "1-7"
        };
        rows.push(Line::from(format!("  模拟日常   {farm}")).fg(DIM));
        f.render_widget(Paragraph::new(rows).block(panel("进度")), progress);
        let lines: Vec<Line> = events
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let row = Line::from(format!(" {:02}  {}", e.step, e.tool_name));
                if i == self.selected {
                    row.black().bg(MINT).bold()
                } else {
                    row.fg(DIM)
                }
            })
            .collect();
        f.render_widget(Paragraph::new(lines).block(panel("工具调用")), timeline);
        let mut details = vec![];
        if let Some(e) = events.get(self.selected) {
            details.push(Line::from(format!(" {:02} · {}", e.step, e.tool_name)).bold());
            details.push(Line::from(if e.guardrail_passed {
                " 检查通过".fg(MINT)
            } else {
                " 已拦截".red()
            }));
            details.push(Line::from(" "));
            details.push(Line::from(" 请求参数").fg(DIM));
            details.push(Line::from(e.arguments.to_string()));
            details.push(Line::from(" "));
            details.push(Line::from(" 工具结果").fg(DIM));
            let value = e.result_summary.to_string();
            details.push(Line::from(if value.contains("failed_") {
                value.fg(GOLD)
            } else {
                value.fg(MINT)
            }));
        } else {
            details.push(Line::from("正在准备活动数据…"));
        }
        f.render_widget(
            Paragraph::new(details)
                .wrap(Wrap { trim: false })
                .block(panel("事件详情")),
            right,
        );
        f.render_widget(
            Paragraph::new("\n Space 暂停/继续   N 单步   ↑↓ 查看   R 重演   Q 退出").fg(DIM),
            keys,
        );
    }
}

fn panel(title: &str) -> Block<'static> {
    Block::bordered()
        .title(format!(" {title} "))
        .border_style(Color::Rgb(70, 91, 118))
}

pub fn show() -> Result<()> {
    if !io::stdout().is_terminal() || !io::stdin().is_terminal() {
        return Err("tui 需要交互终端。批处理请用 run --dry-run".into());
    }
    let mut terminal = ratatui::init();
    let result = (|| -> Result<()> {
        let mut screen = Screen::default();
        let delay = Duration::from_millis(950);
        let mut next = Instant::now();
        loop {
            let running = !screen.paused && screen.session.outcome().is_none();
            if running && Instant::now() >= next {
                screen.tick()?;
                next = Instant::now() + delay;
            }
            terminal.draw(|f| screen.draw(f))?;
            if running && !event::poll(next.saturating_duration_since(Instant::now()))? {
                continue;
            }
            if let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
            {
                if (k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL))
                    || !screen.key(k.code)?
                {
                    break;
                }
                next = Instant::now() + delay;
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn step_inspect_and_restart() {
        let mut s = Screen::default();
        for _ in 0..8 {
            s.key(KeyCode::Char('n')).unwrap();
        }
        assert_eq!(s.session.outcome(), Some("completed"));
        for _ in 0..5 {
            s.key(KeyCode::Up).unwrap();
        }
        let mut terminal = Terminal::new(TestBackend::new(100, 26)).unwrap();
        terminal.draw(|f| s.draw(f)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("failed_2star"));
        assert!(text.contains("10001"));
        s.key(KeyCode::Char('r')).unwrap();
        assert!(s.session.events.is_empty());
        assert!(s.key(KeyCode::Char('q')).is_ok_and(|active| !active));
    }
}
