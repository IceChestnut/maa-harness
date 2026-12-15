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
