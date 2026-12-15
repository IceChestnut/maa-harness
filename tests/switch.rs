use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(dir: &Path, mode: &str, exit: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
        .current_dir(dir)
        .args(["run", "--dry-run", "--switch-check", mode, "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(exit), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn c1_switch_only_in_a_private_temp_directory() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(dir.join("daily.json"), "untouched").unwrap();
    let result = run(dir, "normal", 0);
    assert_eq!(result["state"]["daily_config_switched"], true);
    assert_eq!(result["switch_check"]["backup_verified"], true);
    assert_eq!(result["switch_check"]["readback_verified"], true);
    assert_eq!(result["switch_check"]["restored"], false);
    assert_eq!(
        fs::read_to_string(dir.join("daily.json")).unwrap(),
        "untouched"
    );
    assert!(!dir.join("daily.json.bak").exists());
    let completed = run(dir, "normal", 0);
    assert_eq!(completed["steps"], 0);
    assert_eq!(completed["switch_check"], Value::Null);
}

#[test]
fn c5_rollback_keeps_stage_progress_and_can_resume_without_a_fight() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(dir.path(), "rollback", 3);
    assert_eq!(result["outcome"], "switch_failed");
    assert_eq!(result["state"]["daily_config_switched"], false);
    assert_eq!(result["switch_check"]["restored"], true);
    assert_eq!(result["switch_check"]["readback_verified"], false);
    let resumed = run(dir.path(), "normal", 0);
    assert_eq!(result["state"]["stages"], resumed["state"]["stages"]);
    assert_eq!(resumed["steps"], 2);
    let trace = fs::read_to_string(dir.path().join(resumed["trace"].as_str().unwrap())).unwrap();
    assert!(!trace.contains("run_maa_copilot"));
}

#[test]
fn switch_check_never_accepts_an_external_config_path() {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
        .current_dir(dir.path())
        .args(["run", "--dry-run", "--switch-check", "daily.json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}
