use serde_json::{Value, json};
use std::{fs, process::Command};

const NORMAL: &str = include_str!("../examples/copilot/normal.json");
const MISSING: &str = include_str!("../examples/copilot/missing-stars.json");

fn sample() -> Value {
    serde_json::from_str(NORMAL).unwrap()
}

fn replay(input: &str, code: i32) -> Value {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("sample.json"), input).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
        .current_dir(dir.path())
        .args(["verify-copilot", "sample.json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(
        fs::read_to_string(dir.path().join("sample.json")).unwrap(),
        input
    );
    if code == 1 {
        assert!(!out.stderr.is_empty());
        assert!(out.stdout.is_empty());
        return Value::Null;
    }
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["evidence"],
        if code == 0 {
            "candidate_3star"
        } else {
            "unconfirmed"
        }
    );
    assert!(v["reason"].as_str().is_some_and(|s| !s.is_empty()));
    v
}

#[test]
fn v1_requires_ordered_evidence_and_never_writes_state() {
    replay(NORMAL, 0);
}

#[test]
fn v2_incomplete_repeated_and_unordered_records() {
    assert_eq!(replay(MISSING, 3)["reason"], "missing_stars");
    for i in [0, 1, 3, 4] {
        let mut v = sample();
        v["events"].as_array_mut().unwrap().remove(i);
        replay(&v.to_string(), 3);
    }
    let mut events = sample();
    events["events"].as_array_mut().unwrap().swap(1, 3);
    replay(&events.to_string(), 3);
    let mut v = sample();
    v["events"]
        .as_array_mut()
        .unwrap()
        .insert(2, sample()["events"][1].clone());
    replay(&v.to_string(), 3);
}

#[test]
fn v3_mixed_identities_never_validate() {
    for (path, replacement) in [
        ("/events/3/instance_id", json!("another")),
        ("/events/2/payload/taskid", json!(18)),
        ("/events/1/payload/taskchain", json!("Fight")),
        ("/events/1/payload/details/file_name", json!("other.json")),
        ("/events/1/payload/details/stage_name", json!("other")),
        ("/events/3/payload/subtask", json!("OtherTask")),
    ] {
        let mut v = sample();
        *v.pointer_mut(path).unwrap() = replacement;
        replay(&v.to_string(), 3);
    }
}

#[test]
fn v4_conflicting_or_trailing_events_invalidate_the_attempt() {
    for task in [
        "StageDrops-Stars-Adverse",
        "StageDrops-Stars-2",
        "FightMissionFailed",
    ] {
        let mut v = sample();
        v["events"][2]["payload"]["details"]["task"] = json!(task);
        replay(&v.to_string(), 3);
    }
    for kind in [
        "TaskChainStopped",
        "TaskChainError",
        "SubTaskError",
        "Unknown",
    ] {
        let mut v = sample();
        v["events"][2]["kind"] = json!(kind);
        replay(&v.to_string(), 3);
    }
    let mut v = sample();
    v["events"]
        .as_array_mut()
        .unwrap()
        .push(sample()["events"][2].clone());
    replay(&v.to_string(), 3);
}

#[test]
fn v5_rejects_invalid_records_and_missing_paths() {
    for bad in ["{", "{}"] {
        replay(bad, 1);
    }
    let mut v = sample();
    v["expected"]["file_name"] = json!("  ");
    replay(&v.to_string(), 1);
    let exe = env!("CARGO_BIN_EXE_maa-harness");
    for (args, code) in [
        (vec!["verify-copilot"], 2),
        (vec!["verify-copilot", "absent.json"], 1),
    ] {
        let out = Command::new(exe).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(code));
    }
}
