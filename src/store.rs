use crate::{Result, activity::Activity, agent::Event};
use serde_json::json;
use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut pending = NamedTempFile::new_in(dir)?;
    pending.write_all(bytes)?;
    pending.as_file().sync_all()?;
    pending.persist(path)?;
    Ok(())
}

pub struct Store {
    root: PathBuf,
    _lock: File,
    trace: File,
    pub trace_path: PathBuf,
    pub run_id: String,
}

impl Store {
    pub fn open(root: &Path) -> Result<(Self, Activity)> {
        let dir = root.join("state");
        fs::create_dir_all(&dir)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("activity.lock"))?;
        lock.try_lock()
            .map_err(|_| "无法锁定存档，检查是否有其他运行中的演练")?;
        let state: Activity = match fs::read(dir.join("activity_state.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == ErrorKind::NotFound => Activity::default(),
            Err(e) => return Err(e.into()),
        };
        if !state.valid() {
            return Err("存档与演练不匹配或进度无效，原文件已保留".into());
        }
        let logs = root.join("logs/traces");
        fs::create_dir_all(&logs)?;
        let stamp = std::time::UNIX_EPOCH.elapsed()?.as_nanos();
        let run_id = format!("{stamp}-{}", std::process::id());
        let trace_path = logs.join(format!("{run_id}.jsonl"));
        let trace = File::create_new(&trace_path)?;
        Ok((
            Self {
                root: dir,
                _lock: lock,
                trace,
                trace_path,
                run_id,
            },
            state,
        ))
    }

    pub fn record(&mut self, state: &Activity, event: &Event) -> Result<()> {
        let mut line = json!(event);
        line["run_id"] = json!(self.run_id);
        line["type"] = json!("tool_call");
        writeln!(self.trace, "{line}")?;
        if event.guardrail_passed {
            atomic_write(
                &self.root.join("activity_state.json"),
                &serde_json::to_vec_pretty(state)?,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_writer_per_directory() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(dir.path()).unwrap();
        assert!(Store::open(dir.path()).is_err());
        drop(store);
        assert!(Store::open(dir.path()).is_ok());
    }
}
