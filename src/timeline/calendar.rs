//! Calendar restrictions are computed independently of the observed route state.
use super::{Wake, daily, timestamp, wall_time};
use crate::{
    Result,
    matching::label,
    reserves::{Kind, Period, Planner},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use time::{OffsetDateTime, Time};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rules {
    reset_at: String,
    #[serde(default)]
    chip_days: BTreeMap<String, Vec<u8>>,
    events: Option<Vec<Window>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    id: String,
    start: String,
    end: String,
    stages: Vec<String>,
}

struct Span {
    start: OffsetDateTime,
    end: OffsetDateTime,
    stages: BTreeSet<String>,
}

pub(super) struct Calendar {
    reset: Time,
    chips: BTreeMap<String, Vec<u8>>,
    windows: BTreeMap<String, Span>,
    controls_period: bool,
}

#[derive(Serialize)]
pub struct Day {
    pub game_date: String,
    pub weekday: u8,
    pub reset: bool,
    pub started: Vec<String>,
    pub ended: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_events: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_chips: Option<BTreeSet<String>>,
}

impl Day {
    pub(super) fn period(&self) -> Option<Period> {
        self.active_events.as_ref().map(|active| {
            if active.is_empty() {
                Period::Off
            } else {
                Period::Event
            }
        })
    }
}

impl Rules {
    pub(super) fn compile(
        self,
        start: OffsetDateTime,
        days: u8,
        planner: &Planner,
        queue: &mut BTreeMap<OffsetDateTime, Wake>,
    ) -> Result<Calendar> {
        let reset = wall_time(&self.reset_at)?;
        let controls_period = self.events.is_some();
        if controls_period
            && queue
                .values()
                .any(|wake| wake.change.as_ref().is_some_and(|c| c.period.is_some()))
        {
            return Err("calendar.events 与 changes.period 不能同时指定".into());
        }
        let events = self.events.unwrap_or_default();
        if events.len() > 64 || self.chip_days.len() > 64 {
            return Err("活动窗口和芯片轮换规则各自最多 64 条".into());
        }
        for (stage, weekdays) in &self.chip_days {
            let mut seen = BTreeSet::new();
            if planner.stage_kind(stage) != Some(Kind::Chip)
                || weekdays.is_empty()
                || weekdays
                    .iter()
                    .any(|d| !(1..=7).contains(d) || !seen.insert(d))
            {
                return Err(format!("芯片关或开放星期无效 {stage}").into());
            }
        }

        // Seeding the initial state also covers a run starting in the middle of a window.
        queue.entry(start).or_default();
        for at in daily(start, days, reset)? {
            queue.entry(at).or_default();
        }
        let local = |raw: &str| -> Result<OffsetDateTime> {
            timestamp(raw)?
                .checked_to_offset(start.offset())
                .ok_or_else(|| "活动时区换算溢出".into())
        };
        let mut windows = BTreeMap::new();
        for w in events {
            let from = local(&w.start)?;
            let until = local(&w.end)?;
            if !label(&w.id)
                || windows.contains_key(&w.id)
                || from >= until
                || !(1..=64).contains(&w.stages.len())
            {
                return Err("活动 ID、时间范围或关卡数无效".into());
            }
            let mut stages = BTreeSet::new();
            for stage in w.stages {
                if planner.stage_kind(&stage) != Some(Kind::Event) || !stages.insert(stage) {
                    return Err(format!("活动 {} 包含重复或无效的活动关", w.id).into());
                }
            }
            for at in [from, until] {
                if at >= start {
                    queue.entry(at).or_default();
                }
            }
            windows.insert(
                w.id,
                Span {
                    start: from,
                    end: until,
                    stages,
                },
            );
        }
        Ok(Calendar {
            reset,
            chips: self.chip_days,
            windows,
            controls_period,
        })
    }
}

impl Calendar {
    pub(super) fn day(&self, at: OffsetDateTime) -> Day {
        // All queue keys use the start offset and are on or after the Unix epoch.
        let date = if at.time() < self.reset {
            at.date().previous_day().expect("post-epoch date")
        } else {
            at.date()
        };
        let weekday = date.weekday().number_from_monday();
        let mut started = vec![];
        let mut ended = vec![];
        let mut active = vec![];
        for (id, w) in &self.windows {
            if w.start == at {
                started.push(id.clone());
            }
            if w.end == at {
                ended.push(id.clone());
            }
            if w.start <= at && at < w.end {
                active.push(id.clone());
            }
        }
        let scheduled_chips = (!self.chips.is_empty()).then(|| {
            self.chips
                .iter()
                .filter(|(_, days)| days.contains(&weekday))
                .map(|(s, _)| s.clone())
                .collect()
        });
        Day {
            game_date: date.to_string(),
            weekday,
            reset: at.time() == self.reset,
            started,
            ended,
            active_events: self.controls_period.then_some(active),
            scheduled_chips,
        }
    }

    pub(super) fn allows(&self, day: &Day, kind: Kind, stage: &str) -> bool {
        match kind {
            Kind::Regular => true,
            Kind::Chip => self
                .chips
                .get(stage)
                .is_none_or(|days| days.contains(&day.weekday)),
            Kind::Event => day
                .active_events
                .as_ref()
                .is_none_or(|ids| ids.iter().any(|id| self.windows[id].stages.contains(stage))),
        }
    }
}
