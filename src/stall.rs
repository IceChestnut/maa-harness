//! Silent non-progress loop detector for MaaCore callback event streams.
//!
//! Catches degradation where a task keeps emitting repeated subtask events
//! without error and without making domain progress (for example, the real
//! PlayCover `QuickSwitch/Infrast.png` 0.69 vs 0.70 loop).

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StallVerdict {
    pub stalled: bool,
    pub repeated_task: Option<String>,
    pub repeats_without_progress: usize,
}

/// Inspect a slice of raw `{kind, payload}` events and flag a stall if the same
/// subtask (`payload.details.task`) executes `max_repeats` times in a row
/// without any event whose `details.task` is listed in `progress_tasks`.
pub fn detect_stall(events: &[Value], progress_tasks: &[&str], max_repeats: usize) -> StallVerdict {
    if max_repeats == 0 {
        return StallVerdict {
            stalled: false,
            repeated_task: None,
            repeats_without_progress: 0,
        };
    }

    let mut current_task: Option<String> = None;
    let mut repeats = 0usize;

    for event in events {
        if event.get("kind").and_then(Value::as_str) != Some("SubTaskCompleted") {
            continue;
        }
        let Some(task) = event
            .pointer("/payload/details/task")
            .and_then(Value::as_str)
        else {
            continue;
        };
        if progress_tasks.contains(&task) {
            current_task = None;
            repeats = 0;
            continue;
        }
        if current_task.as_deref() == Some(task) {
            repeats += 1;
        } else {
            current_task = Some(task.to_owned());
            repeats = 1;
        }
        if repeats >= max_repeats {
            return StallVerdict {
                stalled: true,
                repeated_task: current_task,
                repeats_without_progress: repeats,
            };
        }
    }

    StallVerdict {
        stalled: false,
        repeated_task: current_task,
        repeats_without_progress: repeats,
    }
}
