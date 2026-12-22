//! Editable, declarative gameplay knowledge base (Playbook) for `game-harness`.
//!
//! Public templates live under `playbooks/<game>/default.json`. Personal
//! overrides live inside the user's `data_dir` and are editable at runtime
//! through `HarnessServer` without recompiling or hardcoding preferences.

use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const DEFAULT_ARKNIGHTS_TEMPLATE: &str = include_str!("../playbooks/arknights/default.json");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Playbook {
    pub schema_version: u32,
    pub game: String,
    pub name: String,
    pub daily: DailyPlaybook,
    pub recruit: RecruitPlaybook,
    pub farming: FarmingPlaybook,
    pub reminders: ReminderPlaybook,
    pub safety: SafetyPlaybook,
    #[serde(default)]
    pub notes: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DailyPlaybook {
    pub startup: bool,
    pub recruit: bool,
    pub fight: bool,
    pub infrast: bool,
    pub mall: bool,
    pub award: bool,
    pub default_stage: Option<String>,
    pub fallback_stage: String,
    pub infrast_drones: String,
    pub infrast_mode: u8,
    pub recruit_select: Vec<u8>,
    pub recruit_confirm: Vec<u8>,
    pub recruit_times: u8,
    pub recruit_refresh: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecruitPlaybook {
    pub prefer_1star_for_potential: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FarmingPlaybook {
    pub event_stage: Option<String>,
    pub prefer_chips_off_event: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReminderPlaybook {
    pub shop_windows_hours: Vec<u32>,
    pub notify_manual_stages: bool,
    pub notify_operator_ready: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafetyPlaybook {
    pub allow_stone: bool,
    pub allow_sanity_potion: bool,
}

impl Playbook {
    pub fn default_template() -> Self {
        serde_json::from_str(DEFAULT_ARKNIGHTS_TEMPLATE)
            .expect("embedded playbooks/arknights/default.json must be valid")
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(
                format!("不支持的 Playbook schema_version: {}", self.schema_version).into(),
            );
        }
        if self.game.trim().is_empty() || self.name.trim().is_empty() {
            return Err("Playbook 的 game 和 name 不能为空".into());
        }
        if self.daily.recruit_times > 4 {
            return Err("daily.recruit_times 不能超过 4".into());
        }
        if self.daily.fallback_stage.trim().is_empty() {
            return Err("daily.fallback_stage 不能为空".into());
        }
        if self.daily.fight && self.effective_stage(None).is_none() {
            return Err("启用 daily.fight 时必须配置有效的关卡".into());
        }
        Ok(())
    }

    /// Resolve the stage to farm: explicit override > farming.event_stage >
    /// daily.default_stage > daily.fallback_stage.
    pub fn effective_stage(&self, stage_override: Option<&str>) -> Option<String> {
        for candidate in [
            stage_override,
            self.farming.event_stage.as_deref(),
            self.daily.default_stage.as_deref(),
            Some(self.daily.fallback_stage.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            let trimmed = candidate.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
        None
    }

    /// Human-readable preview of the daily task chain for Web UI / CLI.
    pub fn preview_daily_steps(&self, stage_override: Option<&str>) -> Vec<String> {
        let mut steps = Vec::new();
        if self.daily.startup {
            steps.push("StartUp".into());
        }
        if self.daily.recruit {
            steps.push("Recruit".into());
        }
        if self.daily.fight
            && let Some(stage) = self.effective_stage(stage_override)
        {
            steps.push(format!("Fight({stage})"));
        }
        if self.daily.infrast {
            steps.push("Infrast".into());
        }
        if self.daily.mall {
            steps.push("Mall".into());
        }
        if self.daily.award {
            steps.push("Award".into());
        }
        steps
    }

    /// Compile the playbook into the `tasks` array sent to `maa-mcp`.
    /// Safety flags default to `stone: 0` and `medicine: 0`.
    pub fn build_daily_tasks(&self, stage_override: Option<&str>) -> Value {
        let mut tasks = Vec::new();
        if self.daily.startup {
            tasks.push(json!({ "type": "StartUp", "params": { "client_type": "Official" } }));
        }
        if self.daily.recruit {
            tasks.push(json!({
                "type": "Recruit",
                "params": {
                    "select": self.daily.recruit_select,
                    "confirm": self.daily.recruit_confirm,
                    "times": self.daily.recruit_times,
                    "refresh": self.daily.recruit_refresh,
                }
            }));
        }
        if self.daily.fight
            && let Some(stage) = self.effective_stage(stage_override)
        {
            let mut params = json!({ "stage": stage });
            if !self.safety.allow_stone {
                params["stone"] = json!(0);
            }
            if !self.safety.allow_sanity_potion {
                params["medicine"] = json!(0);
            }
            tasks.push(json!({ "type": "Fight", "params": params }));
        }
        if self.daily.infrast {
            tasks.push(json!({
                "type": "Infrast",
                "params": {
                    "facility": ["Mfg", "Trade", "Power", "Control", "Reception", "Office", "Dorm", "Processing", "Training"],
                    "drones": self.daily.infrast_drones,
                    "mode": self.daily.infrast_mode,
                }
            }));
        }
        if self.daily.mall {
            tasks.push(json!({ "type": "Mall", "params": {} }));
        }
        if self.daily.award {
            tasks.push(json!({ "type": "Award", "params": {} }));
        }
        Value::Array(tasks)
    }
}
