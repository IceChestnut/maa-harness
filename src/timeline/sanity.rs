use crate::Result;
use serde::{Deserialize, Serialize};

const MINUTES_PER_POINT: u64 = 6;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Initial {
    current: u32,
    max: u32,
    next_in_minutes: Option<u8>,
}

#[derive(Clone, Serialize)]
pub struct Sanity {
    pub current: u64,
    pub max: u64,
    pub recovered: u64,
    pub spent: u64,
    pub capped_minutes: u64,
    pub minutes_until_full: u64,
}

impl Sanity {
    pub(super) fn start(initial: Initial) -> Result<Self> {
        let current = u64::from(initial.current);
        let max = u64::from(initial.max);
        if max == 0 || (current >= max && initial.next_in_minutes.is_some()) {
            return Err("理智上限应为正数，达到上限时请省略恢复倒计时".into());
        }
        let next = initial.next_in_minutes.map_or(MINUTES_PER_POINT, u64::from);
        if !(1..=MINUTES_PER_POINT).contains(&next) {
            return Err("理智恢复倒计时须为 1–6 分钟".into());
        }
        let minutes_until_full = if current >= max {
            0
        } else {
            (max - current - 1) * MINUTES_PER_POINT + next
        };
        Ok(Self {
            current,
            max,
            recovered: 0,
            spent: 0,
            capped_minutes: 0,
            minutes_until_full,
        })
    }

    pub(super) fn advance(&mut self, minutes: u64) {
        // A countdown preserves partial progress even when other events split the interval.
        let active = minutes.min(self.minutes_until_full);
        self.capped_minutes += minutes - active;
        self.minutes_until_full -= active;
        if active > 0 {
            let after = self.max - self.minutes_until_full.div_ceil(MINUTES_PER_POINT);
            self.recovered += after - self.current;
            self.current = after;
        }
    }

    pub(super) fn spend(&mut self, points: u32) -> Result<()> {
        let points = u64::from(points);
        let before = self.current;
        self.current = before.checked_sub(points).ok_or("样本消耗超过当前理智")?;
        self.spent += points;
        // Spending above the cap does not start a regeneration cycle.
        self.minutes_until_full +=
            (before.min(self.max) - self.current.min(self.max)) * MINUTES_PER_POINT;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jumps_agree_with_minute_by_minute_recovery_and_spending() {
        for current in 0..=7 {
            for next in 1..=6 {
                let mut meter = Sanity::start(Initial {
                    current,
                    max: 5,
                    next_in_minutes: (current < 5).then_some(next),
                })
                .unwrap();
                let mut points = u64::from(current);
                let mut remaining = if current >= 5 { 6 } else { next };
                let mut capped = 0;
                for jump in [1, 2, 7, 4, 19, 60, 3, 15, 1] {
                    for _ in 0..jump {
                        if points >= 5 {
                            capped += 1;
                        } else {
                            remaining -= 1;
                            if remaining == 0 {
                                points += 1;
                                remaining = 6;
                            }
                        }
                    }
                    meter.advance(jump);
                    assert_eq!((meter.current, meter.capped_minutes), (points, capped));
                    if points >= 2 {
                        meter.spend(2).unwrap();
                        points -= 2;
                    }
                    assert_eq!(
                        meter.current + meter.spent,
                        u64::from(current) + meter.recovered
                    );
                }
            }
        }
    }
}
