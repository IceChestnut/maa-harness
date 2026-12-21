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

#[test]
fn p8_13_verify_job_events_accepts_single_trailing_all_tasks_completed() {
    let mut events: Vec<Value> = sample()["events"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(idx, e)| {
            json!({
                "seq": idx + 1,
                "at_ms": 1000 + idx,
                "kind": e["kind"],
                "task_id": e["payload"]["taskid"],
                "payload": e["payload"],
            })
        })
        .collect();
    events.push(json!({
        "seq": events.len() + 1,
        "at_ms": 2000,
        "kind": "AllTasksCompleted",
        "payload": {"finished_tasks": [17]}
    }));
    let exp = sample()["expected"].clone();
    let report = maa_harness::copilot::verify_job_events(
        "playcover",
        exp["task_id"].as_u64().unwrap() as u32,
        exp["stage_name"].as_str().unwrap(),
        exp["file_name"].as_str().unwrap(),
        &events,
    )
    .unwrap();
    assert!(report.evidence == maa_harness::copilot::Evidence::Candidate);
}

#[test]
fn p8_13_verify_job_events_tolerates_real_maacore_noise() {
    let mut events: Vec<Value> = sample()["events"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(idx, e)| {
            json!({
                "seq": idx + 1,
                "at_ms": 1000 + idx,
                "kind": e["kind"],
                "task_id": e["payload"]["taskid"],
                "payload": e["payload"],
            })
        })
        .collect();
    // Real `copilot_list` runs emit an ignored `NotUsePrts` ProcessTask probe
    // error, then task-id-less formation subtask events. Both are noise.
    events.insert(
        2,
        json!({
            "seq": 3, "at_ms": 1500, "kind": "SubTaskError", "task_id": 17,
            "payload": {
                "class": "asst::ProcessTask", "details": {}, "first": ["NotUsePrts"],
                "pre_task": "", "subtask": "ProcessTask", "taskchain": "Copilot",
                "taskid": 17, "uuid": "com.hypergryph.arknights"
            }
        }),
    );
    events.insert(
        3,
        json!({
            "seq": 4, "at_ms": 1600, "kind": "SubTaskStart", "task_id": 0,
            "payload": {
                "class": "asst::ProcessTask",
                "details": {"task": "BattleQuickFormationSkill-SwipeToTheDown"},
                "first": ["BattleQuickFormationSkill-SwipeToTheDown"],
                "subtask": "ProcessTask", "taskchain": "Copilot", "taskid": 0,
                "uuid": "com.hypergryph.arknights"
            }
        }),
    );
    events.insert(
        4,
        json!({
            "seq": 5, "at_ms": 1700, "kind": "SubTaskCompleted", "task_id": 0,
            "payload": {
                "class": "asst::ProcessTask",
                "details": {"task": "BattleQuickFormationSkill-SwipeToTheDown"},
                "first": ["BattleQuickFormationSkill-SwipeToTheDown"],
                "subtask": "ProcessTask", "taskchain": "Copilot", "taskid": 0,
                "uuid": "com.hypergryph.arknights"
            }
        }),
    );
    let exp = sample()["expected"].clone();
    let report = maa_harness::copilot::verify_job_events(
        "playcover",
        exp["task_id"].as_u64().unwrap() as u32,
        exp["stage_name"].as_str().unwrap(),
        exp["file_name"].as_str().unwrap(),
        &events,
    )
    .unwrap();
    assert!(report.evidence == maa_harness::copilot::Evidence::Candidate);
}

#[test]
fn p8_13_verify_job_events_rejects_succeeded_without_stars_and_extra_events() {
    let exp = sample()["expected"].clone();
    let missing_events: Vec<Value> = serde_json::from_str::<Value>(MISSING).unwrap()["events"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(idx, e)| {
            json!({
                "seq": idx + 1,
                "at_ms": 1000 + idx,
                "kind": e["kind"],
                "task_id": e["payload"]["taskid"],
                "payload": e["payload"],
            })
        })
        .collect();
    let report = maa_harness::copilot::verify_job_events(
        "playcover",
        exp["task_id"].as_u64().unwrap() as u32,
        exp["stage_name"].as_str().unwrap(),
        exp["file_name"].as_str().unwrap(),
        &missing_events,
    )
    .unwrap();
    assert!(report.evidence == maa_harness::copilot::Evidence::Unconfirmed);

    // Extra AllTasksCompleted before the end must not validate.
    let mut bad = missing_events.clone();
    bad.push(json!({"seq": 99, "at_ms": 9999, "kind": "AllTasksCompleted", "payload": {}}));
    bad.push(json!({"seq": 100, "at_ms": 10000, "kind": "AllTasksCompleted", "payload": {}}));
    assert!(
        maa_harness::copilot::verify_job_events(
            "playcover",
            exp["task_id"].as_u64().unwrap() as u32,
            exp["stage_name"].as_str().unwrap(),
            exp["file_name"].as_str().unwrap(),
            &bad,
        )
        .is_err()
    );
}
