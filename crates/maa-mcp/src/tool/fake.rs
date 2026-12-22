//! Deterministic in-memory backend used by tests and early daemon prototypes.

use crate::tool::backend::{Backend, BackendEvent, Capabilities, RunOutcome, RunRequest};
use crate::tool::model::{DeviceId, ErrorInfo, JobId, TaskState, ToolError};
use serde_json::json;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FakeMode {
    Succeed,
    Fail,
    Panic,
}

/// Backend that fabricates callbacks without touching a device or native library.
pub struct FakeBackend {
    devices: Mutex<Vec<DeviceId>>,
    task_types: Vec<String>,
    step_delay: Duration,
    mode: FakeMode,
}

impl FakeBackend {
    pub fn new(devices: &[&str]) -> Self {
        Self {
            devices: Mutex::new(devices.iter().map(|id| DeviceId::new(*id)).collect()),
            task_types: vec![
                "StartUp".into(),
                "Fight".into(),
                "Recruit".into(),
                "Infrast".into(),
                "Copilot".into(),
                "Depot".into(),
                "OperBox".into(),
            ],
            step_delay: Duration::ZERO,
            mode: FakeMode::Succeed,
        }
    }

    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.step_delay = delay;
        self
    }

    pub fn with_mode(mut self, mode: FakeMode) -> Self {
        self.mode = mode;
        self
    }
}

impl Backend for FakeBackend {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            core_version: Some("fake-core-1".into()),
            resource_version: Some("fake-assets-1".into()),
            task_types: self.task_types.clone(),
        }
    }

    fn devices(&self) -> Vec<DeviceId> {
        self.devices.lock().unwrap().clone()
    }

    fn connect(&self, device: &DeviceId) -> Result<(), ToolError> {
        if self.devices.lock().unwrap().contains(device) {
            Ok(())
        } else {
            Err(ToolError::DeviceNotFound(device.clone()))
        }
    }

    fn disconnect(&self, device: &DeviceId) -> Result<(), ToolError> {
        if self.devices.lock().unwrap().contains(device) {
            Ok(())
        } else {
            Err(ToolError::DeviceNotFound(device.clone()))
        }
    }

    fn add_device(&self, device: &DeviceId, _address: Option<&str>) -> Result<(), ToolError> {
        let mut devices = self.devices.lock().unwrap();
        if devices.contains(device) {
            return Err(ToolError::InvalidParams(format!(
                "device {device} already exists"
            )));
        }
        devices.push(device.clone());
        Ok(())
    }

    fn remove_device(&self, device: &DeviceId) -> Result<(), ToolError> {
        let mut devices = self.devices.lock().unwrap();
        let Some(pos) = devices.iter().position(|d| d == device) else {
            return Err(ToolError::DeviceNotFound(device.clone()));
        };
        devices.remove(pos);
        Ok(())
    }

    fn run(&self, request: RunRequest) -> RunOutcome {
        for (index, task) in request.tasks.iter().enumerate() {
            let task_id = index as i64 + 1;
            if request.cancel.load(Ordering::SeqCst) {
                request.sink.task_state(index, TaskState::Cancelled);
                request.sink.event(
                    BackendEvent::new("TaskChainStopped", json!({"reason": "cancelled"}))
                        .with_task_id(task_id),
                );
                return RunOutcome::Cancelled;
            }
            request.sink.task_state(index, TaskState::Running);
            request.sink.event(
                BackendEvent::new(
                    "TaskChainStart",
                    json!({"task": &task.task_type, "params": &task.params}),
                )
                .with_task_id(task_id),
            );
            if self.mode == FakeMode::Panic {
                panic!("fake backend panic");
            }
            if wait_or_cancel(&request, self.step_delay) {
                request.sink.task_state(index, TaskState::Cancelled);
                request.sink.event(
                    BackendEvent::new("TaskChainStopped", json!({"reason": "cancelled"}))
                        .with_task_id(task_id),
                );
                return RunOutcome::Cancelled;
            }
            if self.mode == FakeMode::Fail {
                request.sink.task_state(index, TaskState::Failed);
                request.sink.event(
                    BackendEvent::new("TaskChainError", json!({"reason": "fake_failure"}))
                        .with_task_id(task_id),
                );
                return RunOutcome::Failed(ErrorInfo::new("task_failed", "fake task failure"));
            }
            request.sink.task_state(index, TaskState::Succeeded);
            request.sink.event(
                BackendEvent::new("TaskChainCompleted", json!({"task": &task.task_type}))
                    .with_task_id(task_id),
            );
        }
        RunOutcome::Succeeded {
            summary: Some(json!({"tasks": request.tasks.len()})),
        }
    }

    fn cancel(&self, _job_id: &JobId) -> Result<(), ToolError> {
        Ok(())
    }

    fn screenshot(&self, device: &DeviceId) -> Result<Vec<u8>, ToolError> {
        Ok(format!("fake-image:{device}").into_bytes())
    }
}

fn wait_or_cancel(request: &RunRequest, delay: Duration) -> bool {
    let mut remaining = delay;
    while !remaining.is_zero() {
        if request.cancel.load(Ordering::SeqCst) {
            return true;
        }
        let chunk = remaining.min(Duration::from_millis(5));
        thread::sleep(chunk);
        remaining = remaining.saturating_sub(chunk);
    }
    request.cancel.load(Ordering::SeqCst)
}
