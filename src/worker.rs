//! Single-use, offline process boundary. Only the parent can interpret evidence.
use crate::{
    Result,
    copilot::{self, Report},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    process::{self, Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

const LIMIT: usize = 64 * 1024;
const PROTOCOL: u8 = 1;

#[derive(Serialize, Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub enum Scenario {
    Normal,
    MissingStars,
    MissingLibrary,
    LoadError,
    Timeout,
    Crash,
    WrongId,
    Malformed,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    protocol: u8,
    id: String,
    scenario: Scenario,
}

#[derive(Serialize)]
pub struct Check {
    mode: &'static str,
    worker_pid: u32,
    callback_count: usize,
    library_version: Option<String>,
    resource_version: Option<String>,
    #[serde(flatten)]
    pub verification: Report,
}

// The mock child accepts no file path, arbitrary command, device or network address.
pub fn mock_child() -> Result<()> {
    let mut buf = Vec::new();
    io::stdin().take(1025).read_to_end(&mut buf)?;
    if buf.len() > 1024 {
        return Err("worker request too large".into());
    }
    let req: Request = serde_json::from_slice(&buf)?;
    if req.protocol != PROTOCOL || req.id.is_empty() {
        return Err("invalid worker request".into());
    }
    let scenario = req.scenario;
    let id = if scenario == Scenario::WrongId {
        "foreign"
    } else {
        &req.id
    };
    let mut out = io::stdout().lock();
    let mut send =
        |kind: &str, data: Value| writeln!(out, "{}", json!({"id":id,"kind":kind,"data":data}));
    if matches!(scenario, Scenario::MissingLibrary | Scenario::LoadError) {
        send("error", json!(scenario))?;
        return Ok(());
    }
    if scenario == Scenario::Malformed {
        writeln!(out, "invalid")?;
        return Ok(());
    }
    send(
        "ready",
        json!({"protocol":PROTOCOL,"library":"mock-core-1","resources":"mock-assets-1"}),
    )?;
    let fixture = if scenario == Scenario::MissingStars {
        include_str!("../examples/copilot/missing-stars.json")
    } else {
        include_str!("../examples/copilot/normal.json")
    };
    let mut record: Value = serde_json::from_str(fixture)?;
    for event in record["events"].as_array_mut().unwrap() {
        event["instance_id"] = json!(id);
        send("callback", event.take())?;
    }
    send("done", Value::Null)?;
    out.flush()?;
    // Faults happen after output so an early "done" cannot mask a failed process.
    match scenario {
        Scenario::Crash => process::exit(70),
        Scenario::Timeout => thread::sleep(Duration::from_secs(15)),
        _ => {}
    }
    Ok(())
}

fn wait(child: &mut Child, deadline: Instant) -> io::Result<Option<process::ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub fn check(scenario: Scenario) -> Result<Check> {
    let id = format!(
        "{}-{}",
        process::id(),
        SystemTime::UNIX_EPOCH.elapsed()?.as_nanos()
    );
    let request = Request {
        protocol: PROTOCOL,
        id,
        scenario,
    };
    let mut bytes = serde_json::to_vec(&request)?;
    bytes.push(b'\n');
    let mut child = Command::new(std::env::current_exe()?)
        .arg("__mock-worker")
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let pid = child.id();
    let timeout = if scenario == Scenario::Timeout {
        Duration::from_millis(600)
    } else {
        Duration::from_secs(5)
    };
    let deadline = Instant::now() + timeout;
    let stdout = child.stdout.take().unwrap();
    // Drain concurrently: waiting before reading a full pipe can deadlock both processes.
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        stdout
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut buf)
            .map(|_| buf)
    });
    // Finish the request and close stdin before waiting for the child to parse it.
    let sent = child.stdin.take().unwrap().write_all(&bytes);
    let status = sent.and_then(|_| wait(&mut child, deadline));
    if !matches!(status, Ok(Some(_))) {
        let _ = child.kill();
        child.wait()?;
    }
    let buf = reader.join().map_err(|_| "worker reader panicked")??;
    let report = |reason| Check {
        mode: "mock",
        worker_pid: pid,
        callback_count: 0,
        library_version: None,
        resource_version: None,
        verification: Report::unconfirmed(reason),
    };
    match status? {
        None => Ok(report("timeout")),
        Some(s) if !s.success() => Ok(report("abnormal_exit")),
        _ => Ok(decode(&buf, &request.id, pid).unwrap_or_else(|| report("protocol_error"))),
    }
}

fn decode(buf: &[u8], id: &str, pid: u32) -> Option<Check> {
    if buf.len() > LIMIT || !buf.ends_with(b"\n") {
        return None;
    }
    let mut lines = std::str::from_utf8(buf).ok()?.lines().map(|s| {
        let msg: Value = serde_json::from_str(s).ok()?;
        (msg["id"] == id).then_some(msg)
    });
    let header = lines.next()??;
    let data = &header["data"];
    if header["kind"] == "error" && lines.next().is_none() {
        let reason = match data.as_str()? {
            "missing-library" => "missing_library",
            "load-error" => "load_error",
            _ => return None,
        };
        return Some(Check {
            mode: "mock",
            worker_pid: pid,
            callback_count: 0,
            library_version: None,
            resource_version: None,
            verification: Report::unconfirmed(reason),
        });
    }
    if header["kind"] != "ready"
        || data["protocol"] != PROTOCOL
        || data["library"].as_str()?.trim().is_empty()
        || data["resources"].as_str()?.trim().is_empty()
    {
        return None;
    }
    let mut events = vec![];
    loop {
        let frame = lines.next()??;
        match frame["kind"].as_str()? {
            "callback" => events.push(frame.get("data")?.clone()),
            "done" if frame.get("data") == Some(&Value::Null) && lines.next().is_none() => break,
            _ => return None,
        }
    }
    // These expectations belong to the parent. Do not trust identity supplied by the child.
    let record = json!({
        "expected": {
            "instance_id":id, "task_id":17,
            "stage_name":"mock_stage_02", "file_name":"20001.json"
        },
        "events":events
    });
    let verification = copilot::verify_bytes(&serde_json::to_vec(&record).ok()?).ok()?;
    Some(Check {
        mode: "mock",
        worker_pid: pid,
        callback_count: events.len(),
        library_version: Some(data["library"].as_str()?.into()),
        resource_version: Some(data["resources"].as_str()?.into()),
        verification,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_incomplete_duplicate_and_oversized_frames() {
        let ready = "{\"id\":\"a\",\"kind\":\"ready\",\"data\":{\"protocol\":1,\"library\":\"l\",\"resources\":\"r\"}}\n";
        let done = "{\"id\":\"a\",\"kind\":\"done\",\"data\":null}\n";
        for input in [
            ready.to_string(),
            format!("{ready}{done}").replace("\"library\":\"l\"", "\"library\":\"\""),
            format!("{ready}{done}").replace("\"protocol\":1", "\"protocol\":2"),
            format!("{ready}{done}").replace("null", "true"),
            format!("{ready}{done}{done}"),
            format!("{ready}{}{done}", " ".repeat(LIMIT)),
        ] {
            assert!(decode(input.as_bytes(), "a", 1).is_none());
        }
    }
}
