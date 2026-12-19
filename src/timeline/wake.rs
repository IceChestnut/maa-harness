//! Read-only planning at the end of a session. No system time or future observations.
use super::{
    sanity::{Initial, Sanity},
    timestamp, wall_time,
};
use crate::{Result, matching::MAX_BYTES};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use time::{Duration, OffsetDateTime as At, Time, format_description::well_known::Rfc3339};

pub const DEMO: &[u8] = include_bytes!("../../examples/wake/demo.json");
const DAY: i64 = 1440;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    now: String,
    observed_at: Option<String>,
    logins: Vec<String>,
    policy: Policy,
    sanity: Option<Initial>,
    base_due: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    allowed: Option<Vec<Window>>,
    min_interval_minutes: u16,
    lead_minutes: u16,
    merge_minutes: u16,
    max_age_minutes: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    start: String,
    end: String,
}

pub(super) struct Schedule {
    windows: Vec<(i64, i64)>,
    fixed: Vec<i64>,
    gap: i64,
    lead: i64,
    merge: i64,
    max_age: i64,
}

#[derive(Serialize)]
pub struct Recommendation {
    pub at: String,
    pub wait_minutes: i64,
    pub mode: &'static str,
    pub interval_limited: bool,
    pub window_adjustment: &'static str,
    pub reasons: Vec<Reason>,
    pub ignored: Vec<&'static str>,
}

#[derive(Serialize)]
pub struct Reason {
    pub source: &'static str,
    pub due_at: String,
    pub late_minutes: i64,
}

fn minute(t: Time) -> i64 {
    i64::from(t.hour()) * 60 + i64::from(t.minute())
}

fn shift(at: At, n: i64) -> Result<At> {
    at.checked_add(Duration::minutes(n))
        .ok_or_else(|| "唤醒时刻超出日期范围".into())
}

fn allowed(windows: &[(i64, i64)], m: i64) -> bool {
    windows.iter().any(|&(start, end)| {
        if start < end {
            m >= start && m < end
        } else {
            m >= start || m < end
        }
    })
}

impl Policy {
    pub(super) fn compile(self, logins: &[String]) -> Result<Schedule> {
        let gap = i64::from(self.min_interval_minutes);
        let lead = i64::from(self.lead_minutes);
        let merge = i64::from(self.merge_minutes);
        let max_age = i64::from(self.max_age_minutes);
        if gap == 0 || [gap, lead, merge, max_age].into_iter().any(|n| n > DAY) {
            return Err("唤醒参数最多 1440 分钟，最短间隔须大于 0".into());
        }
        let mut windows = vec![];
        if let Some(ranges) = self.allowed {
            if !(1..=12).contains(&ranges.len()) {
                return Err("允许时段须为 1–12 段".into());
            }
            for w in ranges {
                let a = minute(wall_time(&w.start)?);
                let b = minute(wall_time(&w.end)?);
                if a == b {
                    return Err("允许时段不能起止相同".into());
                }
                windows.push((a, b));
            }
        } else {
            windows.push((0, DAY));
        }
        let times = logins
            .iter()
            .map(|s| wall_time(s).map(minute))
            .collect::<Result<BTreeSet<_>>>()?;
        if !(1..=12).contains(&times.len()) || times.len() != logins.len() {
            return Err("需要 1–12 个不重复的固定上线点".into());
        }
        let fixed: Vec<_> = times
            .into_iter()
            .filter(|&m| allowed(&windows, m))
            .collect();
        if fixed.is_empty() {
            return Err("允许时段内没有可用的固定上线点".into());
        }
        Ok(Schedule {
            windows,
            fixed,
            gap,
            lead,
            merge,
            max_age,
        })
    }
}

impl Schedule {
    // A baseline outside the dynamic policy's constraints is not comparable.
    pub(super) fn check_baseline(&self, count: usize) -> Result<()> {
        if self.fixed.len() != count
            || self
                .fixed
                .windows(2)
                .any(|pair| pair[1] - pair[0] < self.gap)
            || self.fixed[0] + DAY - self.fixed[count - 1] < self.gap
        {
            return Err("固定上线点必须满足允许时段和最短间隔（含跨日）".into());
        }
        Ok(())
    }

    fn constrain(&self, target: At, earliest: At) -> Result<(At, &'static str)> {
        let m = minute(target.time());
        if allowed(&self.windows, m) {
            return Ok((target, "none"));
        }
        // At minute resolution the last permitted instant is one minute before end.
        let back = self
            .windows
            .iter()
            .map(|(_, end)| (m - end + 1).rem_euclid(DAY))
            .min()
            .unwrap();
        if (target - earliest).whole_minutes() >= back {
            return Ok((shift(target, -back)?, "earlier"));
        }
        let forward = self
            .windows
            .iter()
            .map(|(start, _)| (start - m).rem_euclid(DAY))
            .min()
            .unwrap();
        Ok((shift(target, forward)?, "later"))
    }

