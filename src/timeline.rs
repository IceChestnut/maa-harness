//! Replay an explicitly scheduled, read-only sequence of P-06 observations.
pub mod agenda;
mod calendar;
pub mod evaluation;
mod sanity;
pub mod wake;
use crate::{
    Result,
    clock::{Clock, VirtualClock},
    matching::{MAX_BYTES, label},
    reserves::{self, Decision, Period, Planner, Snapshot},
};
pub use agenda::Agenda;
pub use calendar::Day;
pub use sanity::Sanity;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use time::{Duration, OffsetDateTime, Time, format_description::well_known::Rfc3339};

pub const DEMO: &[u8] = include_bytes!("../examples/timeline/calendar.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    start: String,
    days: u8,
    logins: Vec<String>,
    snapshot: Option<Snapshot>,
    calendar: Option<calendar::Rules>,
    wake: Option<wake::Policy>,
    sanity: Option<sanity::Initial>,
    #[serde(default)]
    changes: Vec<Change>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    #[serde(skip_serializing)]
    at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<Period>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inventory: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub drops: BTreeMap<String, u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spent: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_due: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub open: BTreeMap<String, bool>,
}

#[derive(Clone, Default)]
struct Wake {
    login: bool,
    change: Option<Change>,
}

#[derive(Serialize)]
pub struct Tick {
    pub at: String,
    pub elapsed_minutes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calendar: Option<Day>,
    pub period: Period,
    pub change: Option<Change>,
    pub decision: Option<Decision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_wake: Option<wake::Recommendation>,
    pub pending_chip_types: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sanity: Option<Sanity>,
}

#[derive(Serialize)]
pub struct Timeline {
    pub start: String,
    pub end: String,
    pub days: u8,
    pub login_count: usize,
    pub ticks: Vec<Tick>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sanity: Option<Sanity>,
}

fn timestamp(raw: &str) -> Result<OffsetDateTime> {
    let instant = OffsetDateTime::parse(raw, &Rfc3339)
        .map_err(|_| "时间须为带 UTC 偏移的 RFC 3339 日期时间")?;
    if instant.unix_timestamp() < 0 || instant.second() != 0 || instant.nanosecond() != 0 {
        return Err("时间须为 Unix 纪元起的整分钟".into());
    }
    Ok(instant)
}

fn wall_time(raw: &str) -> Result<Time> {
    let (h, m) = raw.split_once(':').ok_or("每日时刻应为 HH:MM")?;
    if h.len() != 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|c| c.is_ascii_digit()) {
        return Err("每日时刻应为 HH:MM".into());
    }
    Ok(Time::from_hms(h.parse()?, m.parse()?, 0)?)
}

fn daily(start: OffsetDateTime, days: u8, time: Time) -> Result<Vec<OffsetDateTime>> {
    let first = start.replace_time(time);
    let shift = i64::from(first < start);
    (0..i64::from(days))
        .map(|i| {
            first
                .checked_add(Duration::days(i + shift))
                .ok_or_else(|| "每日时刻超出范围".into())
        })
        .collect()
}

fn schedule(
    start: OffsetDateTime,
    days: u8,
    logins: Vec<String>,
    changes: Vec<Change>,
) -> Result<BTreeMap<OffsetDateTime, Wake>> {
    if !(1..=12).contains(&logins.len()) || changes.len() > 2048 {
        return Err("每天需要 1–12 个上线点，环境变化最多 2048 条".into());
    }
    let mut queue = BTreeMap::<OffsetDateTime, Wake>::new();
    let mut seen = BTreeSet::new();
    for raw in logins {
        let time = wall_time(&raw)?;
        if !seen.insert(time) {
            return Err("每日上线时间重复".into());
        }
        for at in daily(start, days, time)? {
            queue.entry(at).or_default().login = true;
        }
    }
    for change in changes {
        if change.period.is_none()
            && change.inventory.is_empty()
            && change.open.is_empty()
            && change.spent.is_none()
            && change.drops.is_empty()
            && change.base_due.is_none()
        {
            return Err("环境变化不能为空".into());
        }
        if change.spent == Some(0)
            || change
                .drops
                .iter()
                .any(|(item, n)| *n == 0 || change.inventory.contains_key(item))
        {
            return Err("消耗和掉落必须为正数，同一物品不可同时覆盖和增量更新".into());
        }
        if !change
            .inventory
            .keys()
            .chain(change.drops.keys())
            .chain(change.open.keys())
            .all(|k| label(k))
        {
            return Err("库存或关卡名称无效".into());
        }
        let at = timestamp(&change.at)?
            .checked_to_offset(start.offset())
            .ok_or("时区换算超出范围")?;
        if at < start {
            return Err("环境变化不能早于起点".into());
        }
        if queue
            .entry(at)
            .or_default()
            .change
            .replace(change)
            .is_some()
        {
            return Err("同刻的环境变化请合并为一条".into());
        }
    }
    Ok(queue)
}

fn epoch_ms(t: OffsetDateTime) -> u64 {
    // timestamp() has already rejected pre-epoch and sub-minute input.
    t.unix_timestamp() as u64 * 1000
}

fn advance(clock: &mut VirtualClock, meter: &mut Option<Sanity>, at: OffsetDateTime) -> Result<()> {
    let previous = clock.now_ms();
    clock.advance_to(epoch_ms(at))?;
    if let Some(s) = meter {
        s.advance((clock.now_ms() - previous) / 60_000);
    }
    Ok(())
}

