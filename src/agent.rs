use crate::{
    Result,
    activity::Status,
    tools::{Call, Sandbox},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const MAX_STEPS: usize = 15;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Serialize)]
pub struct Event {
    pub step: usize,
    pub timestamp_ms: u64,
    pub tool_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub tokens: Value,
    pub arguments: Value,
    pub guardrail_passed: bool,
    pub result_summary: Value,
    pub latency_ms: u128,
}

pub trait Policy {
    fn propose(&mut self, game: &Sandbox, history: &[Event]) -> Result<Call>;
}

pub struct Offline;

impl Policy for Offline {
    fn propose(&mut self, game: &Sandbox, _: &[Event]) -> Result<Call> {
        if !game.detected {
            return Ok(Call::new("detect_active_event", json!({})));
        }
        let Some(stage) = game.state.next_stage() else {
            return Ok(Call::new(
                "update_maa_daily_config",
                json!({"target_stage":game.state.target_farm_stage}),
            ));
        };
        Ok(match game.candidates.first() {
            Some(id) => Call::new(
                "run_maa_copilot",
                json!({"stage_code":stage,"copilot_id":id,"use_stone":false}),
            ),
            None => Call::new(
                "fetch_copilots",
                json!({"stage_code":stage,"exclude_ids":game.state.stages[stage].tried_copilots}),
            ),
        })
    }
}

#[derive(Default)]
pub struct Session {
    pub game: Sandbox,
    pub events: Vec<Event>,
}

impl Session {
    pub fn outcome(&self) -> Option<&'static str> {
        if self.game.state.complete() {
            Some("completed")
        } else {
            self.game.stop
        }
    }

    // One decision per tick, so a terminal can pause without a second execution path.
    pub fn advance(&mut self, policy: &mut dyn Policy) -> Result<()> {
        if self.outcome().is_some() {
            return Ok(());
        }
        let start = Instant::now();
        let blocked = self
            .game
            .state
            .stages
            .values()
            .any(|s| s.status == Status::FailedBlocked);
        let call = if blocked || self.events.len() >= MAX_STEPS {
            let message = if blocked {
                "单关重试次数已用尽"
            } else {
                "达到最大步数上限"
            };
            Call::new(
                "notify_and_halt",
                json!({"level":"warning","message":message}),
            )
        } else {
            policy.propose(&self.game, &self.events)?
        };
        let result = self.game.execute(&call);
        let passed = result.is_ok();
        let timestamp_ms = now_ms();
        if passed {
            self.game.state.last_updated = timestamp_ms;
        }
        self.events.push(Event {
            step: self.events.len() + 1,
            timestamp_ms,
            tool_name: call.name,
            tool_call_id:call.id,
            tokens:call.tokens,
            arguments: call.arguments,
            guardrail_passed: passed,
            result_summary: result.unwrap_or_else(|reason| json!({"error":reason})),
            latency_ms: start.elapsed().as_millis(),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Invalid;
    impl Policy for Invalid {
        fn propose(&mut self, _: &Sandbox, _: &[Event]) -> Result<Call> {
            Ok(Call::new("unknown", json!({})))
        }
    }

    #[test]
    fn repeated_illegal_calls_are_bounded() {
        let mut run = Session::default();
        for _ in 0..MAX_STEPS + 5 {
            run.advance(&mut Invalid).unwrap();
        }
        assert_eq!(run.events.len(), MAX_STEPS + 1);
        assert!(!run.events[0].guardrail_passed);
        assert_eq!(run.events[MAX_STEPS].tool_name, "notify_and_halt");
        assert_eq!(run.outcome(), Some("halted"));
    }

    #[test]
    fn works_without_an_llm() {
        let mut run = Session::default();
        for _ in 0..MAX_STEPS {
            run.advance(&mut Offline).unwrap();
        }
        assert_eq!(run.outcome(), Some("completed"));
        assert_eq!(run.events.len(), 8);
        assert!(run.game.state.valid());
    }
}
