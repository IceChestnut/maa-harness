use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const STAGES: [&str; 2] = ["EV-1", "EV-2"];
pub const MAX_ATTEMPTS: usize = 3;
pub const EVENT: &str = "mock_activity_v1";
const EVENT_NAME: &str = "离线演练";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Pending,
    InProgress,
    #[serde(rename = "cleared_3star")]
    Cleared3star,
    FailedBlocked,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub status: Status,
    pub tried_copilots: Vec<String>,
    pub attempts: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activity {
    pub event_id: String,
    pub event_name: String,
    pub target_farm_stage: String,
    pub stages: BTreeMap<String, Stage>,
    pub daily_config_switched: bool,
    pub last_updated: u64,
}

impl Default for Activity {
    fn default() -> Self {
        Self {
            event_id: EVENT.into(),
            event_name: EVENT_NAME.into(),
            target_farm_stage: STAGES[1].into(),
            stages: STAGES
                .into_iter()
                .map(|s| (s.into(), Stage::default()))
                .collect(),
            daily_config_switched: false,
            last_updated: 0,
        }
    }
}

impl Activity {
    pub fn next_stage(&self) -> Option<&'static str> {
        STAGES
            .into_iter()
            .find(|&s| self.stages[s].status != Status::Cleared3star)
    }

    pub fn complete(&self) -> bool {
        self.daily_config_switched && self.next_stage().is_none()
    }

    pub fn valid(&self) -> bool {
        if self.event_id != EVENT
            || self.event_name != EVENT_NAME
            || self.target_farm_stage != STAGES[1]
            || self.stages.len() != STAGES.len()
        {
            return false;
        }
        let mut unlocked = true;
        for code in STAGES {
            let Some(s) = self.stages.get(code) else {
                return false;
            };
            if (!unlocked && s.status != Status::Pending)
                || s.attempts != s.tried_copilots.len()
                || s.attempts > MAX_ATTEMPTS
                || s.tried_copilots.iter().enumerate().any(|(i, id)| {
                    !candidate_ids(code).contains(&id.as_str())
                        || s.tried_copilots[..i].contains(id)
                })
            {
                return false;
            }
            match s.status {
                Status::Pending if s.attempts != 0 => return false,
                Status::InProgress if !(1..MAX_ATTEMPTS).contains(&s.attempts) => return false,
                Status::Cleared3star if s.attempts == 0 => return false,
                Status::FailedBlocked if s.attempts != MAX_ATTEMPTS => return false,
                _ => {}
            }
            unlocked = s.status == Status::Cleared3star;
        }
        !self.daily_config_switched || unlocked
    }
}

pub fn candidate_ids(code: &str) -> &'static [&'static str] {
    match code {
        "EV-1" => &["10001", "10002", "10003"],
        "EV-2" => &["20001", "20002", "20003"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_forged_or_foreign_checkpoints() {
        let mut a = Activity::default();
        assert!(a.valid());
        a.daily_config_switched = true;
        assert!(!a.valid());
        a.daily_config_switched = false;
        a.stages.get_mut(STAGES[0]).unwrap().status = Status::Cleared3star;
        assert!(!a.valid());
        a.stages.clear();
        assert!(!a.valid());
    }
}