fn forecast(
    planner: &Planner,
    calendar: Option<&calendar::Calendar>,
    day: Option<&Day>,
) -> Result<reserves::Forecast> {
    planner.forecast(|kind, stage| {
        calendar
            .zip(day)
            .is_none_or(|(c, d)| c.allows(d, kind, stage))
    })
}

pub fn simulate(bytes: &[u8], days_override: Option<u8>) -> Result<Timeline> {
    replay(bytes, days_override, None)
}

pub fn plan_days(bytes: &[u8], days_override: Option<u8>) -> Result<Agenda> {
    let mut agenda = Agenda::default();
    replay(bytes, days_override, Some(&mut agenda))?;
    Ok(agenda)
}

fn replay(
    bytes: &[u8],
    days_override: Option<u8>,
    mut agenda: Option<&mut Agenda>,
) -> Result<Timeline> {
    if bytes.len() > MAX_BYTES {
        return Err("输入超过 2 MiB".into());
    }
    let input: Scenario = serde_json::from_slice(bytes)?;
    let days = days_override.unwrap_or(input.days);
    if !(1..=30).contains(&days) || !(1..=30).contains(&input.days) {
        return Err("模拟天数须为 1–30".into());
    }
    let start = timestamp(&input.start)?;
    let end = start
        .checked_add(Duration::days(i64::from(days)))
        .ok_or("结束日期溢出")?;
    let wake_policy = input.wake.map(|p| p.compile(&input.logins)).transpose()?;
    let mut base = None;
    let mut queue = schedule(start, days, input.logins, input.changes)?;
    if agenda.is_some() {
        queue.entry(start).or_default();
    }
    let mut meter = input.sanity.map(Sanity::start).transpose()?;
    let mut planner = Planner::new(match input.snapshot {
        Some(snapshot) => snapshot,
        None => serde_json::from_slice(reserves::DEMO)?,
    })?;
    let calendar = input
        .calendar
        .map(|rules| rules.compile(start, days, &planner, &mut queue))
        .transpose()?;
    let mut clock = VirtualClock::new(epoch_ms(start));
    let mut ticks = Vec::new();
    let mut login_count = 0;
    for (at, wake) in queue {
        if at >= end {
            break;
        }
        advance(&mut clock, &mut meter, at)?;
        // Same-instant changes are a single observation, applied before the one decision.
        if let Some(change) = &wake.change {
            if let Some(raw) = &change.base_due {
                base = Some((at, timestamp(raw)?));
            }
            if let Some(points) = change.spent {
                meter
                    .as_mut()
                    .ok_or("缺少初始理智，无法扣除消耗")?
                    .spend(points)?;
            }
            if let Some(period) = change.period {
                planner.period = period;
            }
            planner.inventory.extend(change.inventory.clone());
            for (item, delta) in &change.drops {
                let value = planner
                    .inventory
                    .get_mut(item)
                    .ok_or_else(|| format!("掉落物缺少初始库存 {item}"))?;
                *value = value.checked_add(*delta).ok_or("掉落使库存溢出")?;
            }
            for (stage, &open) in &change.open {
                planner.set_open(stage, open)?;
            }
        }
        let day = calendar.as_ref().map(|c| c.day(at));
        if let Some(period) = day.as_ref().and_then(Day::period) {
            planner.period = period;
        }
        let stock_changed = at == start
            || wake
                .change
                .as_ref()
                .is_some_and(|change| !change.inventory.is_empty() || !change.drops.is_empty());
        let forecast = if wake.login || (agenda.is_some() && stock_changed) {
            Some(forecast(&planner, calendar.as_ref(), day.as_ref())?)
        } else {
            None
        };
        // Never enqueue a recommendation. The replay follows observed login times only.
        let next_wake = if wake.login {
            wake_policy
                .as_ref()
                .map(|p| p.next(at, meter.as_ref().map(|s| (at, s)), base))
                .transpose()?
        } else {
            None
        };
        if let Some(tracker) = &mut agenda {
            if let Some(f) = forecast {
                let when = at.format(&Rfc3339)?;
                if stock_changed {
                    tracker.observe(&when, &planner, &f);
                }
                if wake.login {
                    let date = day.map_or_else(|| at.date().to_string(), |d| d.game_date);
                    tracker.schedule(date, when, f.decision, next_wake);
                }
            }
            continue;
        }
        login_count += usize::from(wake.login);
        ticks.push(Tick {
            at: at.format(&Rfc3339)?,
            elapsed_minutes: (clock.now_ms() - epoch_ms(start)) / 60_000,
            calendar: day,
            period: planner.period,
            change: wake.change,
            pending_chip_types: forecast.as_ref().map(|f| f.chip_queue.len()),
            review_hint: forecast.as_ref().and_then(|f| f.review.first().cloned()),
            decision: forecast.map(|f| f.decision),
            next_wake,
            sanity: meter.clone(),
        });
    }
    advance(&mut clock, &mut meter, end)?;
    Ok(Timeline {
        start: start.format(&Rfc3339)?,
        end: end.format(&Rfc3339)?,
        days,
        login_count,
        ticks,
        sanity: meter,
    })
}
