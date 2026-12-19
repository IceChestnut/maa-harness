use super::{DIM, GOLD, MINT, panel};
use crossterm::event::KeyCode;
use maa_harness::{
    Result,
    timeline::evaluation::{DEMO, Evaluation, evaluate},
};
use ratatui::{
    Frame,
    layout::{
        Constraint::{Length, Min},
        Layout,
    },
    style::Stylize,
    text::Line,
    widgets::{Paragraph, Row, Table},
};
use std::collections::BTreeSet;

pub(super) struct Inspector {
    results: Evaluation,
    selected: usize,
    days: Option<u8>,
}

impl Inspector {
    pub fn demo() -> Result<Self> {
        Ok(Self {
            results: evaluate(DEMO, None)?,
            selected: 0,
            days: None,
        })
    }

    pub fn navigate(&mut self, key: KeyCode) -> Result<()> {
        match key {
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.results.scenarios.len() - 1)
            }
            KeyCode::Tab => {
                self.days = match self.days {
                    None => Some(7),
                    Some(7) => Some(30),
                    _ => None,
                };
                self.results = evaluate(DEMO, self.days)?;
            }
            _ => {}
        }
        Ok(())
    }

    pub fn draw(&self, f: &mut Frame) {
        let [header, stats, materials, keys] =
            Layout::vertical([Length(2), Length(9), Min(9), Length(2)]).areas(f.area());
        let c = &self.results.scenarios[self.selected];
        let a = &c.fixed.metrics;
        let b = &c.dynamic.metrics;
        let d = &c.delta;
        let range = if self.days.is_some() {
            "统一"
        } else {
            "样本"
        };
        f.render_widget(
            Line::from(vec![
                " 离线评测   ".fg(MINT).bold(),
                format!(
                    "{}/{}   {}   ",
                    self.selected + 1,
                    self.results.scenarios.len(),
                    c.name
                )
                .bold(),
                format!("{range} {} 天", c.days).fg(GOLD),
            ]),
            header,
        );
        let value = |n: Option<i64>| n.map_or_else(|| "—".to_string(), |x| x.to_string());
        let rows = [
            row("上线次数", a.logins, b.logins, d.logins),
            row("作战次数", a.runs, b.runs, d.runs),
            row("消耗理智", a.spent, b.spent, d.spent),
            row(
                "满理智分钟",
                a.capped_minutes,
                b.capped_minutes,
                d.capped_minutes,
            ),
            Row::new([
                "基建超期分钟".to_owned(),
                value(a.base_overdue_minutes),
                value(b.base_overdue_minutes),
                d.base_overdue_minutes
                    .map_or_else(|| "—".to_string(), |v| format!("{v:+}")),
            ]),
            row(
                "达标种类",
                format!("{}/{}", a.completed, a.targets),
                format!("{}/{}", b.completed, b.targets),
                d.completed,
            ),
        ];
        f.render_widget(
            Table::new(rows, [Length(20), Length(14), Length(14), Min(12)])
                .header(Row::new(["指标", "固定上线", "动态唤醒", "动态减固定"]).fg(DIM))
                .block(panel("同一初始快照 · 同一作战规则")),
            stats,
        );
        let items: BTreeSet<_> = c
            .fixed
            .targets
            .keys()
            .chain(c.fixed.loot.keys())
            .chain(c.dynamic.loot.keys())
            .chain(c.grants.keys())
            .collect();
        let rows = items.into_iter().map(|item| {
            let target = c.fixed.targets.get(item);
            Row::new([
                item.clone(),
                target.map_or_else(|| "—".into(), |t| t.starting.to_string()),
                target.map_or_else(|| "—".into(), |t| t.required.to_string()),
                c.grants.get(item).unwrap_or(&0).to_string(),
                c.fixed.loot.get(item).unwrap_or(&0).to_string(),
                c.dynamic.loot.get(item).unwrap_or(&0).to_string(),
            ])
        });
        f.render_widget(
            Table::new(
                rows,
                [
                    Length(16),
                    Length(7),
                    Length(7),
                    Length(9),
                    Length(11),
                    Min(10),
                ],
            )
            .header(Row::new(["材料", "初始", "目标", "外部奖励", "固定掉落", "动态掉落"]).fg(DIM))
            .block(panel("材料来源")),
            materials,
        );
        f.render_widget(Paragraph::new(" ↑↓ 场景   Tab 样本 / 7 天 / 30 天   E 或 Esc 返回   Q 退出\n 合成数据 · 固定产出 · 无真实作战").fg(DIM),keys);
    }
}
fn row(name: &str, a: impl ToString, b: impl ToString, delta: i64) -> Row<'static> {
    Row::new([
        name.to_owned(),
        a.to_string(),
        b.to_string(),
        format!("{delta:+}"),
    ])
}
