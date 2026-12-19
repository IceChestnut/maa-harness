use super::{At, Duration, Environment};
use crate::{
    Result,
    clock::{Clock, VirtualClock},
    reserves::{Decision, Planner},
    timeline::{epoch_ms, forecast, sanity::Sanity, timestamp},
};
use serde::Serialize;
use std::collections::BTreeMap;
use time::format_description::well_known::Rfc3339;

#[derive(Serialize)]
pub struct Metrics {
    pub logins: usize,
    pub runs: u64,
    pub spent: u64,
    pub recovered: u64,
    pub remaining: u64,
    pub capped_minutes: u64,
    pub base_overdue_minutes: Option<i64>,
    pub targets: usize,
    pub completed: usize,
    pub completion_percent: Option<f64>,
}

#[derive(Clone, Serialize)]
pub struct Target {
    pub starting: u32,
    pub required: u64,
    pub ending: u32,
    pub met_at: Option<String>,
}

#[derive(Serialize)]
pub struct Visit {
    pub at: String,
    #[serde(flatten)]
    pub decision: Decision,
    pub before: u64,
    pub after: u64,
    pub runs: u32,
    pub spent: u32,
    pub gained: u32,
    pub next_at: Option<String>,
}

#[derive(Serialize)]
pub struct Run {
    pub metrics: Metrics,
    pub loot: BTreeMap<String, u64>,
    pub targets: BTreeMap<String, Target>,
    pub visits: Vec<Visit>,
}

pub(super) enum Strategy {
    Fixed,
    Dynamic,
}

struct World {
    planner: Planner,
    meter: Sanity,
    targets: BTreeMap<String, Target>,
}

impl World {
    fn credit(&mut self, at: At, item: &str, n: u32) -> Result<()> {
        // An untracked by-product (e.g. fallback rocks) only counts from this run.
        let stock = self.planner.inventory.entry(item.to_string()).or_default();
        *stock = stock.checked_add(n).ok_or("模拟库存溢出")?;
        if let Some(target) = self.targets.get_mut(item) {
            target.ending = *stock;
            if target.met_at.is_none() && u64::from(*stock) >= target.required {
                target.met_at = Some(at.format(&Rfc3339)?);
            }
        }
        Ok(())
    }

    fn act(&mut self, env: &Environment, at: At) -> Result<Visit> {
        let day = env.calendar.as_ref().map(|c| c.day(at));
        if let Some(period) = day.as_ref().and_then(|d| d.period()) {
            self.planner.period = period;
        }
        let state = forecast(&self.planner, env.calendar.as_ref(), day.as_ref())?;
        let before = self.meter.current;
        let mut visit = Visit {
            at: at.format(&Rfc3339)?,
            decision: state.decision,
            before,
            after: before,
            runs: 0,
            spent: 0,
            gained: 0,
            next_at: None,
        };
        let Some(item) = visit.decision.item.as_deref() else {
            return Ok(visit);
        };
        let a = &env.actions;
        let mut runs = (before / u64::from(a.cost)).min(u64::from(a.max_runs));
        if let Some(remaining) = state
            .needs
            .get(item)
            .and_then(|n| n.missing)
            .filter(|&m| m > 0)
        {
            runs = runs.min(remaining.div_ceil(u64::from(a.yield_per_run)));
        }
        if runs > 0 {
            visit.runs = runs as u32;
            visit.spent = visit.runs.checked_mul(a.cost).ok_or("理智消耗溢出")?;
            visit.gained = visit
                .runs
                .checked_mul(a.yield_per_run)
                .ok_or("模拟产量溢出")?;
            self.meter.spend(visit.spent)?;
            self.credit(at, item, visit.gained)?;
            visit.after = self.meter.current;
        }
        Ok(visit)
    }
}

// Collect on every login, including one with no affordable battle. Charge only
// the part of each interval after the modeled base reached capacity.
fn overdue(from: At, until: At, cycle: i64) -> i64 {
    ((until - from).whole_minutes() - cycle).max(0)
}

pub(super) fn run(env: &Environment, strategy: Strategy) -> Result<Run> {
    let mut world = World {
        planner: env.planner.clone(),
        meter: env.initial.clone(),
        targets: env.targets.clone(),
    };
    let mut clock = VirtualClock::new(epoch_ms(env.start));
    let mut queue = env.queue.clone();
    queue.entry(env.fixed[0]).or_default().login = true;
    let cycle = env.actions.base_cycle_minutes.map(i64::from);
    let mut last = env.start;
    let mut late = 0;
    let mut visits = Vec::new();
    let mut loot = BTreeMap::new();
    while let Some((at, wake)) = queue.pop_first() {
        if at >= env.end {
            break;
        }
        let previous = clock.now_ms();
        clock.advance_to(epoch_ms(at))?;
        world.meter.advance((clock.now_ms() - previous) / 60_000);
        if let Some(change) = wake.change {
            if let Some(period) = change.period {
                world.planner.period = period;
            }
            for (stage, open) in change.open {
                world.planner.set_open(&stage, open)?;
            }
            for (item, n) in change.drops {
                world.credit(at, &item, n)?;
            }
        }
        if !wake.login {
            continue;
        }
        if visits.len() >= 4096 {
            return Err("超过单组 4096 次上线限制，请调整间隔或天数".into());
        }
        if let Some(c) = cycle {
            late += overdue(last, at, c);
        }
        last = at;
        let mut visit = world.act(env, at)?;
        if let Some(item) = &visit.decision.item
            && visit.gained > 0
        {
            *loot.entry(item.clone()).or_insert(0u64) += u64::from(visit.gained);
        }
        // Recompute from the post-action meter. No future change or visit is exposed to next().
        let next = match strategy {
            Strategy::Fixed => env.fixed.get(visits.len() + 1).copied(),
            Strategy::Dynamic => {
                let base = cycle
                    .map(|c| {
                        at.checked_add(Duration::minutes(c))
                            .ok_or("基建期限溢出")
                            .map(|due| (at, due))
                    })
                    .transpose()?;
                let recommendation = env.wake.next(at, Some((at, &world.meter)), base)?;
                Some(timestamp(&recommendation.at)?)
            }
        };
        if let Some(t) = next.filter(|&t| t < env.end) {
            if t <= at {
                return Err("下一次上线必须晚于当前时间".into());
            }
            visit.next_at = Some(t.format(&Rfc3339)?);
            queue.entry(t).or_default().login = true;
        }
        visits.push(visit);
    }
    world
        .meter
        .advance((epoch_ms(env.end) - clock.now_ms()) / 60_000);
    let completed = world
        .targets
        .values()
        .filter(|v| v.met_at.is_some())
        .count();
    let targets = world.targets.len();
    let metrics = Metrics {
        logins: visits.len(),
        runs: visits.iter().map(|v| u64::from(v.runs)).sum(),
        spent: world.meter.spent,
        recovered: world.meter.recovered,
        remaining: world.meter.current,
        capped_minutes: world.meter.capped_minutes,
        base_overdue_minutes: cycle.map(|c| late + overdue(last, env.end, c)),
        targets,
        completed,
        completion_percent: (targets > 0).then(|| 100.0 * completed as f64 / targets as f64),
    };
    Ok(Run {
        metrics,
        loot,
        targets: world.targets,
        visits,
    })
}
