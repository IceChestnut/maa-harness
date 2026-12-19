mod evaluation;
mod history;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use maa_harness::{
    Result,
    activity::{MAX_ATTEMPTS, Status},
    agent::{Event as Step, Offline, Session},
    matching,
    reserves::{self, Period, Plan},
    tools::Scenario,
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
    box_index: Option<usize>,
    farm: Option<Plan>,
    history: Option<history::History>,
    evaluation: Option<evaluation::Inspector>,
    paused: bool,
}

impl Screen {
    fn tick(&mut self) -> Result<()> {
        self.session.advance(&mut Offline)?;
        self.selected = self.session.events.len().saturating_sub(1);
        Ok(())
    }

    fn key(&mut self, code: KeyCode) -> Result<bool> {
        let code = match code {
            KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
            other => other,
        };
        if let Some(view) = &mut self.evaluation {
            match code {
                KeyCode::Char('q') => return Ok(false),
                KeyCode::Char('e') | KeyCode::Esc => self.evaluation = None,
                _ => view.navigate(code)?,
            }
            return Ok(true);
        }
        if let Some(history) = &mut self.history {
            match code {
                KeyCode::Char('q') => return Ok(false),
                KeyCode::Char('t') | KeyCode::Esc => self.history = None,
                _ => history.navigate(code),
            }
            return Ok(true);
        }
        if let Some(plan) = &self.farm {
            match code {
                KeyCode::Esc | KeyCode::Char('p') => self.farm = None,
                KeyCode::Tab => {
                    let next = match plan.period {
                        Period::Event => Period::Off,
                        Period::Off => Period::Event,
                    };
                    self.farm = Some(reserves::plan(reserves::DEMO, Some(next))?);
                }
                KeyCode::Char('q') => return Ok(false),
                _ => {}
            }
            return Ok(true);
        }
        if let Some(i) = self.box_index {
            match code {
                KeyCode::Esc | KeyCode::Char('b') => self.box_index = None,
                KeyCode::Up => self.box_index = Some(i.saturating_sub(1)),
                KeyCode::Down => {
                    self.box_index = Some((i + 1).min(matching::demo().plans.len() - 1))
                }
                KeyCode::Char('q') => return Ok(false),
                _ => {}
            }
            return Ok(true);
        }
        match code {
            KeyCode::Char('e') => {
                self.paused = true;
                self.evaluation = Some(evaluation::Inspector::demo()?);
            }
            KeyCode::Char('t') => {
                self.paused = true;
                self.history = Some(history::History::demo()?);
            }
            KeyCode::Char('p') => {
                self.paused = true;
                self.farm = Some(reserves::plan(reserves::DEMO, None)?);
            }
            KeyCode::Char('b') => {
                self.paused = true;
                self.box_index = Some(0);
            }
            KeyCode::Char('q') | KeyCode::Esc => return Ok(false),
            KeyCode::Char(key @ ('1' | '2' | '3' | 'r')) => {
                let scenario = match key {
                    '1' => Scenario::Retry,
                    '2' => Scenario::NoSanity,
                    '3' => Scenario::Defeat,
                    _ => self.session.game.scenario,
                };
                *self = Self::default();
                self.session.game.scenario = scenario;
            }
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
        if let Some(view) = &self.evaluation {
            view.draw(f);
            return;
        }
        if let Some(history) = &self.history {
            history.draw(f);
            return;
        }
        if let Some(plan) = &self.farm {
            draw_farm(f, plan);
            return;
        }
        if let Some(i) = self.box_index {
            draw_box(f, i);
            return;
        }
        let [top, body, keys] = Layout::vertical([Length(2), Min(1), Length(2)]).areas(area);
        let [left, right] = Layout::horizontal([Length(34), Min(1)]).areas(body);
        let [progress, timeline] = Layout::vertical([Length(6), Min(1)]).areas(left);
        let game = &self.session.game;
        let events = &self.session.events;
        let scenario = match game.scenario {
            Scenario::Retry => "换作业",
            Scenario::NoSanity => "理智不足",
            Scenario::Defeat => "连续失败",
        };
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
                format!("{scenario}   ").bold(),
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
                label.fg(if stage.status == Status::Cleared3star {
                    MINT
                } else {
                    GOLD
                }),
                format!("     尝试 {}/{MAX_ATTEMPTS}", stage.attempts).fg(DIM),
            ]));
        }
        let farm = if game.state.daily_config_switched {
            game.state.target_farm_stage.as_str()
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
            let (note, color) = explain(e);
            details.push(Line::from(note).fg(color));
            details.push(Line::from(" "));
            details.push(Line::from(" 请求参数").fg(DIM));
            details.push(Line::from(e.arguments.to_string()));
            details.push(Line::from(" "));
            details.push(Line::from(" 工具结果").fg(DIM));
            if let Some(plans) = e.result_summary["copilots"].as_array() {
                for p in plans {
                    let team: Vec<_> = p["team"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str())
                        .collect();
                    details.push(
                        Line::from(format!(
                            " {}  {} 分  {}",
                            p["id"].as_str().unwrap_or("?"),
                            p["rating"],
                            team.join(" + ")
                        ))
                        .fg(color),
                    );
                }
            } else {
                details.push(Line::from(e.result_summary.to_string()).fg(color));
            }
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
            Paragraph::new(" 1 换作业  2 理智不足  3 连续失败  B 阵容  P 备料  T 时间线  E 评测\n Space 暂停/继续   N 单步   ↑↓ 查看   R 重演   Q 退出").fg(DIM),
            keys,
        );
    }
}

