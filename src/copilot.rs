//! Offline evidence only. A candidate never grants permission to change game state.
use crate::Result;
use serde::{Deserialize, Serialize};
use std::{fs::File, io::Read, path::Path};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const LOAD: &str = "CopilotListLoadTaskFileSuccess";
const STARS: &str = "StageDrops-Stars-3";

#[derive(Deserialize)]
struct Recording {
    expected: Expected,
    events: Vec<Event>,
}

#[derive(Deserialize)]
struct Expected {
    instance_id: String,
    task_id: u32,
    stage_name: String,
    file_name: String,
}

#[derive(Deserialize)]
struct Event {
    instance_id: String,
    kind: String,
    payload: Payload,
}

#[derive(Deserialize)]
struct Payload {
    taskid: u32,
    taskchain: String,
    subtask: Option<String>,
    what: Option<String>,
    #[serde(default)]
    details: Details,
}

#[derive(Default, Deserialize)]
struct Details {
    task: Option<String>,
    stage_name: Option<String>,
    file_name: Option<String>,
    stars: Option<u32>,
}

#[derive(Serialize)]
pub struct Report {
    pub evidence: Evidence,
    reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_number: Option<usize>,
}

impl Report {
    pub(crate) fn unconfirmed(reason: &'static str) -> Self {
        Self {
            evidence: Evidence::Unconfirmed,
            reason,
            event_number: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub enum Evidence {
    #[serde(rename = "candidate_3star")]
    Candidate,
    #[serde(rename = "unconfirmed")]
    Unconfirmed,
}

#[derive(PartialEq)]
enum Phase {
    Waiting,
    Started,
    Loaded,
    Stars,
    Ended,
}

pub fn verify(path: &Path) -> Result<Report> {
    let mut buf = Vec::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut buf)?;
    verify_bytes(&buf)
}

pub(crate) fn verify_bytes(buf: &[u8]) -> Result<Report> {
    if buf.len() as u64 > MAX_BYTES {
        return Err("回放文件超过 8 MiB".into());
    }
    let record: Recording = serde_json::from_slice(buf)?;
    let expected = &record.expected;
    if expected.task_id == 0
        || [
            &expected.instance_id,
            &expected.stage_name,
            &expected.file_name,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
    {
        return Err("预期实例、任务、关卡和作业标识必须有效".into());
    }
    for e in &record.events {
        let p = &e.payload;
        if e.instance_id.trim().is_empty()
            || p.taskid == 0
            || p.taskchain.trim().is_empty()
            || e.kind.trim().is_empty()
        {
            return Err("回调缺少有效的身份或事件类型".into());
        }
    }
    Ok(inspect(record))
}

/// Verify raw events returned by `maa-mcp`'s `maa_get_job_events` (P8-13).
///
/// A daemon job's `succeeded` state is never sufficient evidence: this adapter
/// converts each `{kind, payload}` event (binding `device_id` as `instance_id`)
/// and runs the same strict state machine as [`verify`]. A single trailing
/// `AllTasksCompleted` emitted by MaaCore after `TaskChainCompleted` is
/// accepted only if it is the last event and contains no conflicting result.
pub fn verify_job_events(
    device_id: &str,
    expected_task_id: u32,
    stage_name: &str,
    file_name: &str,
    raw_events: &[serde_json::Value],
) -> Result<Report> {
    if expected_task_id == 0
        || [device_id, stage_name, file_name]
            .iter()
            .any(|s| s.trim().is_empty())
    {
        return Err("预期设备、任务、关卡和作业标识必须有效".into());
    }
    let slice = match raw_events.last() {
        Some(last)
            if last.get("kind").and_then(serde_json::Value::as_str)
                == Some("AllTasksCompleted") =>
        {
            if let Some(payload) = last.get("payload")
                && let Ok(parsed) = serde_json::from_value::<Payload>(payload.clone())
            {
                let task = parsed.details.task.as_deref().unwrap_or_default();
                if (task.starts_with("StageDrops-Stars-") && task != STARS)
                    || task == "FightMissionFailed"
                    || parsed.details.stars.is_some_and(|n| n != 3)
                {
                    return Ok(Report {
                        evidence: Evidence::Unconfirmed,
                        reason: "conflicting_result",
                        event_number: Some(raw_events.len()),
                    });
                }
            }
            &raw_events[..raw_events.len() - 1]
        }
        _ => raw_events,
    };

    let mut events = Vec::with_capacity(slice.len());
    for raw in slice {
        let kind = raw
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .ok_or("回调缺少有效的事件类型")?
            .to_owned();
        if kind.trim().is_empty() {
            return Err("回调缺少有效的事件类型".into());
        }
        let payload_value = raw
            .get("payload")
            .cloned()
            .ok_or("回调缺少有效的 payload")?;
        if is_ignorable_noise(&kind, &payload_value) {
            continue;
        }
        let payload: Payload = serde_json::from_value(payload_value)?;
        if payload.taskid == 0 || payload.taskchain.trim().is_empty() {
            return Err("回调缺少有效的身份信息".into());
        }
        events.push(Event {
            instance_id: device_id.to_owned(),
            kind,
            payload,
        });
    }

    Ok(inspect(Recording {
        expected: Expected {
            instance_id: device_id.to_owned(),
            task_id: expected_task_id,
            stage_name: stage_name.to_owned(),
            file_name: file_name.to_owned(),
        },
        events,
    }))
}

/// Drop the benign noise MaaCore emits during a successful `copilot_list` run.
///
/// - `MultiCopilotTaskPlugin` runs a `NotUsePrts` ProcessTask probe with
///   `set_ignore_error(true)`; it reports `SubTaskError` in every normal run.
/// - Helper subtasks can report `taskid: 0` (observed for
///   `BattleQuickFormationSkill-SwipeToTheDown`).
///
/// Neither carries evidence for the three-star sequence, so skip them instead
/// of treating the whole record as invalid.
fn is_ignorable_noise(kind: &str, payload: &serde_json::Value) -> bool {
    if kind == "SubTaskError"
        && payload
            .get("first")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|first| first.iter().any(|v| v.as_str() == Some("NotUsePrts")))
    {
        return true;
    }
    payload.get("taskid").and_then(serde_json::Value::as_u64) == Some(0)
}

fn inspect(record: Recording) -> Report {
    let expected = record.expected;
    let mut phase = Phase::Waiting;
    for (index, event) in record.events.iter().enumerate() {
        let reject = |reason| Report {
            evidence: Evidence::Unconfirmed,
            reason,
            event_number: Some(index + 1),
        };
        let p = &event.payload;
        if phase == Phase::Ended {
            return reject("trailing_event");
        }
        if event.instance_id != expected.instance_id
            || p.taskid != expected.task_id
            || p.taskchain != "Copilot"
        {
            return reject("identity_mismatch");
        }
        let task = p.details.task.as_deref().unwrap_or_default();
        if (task.starts_with("StageDrops-Stars-") && task != STARS)
            || task == "FightMissionFailed"
            || p.details.stars.is_some_and(|n| n != 3)
        {
            return reject("conflicting_result");
        }

        match event.kind.as_str() {
            "TaskChainStart" if phase == Phase::Waiting => phase = Phase::Started,
            "TaskChainError" | "TaskChainStopped" | "SubTaskError" | "SubTaskStopped" => {
                return reject("interrupted");
            }
            _ if phase == Phase::Waiting => return reject("missing_start"),
            "SubTaskExtraInfo" if p.what.as_deref() == Some(LOAD) => {
                if phase != Phase::Started {
                    return reject("unexpected_load");
                }
                if p.details.stage_name.as_ref() != Some(&expected.stage_name)
                    || p.details.file_name.as_ref() != Some(&expected.file_name)
                {
                    return reject("copilot_mismatch");
                }
                phase = Phase::Loaded;
            }
            "SubTaskCompleted" if task == STARS => {
                if phase != Phase::Loaded || p.subtask.as_deref() != Some("ProcessTask") {
                    return reject("unexpected_stars");
                }
                phase = Phase::Stars;
            }
            "TaskChainCompleted" => {
                if phase != Phase::Stars {
                    return reject("missing_stars");
                }
                // Inspect the rest of the file before reporting a candidate.
                phase = Phase::Ended;
            }
            "TaskChainExtraInfo" | "SubTaskStart" | "SubTaskCompleted" | "SubTaskExtraInfo" => {}
            _ => return reject("unexpected_event"),
        }
    }
    if phase == Phase::Ended {
        Report {
            evidence: Evidence::Candidate,
            reason: "matched_sequence",
            event_number: None,
        }
    } else {
        Report::unconfirmed("incomplete_sequence")
    }
}