    pub(super) fn next(
        &self,
        now: At,
        sanity: Option<(At, &Sanity)>,
        base: Option<(At, At)>,
    ) -> Result<Recommendation> {
        let earliest = shift(now, self.gap)?;
        let mut candidates = vec![];
        let mut ignored = vec![];
        let fresh = |observed: At| (now - observed).whole_minutes() <= self.max_age;
        match sanity {
            Some((t, s)) if fresh(t) => {
                let due = shift(t, s.minutes_until_full as i64)?;
                candidates.push((shift(due, -self.lead)?, due, "sanity"));
            }
            Some(_) => ignored.push("sanity_stale"),
            None => ignored.push("sanity_missing"),
        }
        match base {
            Some((t, due)) if fresh(t) => candidates.push((shift(due, -self.lead)?, due, "base")),
            Some(_) => ignored.push("base_stale"),
            None => ignored.push("base_missing"),
        }
        let mode = match candidates.len() {
            0 => "fallback",
            1 => "mixed",
            _ => "dynamic",
        };
        if candidates.len() < 2 {
            let m = minute(earliest.time());
            let delta = self
                .fixed
                .iter()
                .map(|slot| (slot - m).rem_euclid(DAY))
                .min()
                .unwrap();
            let fixed = shift(earliest, delta)?;
            candidates.push((fixed, fixed, "fixed"));
        }
        candidates.sort_by_key(|c| c.0);
        // Ordering compares instants; recurring windows use the session's local time.
        let desired = candidates[0]
            .0
            .checked_to_offset(now.offset())
            .ok_or("时区换算溢出")?;
        let (at, adjustment) = self.constrain(desired.max(earliest), earliest)?;
        let mut reasons = vec![];
        for (preferred, due, source) in candidates {
            if preferred == desired || (preferred - at).whole_minutes() <= self.merge {
                let due = due.checked_to_offset(now.offset()).ok_or("时区换算溢出")?;
                reasons.push(Reason {
                    source,
                    due_at: due.format(&Rfc3339)?,
                    late_minutes: (at - due).whole_minutes().max(0),
                });
            }
        }
        Ok(Recommendation {
            at: at.format(&Rfc3339)?,
            wait_minutes: (at - now).whole_minutes(),
            mode,
            interval_limited: desired < earliest,
            window_adjustment: adjustment,
            reasons,
            ignored,
        })
    }
}

pub fn recommend(bytes: &[u8]) -> Result<Recommendation> {
    if bytes.len() > MAX_BYTES {
        return Err("输入超过 2 MiB".into());
    }
    let input: Input = serde_json::from_slice(bytes)?;
    let now = timestamp(&input.now)?;
    let observed = input.observed_at.as_deref().map(timestamp).transpose()?;
    if observed.is_some_and(|t| t > now) {
        return Err("采集时间不能晚于当前时刻".into());
    }
    let meter = input.sanity.map(Sanity::start).transpose()?;
    let due = input.base_due.as_deref().map(timestamp).transpose()?;
    input
        .policy
        .compile(&input.logins)?
        .next(now, observed.zip(meter.as_ref()), observed.zip(due))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e3_window_projection_matches_minute_search_around_midnight() {
        let mut sample: Input = serde_json::from_slice(DEMO).unwrap();
        sample.policy.allowed = Some(vec![
            Window {
                start: "22:00".into(),
                end: "06:30".into(),
            },
            Window {
                start: "13:10".into(),
                end: "14:15".into(),
            },
            Window {
                start: "14:00".into(),
                end: "15:00".into(),
            },
        ]);
        let schedule = sample.policy.compile(&sample.logins).unwrap();
        let base = timestamp("2026-12-31T00:00:00+08:00").unwrap();
        let allowed = |m: &i64| {
            let t = m.rem_euclid(DAY);
            !(390..1320).contains(&t) || (790..900).contains(&t)
        };
        for m in 0..DAY {
            for slack in [0, 30, 720] {
                let earliest = m - slack;
                let expected = (earliest..=m)
                    .rev()
                    .find(allowed)
                    .or_else(|| (m..m + DAY).find(allowed))
                    .unwrap();
                let (actual, _) = schedule
                    .constrain(shift(base, m).unwrap(), shift(base, earliest).unwrap())
                    .unwrap();
                assert_eq!(
                    (actual - base).whole_minutes(),
                    expected,
                    "minute {m}, slack {slack}"
                );
            }
        }
    }
}