fn draw_farm(f: &mut Frame, plan: &Plan) {
    use crate::farm_report::{period, quantity, reason};
    let [top, body, keys] = Layout::vertical([Length(3), Min(1), Length(2)]).areas(f.area());
    let [left, right] = Layout::horizontal([Length(33), Min(1)]).areas(body);
    let [goals, chips] = Layout::vertical([Min(10), Length(7)]).areas(left);
    let stage = plan.decision.stage.as_deref().unwrap_or("暂不切换");
    f.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                " 养成储备   ".bold().fg(MINT),
                period(plan.period).bold(),
                format!("   /   {stage}   {}", reason(plan)).fg(GOLD),
            ]),
            Line::from(" 独立合成样本 · 只规划，不消耗资源").fg(DIM),
        ]),
        top,
    );
    let mut rows = Vec::new();
    for g in &plan.goals {
        let goal = if g.baseline {
            "精二 20"
        } else {
            "作业专项"
        };
        rows.push(
            Line::from(format!(
                " {}  E{} Lv{} → {goal}",
                g.name,
                quantity(g.elite),
                quantity(g.level)
            ))
            .fg(MINT),
        );
        let reason = if g.copilots.is_empty() {
            "长期储备".to_string()
        } else {
            format!("作业 {}", g.copilots.join(" / "))
        };
        rows.push(Line::from(format!("   {reason}")).fg(DIM));
    }
    f.render_widget(Paragraph::new(rows).block(panel("备料顺序")), goals);
    let queue: Vec<_> = plan
        .chip_queue
        .iter()
        .map(|item| {
            let n = &plan.needs[item];
            Line::from(format!(
                " {} × {}  ·  {}",
                item,
                quantity(n.missing),
                n.first_for.as_deref().unwrap_or("?")
            ))
            .fg(GOLD)
        })
        .collect();
    f.render_widget(Paragraph::new(queue).block(panel("无活动期补芯片")), chips);
    let mut materials = vec![Line::from(" 材料             需求    库存    缺口").fg(DIM)];
    for (item, n) in &plan.needs {
        let tone = if plan.decision.item.as_ref() == Some(item) {
            GOLD
        } else if n.missing == Some(0) {
            DIM
        } else {
            MINT
        };
        let name = if n.craft {
            format!("{item}*")
        } else {
            item.clone()
        };
        let width = Line::from(name.as_str()).width();
        materials.push(
            Line::from(format!(
                " {name}{}{:>8}{:>8}{:>8}",
                " ".repeat(13usize.saturating_sub(width)),
                n.required,
                quantity(n.stock),
                quantity(n.missing)
            ))
            .fg(tone),
        );
    }
    f.render_widget(Paragraph::new(materials).block(panel("共享库存")), right);
    f.render_widget(
        Paragraph::new(
            " Tab 切换时段   P / Esc 返回   Q 退出\n * 成品缺口已展开为合成原料，勿重复计算",
        )
        .fg(DIM),
        keys,
    );
}

