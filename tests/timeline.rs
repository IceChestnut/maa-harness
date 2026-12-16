use maa_harness::timeline::{self, simulate};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn sample() -> Value {
    // Keep these regression cases on the pre-calendar, manually scheduled fixture.
    serde_json::from_slice(include_bytes!("../examples/timeline/demo.json")).unwrap()
}
fn run(input: Value) -> Value {
    serde_json::to_value(simulate(&serde_json::to_vec(&input).unwrap(), None).unwrap()).unwrap()
}

#[test]
fn t3_uses_start_offset_and_exact_half_open_window() {
    let data = json!({
        "start":"2028-02-28T20:00:00+08:00","days":1,"logins":["08:00","20:00","00:00"],
        "changes":[
            {"at":"2028-02-29T20:00:00+08:00","period":"off"},
            {"at":"2028-02-28T12:00:00Z","period":"event"}
        ]
    });
    let report = run(data);
    assert_eq!(report["end"], "2028-02-29T20:00:00+08:00");
    let ticks = report["ticks"].as_array().unwrap();
    assert_eq!(ticks.len(), 3);
    assert_eq!(ticks[0]["period"], "event");
    assert_eq!(ticks[0]["elapsed_minutes"], 0);
    assert_eq!(ticks[1]["at"], "2028-02-29T00:00:00+08:00");
    assert_eq!(ticks[2]["elapsed_minutes"], 720);
    let year = run(json!({"start":"2026-12-31T23:00:00Z","days":1,"logins":["00:00"]}));
    assert_eq!(year["ticks"][0]["at"], "2027-01-01T00:00:00Z");
}

#[test]
fn t4_applies_changes_before_login_even_when_input_is_unsorted() {
    let mut v = sample();
    let expected = run(v.clone());
    v["changes"].as_array_mut().unwrap().reverse();
    v["logins"].as_array_mut().unwrap().reverse();
    assert_eq!(run(v), expected);
    let ticks = expected["ticks"].as_array().unwrap();
    assert_eq!(ticks[0]["decision"], Value::Null);
    assert_eq!(ticks[2]["decision"]["stage"], "EV-7");
    assert_eq!(ticks[3]["decision"], Value::Null);
    assert_eq!(ticks[4]["decision"]["stage"], "EV-6");
    assert_eq!(ticks[5]["decision"]["stage"], "PR-C-2");
}

#[test]
fn t5_thirty_days_are_reproducible_without_sleep_or_files() {
    let dir = tempfile::tempdir().unwrap();
    let invoke = || {
        Command::new(env!("CARGO_BIN_EXE_maa-harness"))
            .current_dir(dir.path())
            .args(["simulate", "--days", "30", "--json"])
            .output()
            .unwrap()
    };
    let a = invoke();
    assert!(a.status.success(), "{a:?}");
    assert_eq!(a.stdout, invoke().stdout);
    let result: Value = serde_json::from_slice(&a.stdout).unwrap();
    assert_eq!(result["login_count"], 90);
    assert_eq!(result["end"], "2027-01-15T04:00:00+08:00");
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn t6_temporarily_uses_one_seven_then_resumes_chip_reserves() {
    let mut v = sample();
    let full = run(v.clone());
    let stages: Vec<_> = full["ticks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["decision"]["stage"].as_str())
        .collect();
    assert_eq!(stages.len(), 21);
    let visits: Vec<_> = full["ticks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| !t["decision"].is_null())
        .collect();
    assert_eq!(visits[4]["pending_chip_types"], 2);
    assert_eq!(visits[9]["pending_chip_types"], 0);
    assert_eq!(
        &stages[..10],
        &[
            "EV-8", "EV-7", "EV-6", "PR-C-2", "1-7", "1-7", "PR-D-1", "PR-D-2", "PR-D-2", "1-7"
        ]
    );
    let mut snapshot: Value = serde_json::from_slice(maa_harness::reserves::DEMO).unwrap();
    snapshot["inventory"]
        .as_object_mut()
        .unwrap()
        .remove("晶簇样本");
    v["snapshot"] = snapshot;
    let out = run(v);
    assert_eq!(out["ticks"][1]["decision"]["reason"], "needs_review");
    assert!(
        out["ticks"][1]["review_hint"]
            .as_str()
            .unwrap()
            .contains("晶簇样本")
    );
    assert_eq!(out["ticks"][2]["decision"]["stage"], "EV-7");
}

#[test]
fn t7_rejects_ambiguous_or_out_of_bounds_changes() {
    for (field, value) in [
        ("/days", json!(0)),
        ("/days", json!(31)),
        ("/start", json!("2026-12-16T04:00:00")),
        ("/logins", json!(["08:00", "08:00"])),
        ("/logins", json!(["24:01"])),
        ("/changes/0/at", json!("2026-12-15T00:00:00Z")),
        ("/changes/0/at", json!("2026-12-16T06:00:00Z")),
        ("/changes/0/at", json!("2026-12-16T04:00:01+08:00")),
        ("/changes/0", json!({"at":"2026-12-16T05:00:00+08:00"})),
        ("/changes/3/open", json!({"UNKNOWN":false})),
    ] {
        let mut v = sample();
        *v.pointer_mut(field).unwrap() = value;
        assert!(
            simulate(&serde_json::to_vec(&v).unwrap(), None).is_err(),
            "{field}"
        );
    }
}

#[test]
fn t7_cli_is_read_only_and_accepts_no_execution_flags() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("timeline.json");
    fs::write(&file, timeline::DEMO).unwrap();
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_maa-harness"))
            .current_dir(dir.path())
            .arg("simulate")
            .args(args)
            .output()
            .unwrap()
    };
    let report = invoke(&["timeline.json", "--json", "--days", "1"]);
    let v: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(v["login_count"], 3);
    assert_eq!(fs::read(&file).unwrap(), timeline::DEMO);
    for arg in ["--llm", "--days", "--data-dir"] {
        assert_eq!(invoke(&[arg]).status.code(), Some(2));
    }
    fs::write(&file, vec![b' '; 2 * 1024 * 1024 + 1]).unwrap();
    assert_eq!(invoke(&["timeline.json"]).status.code(), Some(1));
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}
