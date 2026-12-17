use super::{DIM, GOLD, MINT, panel};
use crate::farm_report::{explain, period};
use crossterm::event::KeyCode;
use maa_harness::{
    Result,
    timeline::{self, Timeline},
};
use ratatui::{
    Frame,
    layout::{
        Constraint::{Length, Min},
        Layout,
    },
    style::Stylize,
    text::Line,
    widgets::{Paragraph, Wrap},
};

pub(super) struct History {
    report: Timeline,
    focus: usize,
    agenda: timeline::Agenda,
    task_focus: Option<usize>,
}

impl History {
    pub fn demo() -> Result<Self> {
        Ok(Self {
            report: timeline::simulate(timeline::DEMO, None)?,
            focus: 0,
            agenda: timeline::plan_days(timeline::DEMO, None)?,
            task_focus: None,
        })
    }

    pub fn navigate(&mut self, key: KeyCode) {
        if key == KeyCode::Tab {
            self.task_focus = if self.task_focus.is_some() {
                None
            } else {
                Some(0)
            };
            return;
        }
        let (index, len) = match &mut self.task_focus {
            Some(i) => (i, self.agenda.tasks.len()),
            None => (&mut self.focus, self.report.ticks.len()),
        };
        let last = len.saturating_sub(1);
        *index = match key {
            KeyCode::Up => index.saturating_sub(1),
            KeyCode::Down => (*index + 1).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => *index,
        };
    }

    pub fn draw(&self, f: &mut Frame) {
        if let Some(index) = self.task_focus {
            draw_tasks(f, &self.agenda, index);
            return;
        }
        let [header, body, keys] = Layout::vertical([Length(2), Min(1), Length(2)]).areas(f.area());
        let [list, detail] = Layout::horizontal([Length(30), Min(1)]).areas(body);
        let ticks = &self.report.ticks;
        let tick = &ticks[self.focus];
        f.render_widget(
            Line::from(vec![
                " 离线时间线   ".bold().fg(MINT),
                format!(
                    "{} 天 · {} 次上线    ",
                    self.report.days, self.report.login_count
                )
                .bold(),
                format!("记录 {}/{}", self.focus + 1, ticks.len()).fg(DIM),
            ]),
            header,
        );
        let count = usize::from(list.height.saturating_sub(2));
        let begin = self
            .focus
            .saturating_sub(count / 2)
            .min(ticks.len().saturating_sub(count));
        let rows: Vec<_> = ticks
            .iter()
            .enumerate()
            .skip(begin)
            .take(count)
            .map(|(i, t)| {
                // All display timestamps here are canonical RFC 3339, down to the minute.
                let at = t.at[5..16].replace('T', " ");
                let destination = t
                    .decision
                    .as_ref()
                    .map_or("状态变化", |d| d.stage.as_deref().unwrap_or("暂缓"));
                let marker = match &t.calendar {
                    Some(day) if day.reset => "R",
                    Some(day) if !day.started.is_empty() || !day.ended.is_empty() => "◆",
                    _ if t.change.is_some() => "+",
                    _ => " ",
                };
                let row = Line::from(format!(" {at} {marker} {destination}"));
                if i == self.focus {
                    row.black().bg(MINT).bold()
                } else if marker != " " {
                    row.fg(GOLD)
                } else {
                    row.fg(DIM)
                }
            })
            .collect();
        f.render_widget(Paragraph::new(rows).block(panel("时间与建议")), list);
        let mut lines = vec![
            Line::from(tick.at.as_str()).bold(),
            Line::from(format!(
                "{} · 已过 {} 小时 {} 分",
                period(tick.period),
                tick.elapsed_minutes / 60,
                tick.elapsed_minutes % 60
            ))
            .fg(DIM),
        ];
        if let Some(s) = &tick.sanity {
            lines.push(Line::from(crate::replay::sanity_line(s)).fg(MINT));
        }
        if let Some(next) = &tick.next_wake {
            lines.push(Line::from(crate::next_wake::summary(next)).fg(MINT).bold());
        }
        if let Some(day) = &tick.calendar {
            for message in crate::replay::calendar_lines(day) {
                lines.push(Line::from(message).fg(GOLD));
            }
        }
        if let Some(c) = &tick.change {
            lines.push(Line::from("本次观察").fg(DIM));
            if let Some(p) = c.period {
                lines.push(Line::from(format!("切换至{}", period(p))));
            }
            if let Some(n) = c.spent {
                lines.push(Line::from(format!("理智消耗 {n}")));
            }
            if let Some(due) = &c.base_due {
                lines.push(Line::from(format!("基建最晚收取  {due}")));
            }
            for (item, n) in &c.drops {
                lines.push(Line::from(format!("{item} 入库 +{n}")));
            }
            for (item, n) in &c.inventory {
                lines.push(Line::from(format!("{item} 库存更新为 {n}")));
            }
            for (stage, open) in &c.open {
                lines.push(Line::from(format!(
                    "{stage}  {}",
                    if *open { "开放" } else { "关闭" }
                )));
            }
        }
        lines.push(Line::from(""));
        if let Some(d) = &tick.decision {
            lines.push(
                Line::from(format!(
                    "上线建议   {}  {}",
                    d.stage.as_deref().unwrap_or("暂缓"),
                    d.item.as_deref().unwrap_or("")
                ))
                .fg(MINT)
                .bold(),
            );
            lines.push(Line::from(explain(d.reason)));
            if let Some(hint) = &tick.review_hint {
                lines.push(Line::from(hint.as_str()).fg(GOLD));
            } else if let Some(n) = tick.pending_chip_types {
                lines.push(Line::from(format!("待补芯片 {n} 种")).fg(DIM));
            }
        } else {
            lines.push(Line::from("尚未到上线时间，仅更新状态").fg(DIM));
        }
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(panel("本次记录")),
            detail,
        );
        f.render_widget(Paragraph::new(" ↑↓ 查看   Tab 任务   Home / End 首尾   T / Esc 返回   Q 退出\n R 每日刷新   ◆ 活动边界   + 观察变化   ·   合成样本").fg(DIM),keys);
    }
}

