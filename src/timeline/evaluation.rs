//! Paired synthetic runs. Replayed observations are never reinterpreted as actions.
mod runner;

use super::{Change, Wake, calendar, sanity, schedule, timestamp, wake};
use crate::{
    Result,
    matching::{MAX_BYTES, label},
    reserves::{self, Planner, Snapshot},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use time::{Duration, OffsetDateTime as At};

pub use runner::{Metrics, Run, Target, Visit};
pub const DEMO: &[u8] = include_bytes!("../../examples/evaluation/demo.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    scenarios: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    start: String,
    days: u8,
    logins: Vec<String>,
    wake: wake::Policy,
    sanity: sanity::Initial,
    actions: Actions,
    calendar: Option<calendar::Rules>,
    snapshot: Option<Snapshot>,
    #[serde(default)]
    changes: Vec<External>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct External {
    at: String,
    period: Option<reserves::Period>,
    #[serde(default)]
    open: BTreeMap<String, bool>,
    #[serde(default)]
    grants: BTreeMap<String, u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Actions {
    pub cost: u32,
    pub yield_per_run: u32,
    pub max_runs: u32,
    pub base_cycle_minutes: Option<u32>,
}

struct Environment {
    start: At,
    end: At,
    fixed: Vec<At>,
    queue: BTreeMap<At, Wake>,
    calendar: Option<calendar::Calendar>,
    wake: wake::Schedule,
    actions: Actions,
    initial: sanity::Sanity,
    planner: Planner,
    targets: BTreeMap<String, Target>,
}

#[derive(Serialize)]
pub struct Evaluation {
    pub scenarios: Vec<Comparison>,
}

#[derive(Serialize)]
pub struct Comparison {
    pub name: String,
    pub days: u8,
    pub actions: Actions,
    pub grants: BTreeMap<String, u64>,
    pub fixed: Run,
    pub dynamic: Run,
    pub delta: Delta,
}

#[derive(Serialize)]
pub struct Delta {
    pub logins: i64,
    pub runs: i64,
    pub spent: i64,
    pub capped_minutes: i64,
    pub base_overdue_minutes: Option<i64>,
    pub completed: i64,
}

impl Delta {
    fn between(f: &Metrics, d: &Metrics) -> Self {
        Self {
            logins: d.logins as i64 - f.logins as i64,
            runs: d.runs as i64 - f.runs as i64,
            spent: d.spent as i64 - f.spent as i64,
            capped_minutes: d.capped_minutes as i64 - f.capped_minutes as i64,
            base_overdue_minutes: d
                .base_overdue_minutes
                .zip(f.base_overdue_minutes)
                .map(|(a, b)| a - b),
            completed: d.completed as i64 - f.completed as i64,
        }
    }
}

impl Case {
    fn compare(self, override_days: Option<u8>) -> Result<Comparison> {
        let days = override_days.unwrap_or(self.days);
        if !(1..=30).contains(&self.days) || !(1..=30).contains(&days) {
            return Err("评测天数须为 1–30".into());
        }
        let a = &self.actions;
        if a.cost == 0 || a.yield_per_run == 0 || a.max_runs == 0 || a.base_cycle_minutes == Some(0)
        {
            return Err("作战成本、产量、次数上限和基建周期须为正整数".into());
        }
        let start = timestamp(&self.start)?;
        let end = start
            .checked_add(Duration::days(i64::from(days)))
            .ok_or("结束日期溢出")?;
        let planner = Planner::new(match self.snapshot {
            Some(snapshot) => snapshot,
            None => serde_json::from_slice(reserves::DEMO)?,
        })?;
        let wake = self.wake.compile(&self.logins)?;
        wake.check_baseline(self.logins.len())?;
        let mut changes = Vec::new();
        for c in self.changes {
            if c.grants.keys().any(|item| !planner.can_receive_grant(item)) {
                return Err("独立奖励需要已知的非合成材料库存".into());
            }
            if c.open.keys().any(|s| planner.stage_kind(s).is_none()) {
                return Err("外部变化包含未知关卡".into());
            }
            changes.push(Change {
                at: c.at,
                period: c.period,
                open: c.open,
                drops: c.grants,
                spent: None,
                base_due: None,
                inventory: BTreeMap::new(),
            });
        }
        let mut queue = schedule(start, days, self.logins, changes)?;
        let mut grants = BTreeMap::new();
        for change in queue.range(..end).filter_map(|(_, w)| w.change.as_ref()) {
            for (item, n) in &change.drops {
                *grants.entry(item.clone()).or_insert(0u64) += u64::from(*n);
            }
        }
        let fixed = queue
            .iter()
            .filter_map(|(&at, w)| w.login.then_some(at))
            .collect();
        // Retain only environmental observations. Each run schedules its own logins.
        queue.retain(|_, w| {
            w.login = false;
            w.change.is_some()
        });
        let calendar = self
            .calendar
            .map(|r| r.compile(start, days, &planner, &mut queue))
            .transpose()?;
        let initial = sanity::Sanity::start(self.sanity)?;
        let forecast = planner.forecast(|_, _| true)?;
        if let Some(issue) = forecast.review.first() {
            return Err(format!("初始快照待核实：{issue}").into());
        }
        let mut targets = BTreeMap::new();
        for (item, n) in forecast.needs {
            if !n.craft && planner.has_route(&item) && n.missing.is_some_and(|m| m > 0) {
                let starting = planner.inventory[&item];
                targets.insert(
                    item,
                    Target {
                        starting,
                        ending: starting,
                        required: n.required,
                        met_at: None,
                    },
                );
            }
        }
        let env = Environment {
            start,
            end,
            fixed,
            queue,
            calendar,
            wake,
            actions: self.actions,
            initial,
            planner,
            targets,
        };
        let fixed = runner::run(&env, runner::Strategy::Fixed)?;
        let dynamic = runner::run(&env, runner::Strategy::Dynamic)?;
        let delta = Delta::between(&fixed.metrics, &dynamic.metrics);
        Ok(Comparison {
            name: self.name,
            days,
            actions: env.actions,
            grants,
            fixed,
            dynamic,
            delta,
        })
    }
}

pub fn evaluate(bytes: &[u8], days: Option<u8>) -> Result<Evaluation> {
    if bytes.len() > MAX_BYTES {
        return Err("评测文件超过 2 MiB".into());
    }
    let suite: Suite = serde_json::from_slice(bytes)?;
    if !(1..=16).contains(&suite.scenarios.len()) {
        return Err("每批需要 1–16 个场景".into());
    }
    let mut names = BTreeSet::new();
    let mut scenarios = vec![];
    for case in suite.scenarios {
        let name = case.name.clone();
        if !label(&name) || !names.insert(name.clone()) {
            return Err("场景名称无效或重复".into());
        }
        scenarios.push(case.compare(days).map_err(|e| format!("{name}：{e}"))?);
    }
    Ok(Evaluation { scenarios })
}
