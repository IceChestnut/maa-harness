use std::process::Command;

#[test]
fn reports_package_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    let expected = format!("maa-harness {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), expected);
}

#[test]
fn rejects_unknown_commands() {
    let output = Command::new(env!("CARGO_BIN_EXE_maa-harness"))
        .arg("unknown")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!output.stderr.is_empty());
}

#[test]
fn dry_run_is_required_and_model_use_is_opt_in() {
    let root = tempfile::tempdir().unwrap();
    let command = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_maa-harness"))
            .current_dir(root.path())
            .env("MAA_LLM_BASE_URL", "invalid")
            .env("MAA_LLM_MODEL", "example")
            .args(args)
            .output()
            .unwrap()
    };
    assert_eq!(command(&["run", "--llm"]).status.code(), Some(2));
    assert_eq!(command(&["--dry-run", "--llm"]).status.code(), Some(1));
    assert!(!root.path().join("state").exists());
    assert!(
        command(&["--dry-run", "--data-dir", "demo"])
            .status
            .success()
    );
    assert!(root.path().join("demo/state/activity_state.json").exists());
}
