use maa_harness::{
    Result,
    agent::{Event, MAX_STEPS, Offline, Policy, Session},
    store::Store,
    tools::{Call, Sandbox},
};
use serde_json::json;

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

#[test]
fn restart_after_first_loss_skips_the_failed_copilot() {
    let dir = tempfile::tempdir().unwrap();
    let (mut store, _) = Store::open(dir.path()).unwrap();
    let mut first = Session::default();
    for _ in 0..3 {
        first.advance(&mut Offline).unwrap();
        store
            .record(&first.game.state, first.events.last().unwrap())
            .unwrap();
    }
    drop(store);

    let (_lock, state) = Store::open(dir.path()).unwrap();
    let mut resumed = Session::default();
    resumed.game.state = state;
    for _ in 0..3 {
        resumed.advance(&mut Offline).unwrap();
    }
    assert_eq!(resumed.events[2].arguments["copilot_id"], "10002");
    assert_eq!(resumed.game.state.stages["EV-1"].attempts, 2);
}
