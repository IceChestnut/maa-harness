use maa_harness::timeline::{self, plan_days};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn run(input: Value) -> Value {
    let agenda = plan_days(&serde_json::to_vec(&input).unwrap(), None).unwrap();
    serde_json::to_value(agenda).unwrap()
}
fn sample() -> Value {
    serde_json::from_slice(timeline::DEMO).unwrap()
}

#[test]
fn d1_shared_stock_tracks_completion_and_reopening() {
    let mut v = sample();
    v["changes"] = json!([
        {"at":"2026-12-16T09:00:00+08:00","inventory":{"研磨石":7}},
        {"at":"2026-12-16T15:00:00+08:00","inventory":{"研磨石":4}}
    ]);
    let out = run(v);
    let task = &out["tasks"]["研磨石"];
    assert_eq!(task["status"], "pending");
    let updates = task["updates"].as_array().unwrap();
    assert_eq!(updates.len(), 3);
    assert_eq!(updates[0]["required"], 7);
    let remaining: Vec<_> = updates
        .iter()
        .map(|e| e["remaining"].as_u64().unwrap())
        .collect();
    assert_eq!(remaining, [5, 0, 3]);
}

#[test]
fn d2_game_day_buckets_match_the_actual_timeline() {
    let mut v = sample();
    v["days"] = json!(2);
    v["logins"] = json!(["02:30", "04:00", "20:00"]);
    let replay = timeline::simulate(&serde_json::to_vec(&v).unwrap(), None).unwrap();
    let out = run(v);
    assert_eq!(
        out["days"]["2026-12-16"][2]["at"],
        "2026-12-17T02:30:00+08:00"
    );
    let expected: Vec<_> = replay
        .ticks
        .iter()
        .filter_map(|t| t.decision.as_ref().map(|d| json!([t.at, d])))
        .collect();
    let actual: Vec<_> = out["days"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|items| items.as_array().unwrap())
        .map(|v| json!([v["at"], v["decision"]]))
        .collect();
    assert_eq!(expected, actual);
}

#[test]
fn d3_repeated_advice_consumes_nothing_and_final_observation_counts() {
    let mut v = json!({"start":"2026-12-16T00:00:00Z","days":2,"logins":["08:00","20:00"]});
    let out = run(v.clone());
    let chip = &out["tasks"]["先锋芯片组"];
    assert_eq!(chip["planned_visits"], 4);
    assert_eq!(chip["updates"].as_array().unwrap().len(), 1);
    assert_eq!(chip["remaining"], 4);
    v["changes"] = json!([{"at":"2026-12-17T21:00:00Z","drops":{"先锋芯片组":4}}]);
    let out = run(v);
    assert_eq!(out["tasks"]["先锋芯片组"]["status"], "satisfied");
    assert_eq!(out["days"]["2026-12-17"][1]["remaining"], 4);
    assert_eq!(out["login_count"], 4);
}

#[test]
fn d4_unrouted_unknown_and_crafted_materials_have_distinct_meanings() {
    let mut v = sample();
    v["changes"] = json!([{"at":"2026-12-16T07:00:00+08:00","inventory":{"先锋双芯片":4}}]);
    let out = run(v.clone());
    assert_eq!(out["tasks"]["芯片助剂"]["kind"], "manual");
    assert_eq!(out["tasks"]["先锋双芯片"]["kind"], "craft");
    assert_eq!(out["tasks"]["先锋双芯片"]["status"], "satisfied");
    assert_eq!(out["tasks"]["先锋芯片组"]["status"], "released");
    let mut snap: Value = serde_json::from_slice(maa_harness::reserves::DEMO).unwrap();
    snap["inventory"].as_object_mut().unwrap().remove("研磨石");
    v["snapshot"] = snap;
    let out = run(v);
    assert_eq!(out["tasks"]["研磨石"]["status"], "needs_review");
    assert!(out["tasks"]["研磨石"]["remaining"].is_null());
    assert!(!out["review"].as_array().unwrap().is_empty());
}

#[test]
fn d5_temporary_fallback_leaves_the_chip_task_pending() {
    let out = run(sample());
    let fallback = &out["days"]["2026-12-17"][1];
    assert_eq!(fallback["decision"]["stage"], "1-7");
    assert!(fallback["task"].is_null());
    let next = &out["days"]["2026-12-18"][0];
    assert_eq!(next["task"], "近卫芯片");
    assert_eq!(next["remaining"], 5);
    assert_eq!(out["tasks"]["近卫芯片"]["status"], "satisfied");
    assert_eq!(out["tasks"]["近卫芯片"]["planned_visits"], 1);
    assert_eq!(out["tasks"]["芯片助剂"]["remaining"], 4);
}

#[test]
fn d6_plan_cli_is_deterministic_and_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scenario.json");
    fs::write(&path, timeline::DEMO).unwrap();
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_maa-harness"))
            .current_dir(dir.path())
            .args(["simulate", "--plan"])
            .args(args)
            .output()
            .unwrap()
    };
    let result = cli(&["scenario.json", "--json", "--days", "30"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, cli(&["--days", "30", "--json"]).stdout);
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["login_count"],
        90
    );
    assert!(
        String::from_utf8(cli(&[]).stdout)
            .unwrap()
            .contains("先锋芯片组")
    );
    assert_eq!(cli(&["--llm"]).status.code(), Some(2));
    assert_eq!(fs::read(path).unwrap(), timeline::DEMO);
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}
