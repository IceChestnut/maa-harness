use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(dir: &Path, args: &[&str], expected: i32) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
        .current_dir(dir)
        .args(["run", "--dry-run", "--json"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(expected), "{result:?}");
    serde_json::from_slice(&result.stdout).unwrap()
}

fn state(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join("state/activity_state.json")).unwrap()).unwrap()
}

#[test]
fn switches_only_after_two_verified_stages_and_can_resume() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let report = run(dir, &[], 0);
    let saved = state(dir);
    let stages = &saved["stages"];
    assert_eq!(
        stages["EV-1"]["tried_copilots"],
        serde_json::json!(["10001", "10002"])
    );
    assert_eq!(stages["EV-1"]["status"], "cleared_3star");
    assert_eq!(stages["EV-2"]["status"], "cleared_3star");
    assert_eq!(saved["daily_config_switched"], true);
    let log = fs::read_to_string(dir.join(report["trace"].as_str().unwrap())).unwrap();
    let events: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events[2]["result_summary"]["outcome"], "failed_2star");
    assert_eq!(
        events.last().unwrap()["tool_name"],
        "update_maa_daily_config"
    );
    assert_eq!(run(dir, &[], 0)["steps"], 0);
    assert_eq!(state(dir), saved);
}

#[test]
fn no_sanity_is_resumable_and_does_not_spend_an_attempt() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    assert_eq!(
        run(dir, &["--scenario", "no-sanity"], 3)["outcome"],
        "no_sanity"
    );
    assert_eq!(state(dir)["stages"]["EV-1"]["attempts"], 0);
    run(dir, &[], 0);
    assert_eq!(state(dir)["daily_config_switched"], true);
}

#[test]
fn three_losses_block_the_stage_across_restarts() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    run(dir, &["--scenario", "defeat"], 3);
    run(dir, &[], 3);
    let saved = state(dir);
    assert_eq!(saved["stages"]["EV-1"]["attempts"], 3);
    assert_eq!(saved["stages"]["EV-1"]["status"], "failed_blocked");
    assert_eq!(saved["daily_config_switched"], false);
}

#[test]
fn cannot_overwrite_unrecognized_state() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::create_dir(dir.join("state")).unwrap();
    let file = dir.join("state/activity_state.json");
    fs::write(&file, "unrecognized").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
        .current_dir(dir)
        .arg("--dry-run")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(fs::read_to_string(file).unwrap(), "unrecognized");
}

#[test]
fn b7_dry_run_uses_verified_teams_and_refills_after_failure() {
    let root = tempfile::tempdir().unwrap();
    let result = run(root.path(), &[], 0);
    let log = fs::read_to_string(root.path().join(result["trace"].as_str().unwrap())).unwrap();
    let fetches: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|e| e["tool_name"] == "fetch_copilots")
        .map(|e| e["result_summary"]["copilots"].clone())
        .collect();
    assert_eq!(fetches[0][0]["team"], serde_json::json!(["星砂", "青岚"]));
    assert_eq!(fetches[0][0]["rating"], 96);
    let ids: Vec<_> = fetches[1]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["10002", "10003", "10004"]);
    assert_eq!(fetches[2][0]["team"], serde_json::json!(["青岚"]));
}

#[test]
fn b7_exclusions_never_authorize_uncertain_or_blocked_plans() {
    use maa_harness::tools::{Call, Sandbox};
    use serde_json::json;
    let mut game = Sandbox::default();
    game.execute(&Call::new("detect_active_event", json!({})))
        .unwrap();
    game.execute(&Call::new(
        "fetch_copilots",
        json!({"stage_code":"EV-1","exclude_ids":["10001"]}),
    ))
    .unwrap();
    for id in ["10001", "10005", "10006", "10007", "20001"] {
        let call = Call::new(
            "run_maa_copilot",
            json!({"stage_code":"EV-1","copilot_id":id,"use_stone":false}),
        );
        assert!(game.execute(&call).is_err());
    }
    assert_eq!(game.state.stages["EV-1"].attempts, 0);
    game.execute(&Call::new(
        "fetch_copilots",
        json!({"stage_code":"EV-1","exclude_ids":["10001","10002","10003","10004"]}),
    ))
    .unwrap();
    assert_eq!(game.stop, Some("no_match"));
    assert!(game.candidates.is_empty());
}
