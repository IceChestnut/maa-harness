use serde_json::Value;
use std::{
    process::Command,
    time::{Duration, Instant},
};

fn check(case: &str, exit: i32) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_maa-harness"));
    let child = cmd
        .current_dir(dir.path())
        .args(["worker-check", case])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let parent_pid = child.id();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(exit), "{case}: {output:?}");
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["mode"], "mock");
    assert_ne!(
        report["worker_pid"].as_u64().unwrap(),
        u64::from(parent_pid)
    );
    if exit == 3 {
        assert_eq!(report["evidence"], "unconfirmed")
    }
    report
}

#[test]
fn w1_round_trips_callbacks_from_an_isolated_process() {
    let report = check("normal", 0);
    assert_eq!(report["evidence"], "candidate_3star");
    assert_eq!(report["callback_count"], 5);
    assert_eq!(report["library_version"], "mock-core-1");
    assert_eq!(report["resource_version"], "mock-assets-1");
}

#[test]
fn w2_clean_exit_without_stars_is_insufficient() {
    assert_eq!(check("missing-stars", 3)["reason"], "missing_stars");
}

#[test]
fn w3_load_errors_do_not_emit_events() {
    for (case, reason) in [
        ("missing-library", "missing_library"),
        ("load-error", "load_error"),
    ] {
        let report = check(case, 3);
        assert_eq!(report["reason"], reason);
        assert_eq!(report["callback_count"], 0);
    }
}

#[test]
fn w4_nonzero_or_hung_child_cannot_report_success() {
    let start = Instant::now();
    assert_eq!(check("timeout", 3)["reason"], "timeout");
    assert!(start.elapsed() < Duration::from_secs(8));
    assert_eq!(check("crash", 3)["reason"], "abnormal_exit");
    assert_eq!(check("normal", 0)["reason"], "matched_sequence");
}

#[test]
fn w5_invalid_responses_fail_closed() {
    for case in ["wrong-id", "malformed"] {
        assert_eq!(check(case, 3)["reason"], "protocol_error");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
        .args(["worker-check", "real"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}
