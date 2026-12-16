use crate::activity::{Activity, MAX_ATTEMPTS, STAGES, Status};
use crate::matching;
use crate::switch;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Scenario {
    #[default]
    Retry,
    NoSanity,
    Defeat,
}

#[derive(Debug, Serialize)]
pub struct Call {
    pub name: String,
    pub arguments: Value,
    #[serde(skip)]
    pub id: Option<String>,
    #[serde(skip)]
    pub tokens: Value,
}

impl Call {
    pub fn new(name: &str, arguments: Value) -> Self {
        Self {
            name: name.to_owned(),
            arguments,
            id: None,
            tokens: Value::Null,
        }
    }
}

// Even the offline policy crosses the exact same untrusted JSON boundary as the model.
#[derive(Deserialize)]
#[serde(
    tag = "name",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum Action {
    DetectActiveEvent {},
    FetchCopilots {
        stage_code: String,
        exclude_ids: Vec<String>,
    },
    RunMaaCopilot {
        stage_code: String,
        copilot_id: String,
        use_stone: bool,
    },
    UpdateMaaDailyConfig {
        target_stage: String,
    },
    NotifyAndHalt {
        level: String,
        message: String,
    },
}

#[derive(Default)]
pub struct Sandbox {
    pub state: Activity,
    pub scenario: Scenario,
    pub switch_check: Option<switch::Check>,
    pub detected: bool,
    pub candidates: Vec<&'static str>,
    pub stop: Option<&'static str>,
}

impl Sandbox {
    fn require_current(&self, code: &str) -> Result<(), &'static str> {
        if !self.detected || self.state.next_stage() != Some(code) {
            return Err("detect the event first and use the next uncleared stage");
        }
        if self.state.stages[code].attempts >= MAX_ATTEMPTS {
            return Err("stage is blocked");
        }
        Ok(())
    }

    pub fn execute(&mut self, call: &Call) -> Result<Value, &'static str> {
        if self.stop.is_some() || self.state.complete() || !call.arguments.is_object() {
            return Err("session finished or invalid arguments");
        }
        let action: Action =
            serde_json::from_value(json!(call)).map_err(|_| "unknown tool or invalid arguments")?;
        match action {
            Action::DetectActiveEvent {} => {
                self.detected = true;
                Ok(
                    json!({"event_id": self.state.event_id, "event_name": self.state.event_name,
                    "stages": STAGES, "target_farm_stage": self.state.target_farm_stage}),
                )
            }
            Action::FetchCopilots {
                stage_code,
                exclude_ids,
            } => {
                self.require_current(&stage_code)?;
                let tried = &self.state.stages[&stage_code].tried_copilots;
                let plans: Vec<_> = matching::demo()
                    .ready(&stage_code)
                    .filter(|p| !tried.contains(&p.id) && !exclude_ids.contains(&p.id))
                    .take(matching::LIMIT)
                    .collect();
                self.candidates = plans.iter().map(|p| p.id.as_str()).collect();
                if plans.is_empty() {
                    self.stop = Some("no_match");
                    return Ok(json!({"copilots":[],"outcome":"no_match"}));
                }
                let list: Vec<_> = plans
                    .iter()
                    .map(|p| {
                        json!({
                            "id":p.id, "title":format!("{stage_code} · {}",p.id),
                            "rating":p.rating, "team":p.team,"missing_operators":[]
                        })
                    })
                    .collect();
                Ok(json!({"copilots":list}))
            }
            Action::RunMaaCopilot {
                stage_code,
                copilot_id,
                use_stone,
            } => {
                if use_stone {
                    return Err("stone use is forbidden");
                }
                self.require_current(&stage_code)?;
                let stage = self.state.stages.get_mut(&stage_code).unwrap();
                if stage.tried_copilots.contains(&copilot_id)
                    || !self.candidates.contains(&copilot_id.as_str())
                    || !matching::demo()
                        .ready(&stage_code)
                        .any(|p| p.id == copilot_id)
                {
                    return Err("fetch an untried copilot for this stage");
                }
                if self.scenario == Scenario::NoSanity {
                    self.stop = Some("no_sanity");
                    return Ok(json!({"outcome":"no_sanity"}));
                }
                let outcome = if self.scenario == Scenario::Defeat {
                    "failed_defeat"
                } else if copilot_id == "10001" {
                    "failed_2star"
                } else {
                    "cleared_3star"
                };
                self.candidates.clear();
                stage.attempts += 1;
                stage.tried_copilots.push(copilot_id);
                stage.status = match outcome {
                    "cleared_3star" => Status::Cleared3star,
                    _ if stage.attempts >= MAX_ATTEMPTS => Status::FailedBlocked,
                    _ => Status::InProgress,
                };
                Ok(json!({"outcome":outcome, "attempts":stage.attempts}))
            }
            Action::UpdateMaaDailyConfig { target_stage } => {
                if !self.detected
                    || self.state.next_stage().is_some()
                    || target_stage != self.state.target_farm_stage
                {
                    return Err("target must match the verified three-star farming stage");
                }
                let mut result = json!({"stage":target_stage,"simulated":true});
                if let Some(mode) = self.switch_check {
                    let success = match switch::rehearse(&self.state, mode) {
                        Ok(receipt) => {
                            result["switch_check"] = json!(receipt);
                            receipt.readback_verified
                        }
                        Err(_) => {
                            result["switch_check"] = json!({"error":"transaction_failed"});
                            false
                        }
                    };
                    if !success {
                        self.stop = Some("switch_failed");
                        result["success"] = json!(false);
                        return Ok(result);
                    }
                }
                self.state.daily_config_switched = true;
                result["success"] = json!(true);
                Ok(result)
            }
            Action::NotifyAndHalt { level, message } => {
                if !matches!(level.as_str(), "info" | "warning" | "error")
                    || message.trim().is_empty()
                {
                    return Err("invalid notification");
                }
                self.stop = Some("halted");
                Ok(json!({"delivered":false, "simulated":true}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unsafe_calls_without_spending_attempts() {
        let mut sandbox = Sandbox {
            detected: true,
            candidates: vec!["10001"],
            ..Default::default()
        };
        let run = |args| Call::new("run_maa_copilot", args);
        let good = json!({"stage_code":"EV-1","copilot_id":"10001","use_stone":false});
        for (key, val) in [
            ("use_stone", json!(true)),
            ("stone", json!(1)),
            ("use_stone", json!(0)),
            ("stage_code", json!("EV-2")),
            ("copilot_id", json!("10003")),
        ] {
            let mut args = good.clone();
            args[key] = val;
            assert!(sandbox.execute(&run(args)).is_err());
        }
        assert!(
            sandbox
                .execute(&Call::new(
                    "update_maa_daily_config",
                    json!({"target_stage":"EV-2"})
                ))
                .is_err()
        );
        assert_eq!(sandbox.state.stages["EV-1"].attempts, 0);
        sandbox.execute(&run(good.clone())).unwrap();
        assert!(sandbox.execute(&run(good)).is_err());
        assert_eq!(sandbox.state.stages["EV-1"].attempts, 1);
    }
}
