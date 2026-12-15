//! Temporary exercise only. No caller can supply a configuration path.
use crate::{
    Result,
    activity::{Activity, STAGES},
    store::atomic_write,
};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};
use tempfile::TempDir;

const DAILY: &[u8] = br#"{
  "fixture":"mock-daily-v1",
  "tasks":[
    {"type":"Infrast","params":{"mode":0}},
    {"type":"Fight","params":{"stage":"1-7","stone":0,"times":6}}
  ]
}"#;

#[derive(Clone, Copy)]
pub enum Check {
    Normal,
    Rollback,
}

#[derive(serde::Serialize)]
pub(crate) struct Receipt {
    backup_verified: bool,
    pub readback_verified: bool,
    restored: bool,
}

struct Capabilities {
    auto_deploy: bool,
    navigable: bool,
}

fn eligible(state: &Activity, caps: Capabilities) -> bool {
    state.valid()
        && state.next_stage().is_none()
        && !state.daily_config_switched
        && caps.auto_deploy
        && caps.navigable
}

pub(crate) fn rehearse(state: &Activity, mode: Check) -> Result<Receipt> {
    let supported = state.target_farm_stage == STAGES[1];
    if !eligible(
        state,
        Capabilities {
            auto_deploy: supported,
            navigable: supported,
        },
    ) {
        return Err("ineligible mock stage".into());
    }
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("daily.json"), DAILY)?;
    switch(&dir, &state.target_farm_stage, |path, bytes| {
        atomic_write(path, bytes)?;
        if matches!(mode, Check::Rollback) {
            // Simulate an intervening writer after the atomic replacement.
            fs::write(path, b"{}")?;
        }
        Ok(())
    })
}

fn plan(original: &[u8], target: &str) -> Result<Value> {
    let mut config: Value = serde_json::from_slice(original)?;
    if config["fixture"] != "mock-daily-v1" {
        return Err("unknown fixture".into());
    }
    let tasks = config["tasks"].as_array_mut().ok_or("missing tasks")?;
    let mut found = false;
    for task in tasks {
        let kind = task["type"].as_str().ok_or("invalid task")?;
        if kind != "Fight" {
            continue;
        }
        if found || task.get("variants").is_some() {
            return Err("ambiguous Fight task".into());
        }
        let params = &mut task["params"];
        if params["stone"].as_u64() != Some(0)
            || params["stage"].as_str().is_none_or(|s| s.trim().is_empty())
        {
            return Err("invalid Fight parameters".into());
        }
        params["stage"] = json!(target);
        found = true;
    }
    if !found {
        return Err("no Fight task".into());
    }
    Ok(config)
}

fn switch(
    dir: &TempDir,
    target: &str,
    replace: impl FnOnce(&Path, &[u8]) -> std::io::Result<()>,
) -> Result<Receipt> {
    let active = dir.path().join("daily.json");
    let backup = dir.path().join("daily.json.bak");
    let original = fs::read(&active)?;
    let expected = plan(&original, target)?;
    let bytes = serde_json::to_vec_pretty(&expected)?;
    let mut file = File::create_new(&backup)?;
    file.write_all(&original)?;
    file.sync_all()?;
    drop(file);
    let saved = fs::read(&backup)?;
    if saved != original {
        return Err("backup mismatch".into());
    }

    let replaced = replace(&active, &bytes).is_ok();
    let after = fs::read(&active).ok();
    let verified = replaced && after.as_ref() == Some(&bytes);
    let restored = !verified && after.as_ref() != Some(&saved);
    if restored {
        atomic_write(&active, &saved)?;
        if fs::read(&active)? != original {
            return Err("recovery mismatch".into());
        }
    }
    Ok(Receipt {
        backup_verified: true,
        readback_verified: verified,
        restored,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("daily.json"), DAILY).unwrap();
        dir
    }

    #[test]
    fn c1_changes_only_stage_and_preserves_exact_backup() {
        let dir = fixture();
        switch(&dir, "EV-2", atomic_write).unwrap();
        assert_eq!(fs::read(dir.path().join("daily.json.bak")).unwrap(), DAILY);
        let mut expected: Value = serde_json::from_slice(DAILY).unwrap();
        expected["tasks"][1]["params"]["stage"] = json!("EV-2");
        let actual = fs::read(dir.path().join("daily.json")).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&actual).unwrap(), expected);
    }

    #[test]
    fn c2_every_capability_is_required() {
        use crate::agent::{Offline, Session};
        let mut s = Session::default();
        let caps = |auto_deploy, navigable| Capabilities {
            auto_deploy,
            navigable,
        };
        assert!(!eligible(&s.game.state, caps(true, true)));
        for _ in 0..7 {
            s.advance(&mut Offline).unwrap();
        }
        assert!(!eligible(&s.game.state, caps(true, false)));
        assert!(!eligible(&s.game.state, caps(false, true)));
        assert!(eligible(&s.game.state, caps(true, true)));
    }

    #[test]
    fn c3_invalid_or_ambiguous_input_is_untouched() {
        let fight = json!({"type":"Fight","params":{"stage":"1-7","stone":0}});
        let mut cases = vec![b"{".to_vec()];
        for tasks in [
            json!([]),
            json!([fight, fight]),
            json!([{"type":"Fight","params":{}}]),
            json!([{"type":"Fight","params":{"stage":"1-7","stone":1}}]),
            json!([{"type":"Fight","params":{"stage":"1-7","stone":false}}]),
        ] {
            cases.push(
                serde_json::to_vec(&json!({"fixture":"mock-daily-v1","tasks":tasks})).unwrap(),
            );
        }
        for bytes in cases {
            let dir = fixture();
            let path = dir.path().join("daily.json");
            fs::write(&path, &bytes).unwrap();
            assert!(switch(&dir, "EV-2", atomic_write).is_err());
            assert_eq!(fs::read(path).unwrap(), bytes);
            assert!(!dir.path().join("daily.json.bak").exists());
        }
    }

    #[test]
    fn c4_precommit_failure_and_existing_backup_preserve_files() {
        let dir = fixture();
        let report = switch(&dir, "EV-2", |_, _| {
            Err(std::io::ErrorKind::PermissionDenied.into())
        })
        .unwrap();
        assert!(!report.readback_verified);
        assert!(!report.restored);
        let backup = dir.path().join("daily.json.bak");
        fs::write(&backup, b"older").unwrap();
        assert!(switch(&dir, "EV-2", atomic_write).is_err());
        assert_eq!(fs::read(&backup).unwrap(), b"older");
        assert_eq!(fs::read(dir.path().join("daily.json")).unwrap(), DAILY);
    }

    #[test]
    fn c5_recovers_the_original_bytes_after_partial_write() {
        let dir = fixture();
        let report = switch(&dir, "EV-2", |path, _| fs::write(path, b"{")).unwrap();
        assert!(report.restored);
        assert!(!report.readback_verified);
        assert_eq!(fs::read(dir.path().join("daily.json")).unwrap(), DAILY);
    }
}