fn draw_box(f: &mut Frame, index: usize) {
    use crate::box_report::{describe, status};
    use matching::Status as Fit;
    let report = matching::demo();
    let [header, body, keys] = Layout::vertical([Length(2), Min(1), Length(2)]).areas(f.area());
    let [left, right] = Layout::horizontal([Length(31), Min(1)]).areas(body);
    let [slots, training] = Layout::vertical([Min(8), Length(10)]).areas(right);
    f.render_widget(
        Line::from(vec![
            " MAA HARNESS  ".bold().fg(MINT),
            "BOX   /   合成样本   ·   演练已暂停".fg(DIM),
        ]),
        header,
    );
    let rows: Vec<_> = report
        .plans
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let label = Line::from(format!(
                " {}  {}  {:>3}  {}",
                p.stage,
                p.id,
                p.rating,
                status(p.status)
            ));
            if i == index {
                label.black().bg(MINT).bold()
            } else {
                label.fg(match p.status {
                    Fit::Ready => MINT,
                    Fit::Unknown => GOLD,
                    Fit::Blocked => DIM,
                })
            }
        })
        .collect();
    f.render_widget(
        Paragraph::new(rows).block(panel("关卡   作业   分   匹配")),
        left,
    );
    let p = &report.plans[index];
    let mut details = Vec::new();
    for (i, slot) in p.slots.iter().enumerate() {
        for c in slot {
            let selected = p.team.get(i) == Some(&c.name);
            let (note, tone) = if !c.gaps.is_empty() {
                (describe(&c.gaps), GOLD)
            } else if selected {
                ("选用".into(), MINT)
            } else {
                ("符合要求".into(), DIM)
            };
            details.push(Line::from(format!(" {}  {}   {note}", i + 1, c.name)).fg(tone));
        }
    }
    if p.slot_conflict {
        details.push(Line::from("位置冲突 · 同一干员不能重复上阵").fg(GOLD));
    }
    f.render_widget(
        Paragraph::new(details)
            .wrap(Wrap { trim: false })
            .block(panel(&format!("{} · 位置与候选", p.id))),
        slots,
    );
    let mut gains = Vec::new();
    for t in &report.training {
        gains.push(
            Line::from(format!(
                " {}   +{} 份作业   {} 关",
                t.name,
                t.unlocks.len(),
                t.stages.len()
            ))
            .fg(MINT)
            .bold(),
        );
        for u in &t.unlocks {
            gains.push(Line::from(format!(
                "   {}  {}  {}",
                u.stage,
                u.id,
                describe(&u.gaps)
            )));
        }
    }
    f.render_widget(Paragraph::new(gains).block(panel("单人养成收益")), training);
    f.render_widget(
        Paragraph::new(
            " ↑↓ 查看作业   B / Esc 返回   Q 退出\n ? 表示资料未知，待核实的作业不会执行",
        )
        .fg(DIM),
        keys,
    );
}