fn draw_tasks(f: &mut Frame, agenda: &timeline::Agenda, index: usize) {
    use crate::{farm_report::quantity, replay::task_labels};
    let [header, body, keys] = Layout::vertical([Length(2), Min(1), Length(2)]).areas(f.area());
    let [left, right] = Layout::horizontal([Length(30), Min(1)]).areas(body);
    f.render_widget(
        Line::from(format!(
            " 期末任务   {} 个游戏日 · {} 次上线",
            agenda.days.len(),
            agenda.login_count
        ))
        .fg(MINT)
        .bold(),
        header,
    );
    let count = usize::from(left.height.saturating_sub(2));
    let begin = (index + 1).saturating_sub(count);
    let rows: Vec<_> = agenda
        .tasks
        .iter()
        .enumerate()
        .skip(begin)
        .take(count)
        .map(|(i, (item, task))| {
            let (_, status) = task_labels(task);
            let row = Line::from(format!(" {item}  ·  {status}"));
            if i == index {
                row.black().bg(MINT).bold()
            } else {
                row.fg(DIM)
            }
        })
        .collect();
    f.render_widget(Paragraph::new(rows).block(panel("材料与进度")), left);
    if let Some((item, task)) = agenda.tasks.iter().nth(index) {
        let (kind, status) = task_labels(task);
        let mut lines = vec![
            Line::from(format!("{item} · {kind} · {status}"))
                .fg(MINT)
                .bold(),
            Line::from(format!(
                "首个缺口来自  {}",
                task.first_for.as_deref().unwrap_or("待核实")
            )),
            Line::from(format!(
                "期末缺口  {}    建议次数  {}",
                quantity(task.remaining),
                task.planned_visits
            )),
            Line::from(""),
            Line::from("观察时间        总需求    缺口").fg(GOLD),
        ];
        for update in &task.updates {
            lines.push(Line::from(format!(
                "{}  {:>8}  {:>6}",
                update.at[5..16].replace('T', " "),
                update.required,
                quantity(update.remaining)
            )));
        }
        f.render_widget(Paragraph::new(lines).block(panel("缺口变化")), right);
    }
    f.render_widget(Paragraph::new(" ↑↓ 选择材料   Tab 时间线   Home / End 首尾   T / Esc 返回   Q 退出\n 仅按库存变化计进度 · 建议次数不代表实际作战次数").fg(DIM),keys);
}
