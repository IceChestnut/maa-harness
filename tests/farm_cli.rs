use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn r7_cli_reads_the_snapshot_without_changing_files_or_using_models() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("snapshot.json");
    fs::write(&input, maa_harness::reserves::DEMO).unwrap();
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_maa-harness"))
            .current_dir(root.path())
            .env("MAA_LLM_BASE_URL", "invalid")
            .arg("plan-farm")
            .args(args)
            .output()
            .unwrap()
    };
    let default = cli(&["--json"]);
    assert!(default.status.success());
    assert_eq!(
        default.stdout,
        cli(&["snapshot.json", "--period", "off", "--json"]).stdout
    );
    let event = cli(&["--period", "event", "--json", "snapshot.json"]);
    assert!(event.status.success());
    let json: Value = serde_json::from_slice(&event.stdout).unwrap();
    assert_eq!(json["decision"]["stage"], "EV-8");
    let text = String::from_utf8(cli(&[]).stdout).unwrap();
    assert!(text.contains("PR-C-2") && text.contains("先锋芯片组"));
    assert_eq!(cli(&["--llm"]).status.code(), Some(2));
    assert_eq!(cli(&["--period", "unknown"]).status.code(), Some(2));
    assert_eq!(cli(&["missing.json"]).status.code(), Some(1));
    assert_eq!(fs::read(input).unwrap(), maa_harness::reserves::DEMO);
    assert_eq!(root.path().read_dir().unwrap().count(), 1);
}