fn explain(step: &Step) -> (&'static str, Color) {
    if !step.guardrail_passed {
        return ("已拦截 · 未执行", Color::Red);
    }
    match step.tool_name.as_str() {
        "detect_active_event" => ("读取活动与目标关卡", MINT),
        "fetch_copilots" => ("筛选候选作业，排除已尝试的编号", MINT),
        "run_maa_copilot" => match step.result_summary["outcome"].as_str() {
            Some("cleared_3star") => ("三星通过 · 解锁下一步", MINT),
            Some("no_sanity") => ("理智不足 · 暂停且不计尝试次数", GOLD),
            Some("failed_2star") => ("两星未达标 · 换一份作业", GOLD),
            _ => ("作战失败 · 检查重试上限", GOLD),
        },
        "notify_and_halt" => ("达到重试上限 · 模拟通知并停止", GOLD),
        _ => ("已验证目标三星 · 仅模拟切换", MINT),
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

    fn assert_detail(term: &mut Terminal<TestBackend>, screen: &Screen, expected: &str) {
        // Inspect the full frame. The backend diff skips cells covered by wide glyphs.
        let frame = term.draw(|f| screen.draw(f)).unwrap();
        let right: Vec<String> = frame
            .buffer
            .content()
            .as_chunks::<74>()
            .0
            .iter()
            .map(|row| row[30..].iter().map(|cell| cell.symbol().trim()).collect())
            .collect();
        assert!(
            right.iter().any(|row| row.contains(expected)),
            "{expected} in {right:?}"
        );
    }

    #[test]
    fn evaluation_compares_strategies_and_preserves_playback() {
        let mut s = Screen::default();
        s.tick().unwrap();
        let mut term = Terminal::new(TestBackend::new(74, 22)).unwrap();
        for (key, labels) in [
            (KeyCode::Char('E'), ["活动切换与芯片轮换", "满理智"]),
            (KeyCode::Down, ["小理智池与稀疏上线", "-960"]),
            (KeyCode::Tab, ["7天", "-6720"]),
            (KeyCode::Tab, ["30天", "-28800"]),
        ] {
            s.key(key).unwrap();
            let frame = term.draw(|f| s.draw(f)).unwrap();
            let text: String = frame
                .buffer
                .content()
                .iter()
                .map(|c| c.symbol().trim())
                .collect();
            for label in labels {
                assert!(text.contains(label), "{label} in {text}");
            }
        }
        assert!(s.key(KeyCode::Esc).unwrap());
        assert!(s.paused);
        assert_eq!(s.session.events.len(), 1);
    }

    #[test]
    fn task_view_preserves_timeline_selection() {
        let mut s = Screen::default();
        let mut term = Terminal::new(TestBackend::new(74, 22)).unwrap();
        for (key, expected) in [
            (KeyCode::Char('t'), "每日刷新"),
            (KeyCode::End, "上线建议1-7"),
            (KeyCode::Tab, "缺口变化"),
            (KeyCode::Down, "先锋芯片组·刷取·已补齐"),
            (KeyCode::Tab, "上线建议1-7"),
        ] {
            s.key(key).unwrap();
            assert_detail(&mut term, &s, expected);
        }
        assert!(s.paused);
        assert!(s.session.events.is_empty());
    }

    #[test]
    fn timeline_navigation_preserves_the_paused_session() {
        let mut s = Screen::default();
        s.tick().unwrap();
        s.key(KeyCode::Char('T')).unwrap();
        assert!(s.paused);
        let mut term = Terminal::new(TestBackend::new(74, 22)).unwrap();
        for (key, expected) in [
            (KeyCode::Home, "游戏日2026-12-16周三·每日刷新"),
            (KeyCode::Down, "上线建议EV-8"),
            (KeyCode::Down, "建议下次12-1622:40"),
            (KeyCode::End, "上线建议1-7"),
            (KeyCode::Home, "04:00"),
        ] {
            s.key(key).unwrap();
            assert_detail(&mut term, &s, expected);
        }
        assert!(s.key(KeyCode::Esc).unwrap());
        assert!(s.history.is_none());
        assert_eq!(s.session.events.len(), 1);
    }

    #[test]
    fn farm_preview_replans_without_advancing_the_simulation() {
        let mut s = Screen::default();
        s.tick().unwrap();
        s.key(KeyCode::Char('P')).unwrap();
        assert!(s.paused);
        let mut terminal = Terminal::new(TestBackend::new(74, 22)).unwrap();
        for stage in ["PR-C-2", "EV-8"] {
            terminal.draw(|f| s.draw(f)).unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains(stage));
            s.key(KeyCode::Tab).unwrap();
        }
        s.key(KeyCode::Esc).unwrap();
        assert!(s.farm.is_none());
        assert_eq!(s.session.events.len(), 1);
    }

    #[test]
    fn box_view_pauses_and_preserves_playback() {
        let mut s = Screen::default();
        s.tick().unwrap();
        s.key(KeyCode::Char('b')).unwrap();
        assert!(s.paused);
        let mut t = Terminal::new(TestBackend::new(74, 22)).unwrap();
        t.draw(|f| s.draw(f)).unwrap();
        let text: String = t
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("10006"));
        assert!(text.contains("20004"));
        s.key(KeyCode::Down).unwrap();
        assert_eq!(s.box_index, Some(1));
        assert!(s.key(KeyCode::Esc).unwrap());
        assert_eq!(s.box_index, None);
        assert_eq!(s.session.events.len(), 1);
    }

    #[test]
    fn scenarios_do_not_share_progress() {
        let mut s = Screen::default();
        for (key, reason) in [('2', "no_sanity"), ('3', "halted"), ('1', "completed")] {
            s.key(KeyCode::Char(key)).unwrap();
            for _ in 0..8 {
                s.tick().unwrap();
            }
            assert_eq!(s.session.outcome(), Some(reason));
        }
    }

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
