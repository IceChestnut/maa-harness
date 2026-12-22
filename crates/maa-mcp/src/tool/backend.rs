//! Backend seam: implemented by the native MaaCore adapter and by tests.

use crate::tool::model::{DeviceId, ErrorInfo, JobId, TaskSpec, TaskState, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Versions and task types advertised by the engine implementation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Capabilities {
    pub core_version: Option<String>,
    pub resource_version: Option<String>,
    pub task_types: Vec<String>,
}

/// One raw callback or synthetic event reported while a job is running.
#[derive(Clone, Debug)]
pub struct BackendEvent {
    pub kind: String,
    pub task_id: Option<i64>,
    pub payload: Value,
}

impl BackendEvent {
    pub fn new(kind: impl Into<String>, payload: Value) -> Self {
        Self {
            kind: kind.into(),
            task_id: None,
            payload,
        }
    }

    pub fn with_task_id(mut self, task_id: i64) -> Self {
        self.task_id = Some(task_id);
        self
    }
}

/// Receiver for progress reported by a [`Backend`] during [`Backend::run`].
pub trait JobSink: Send + Sync {
    fn event(&self, event: BackendEvent);
    fn task_state(&self, index: usize, state: TaskState);
}

/// Everything a backend needs to execute one job.
pub struct RunRequest {
    pub job_id: JobId,
    pub device_id: DeviceId,
    pub tasks: Vec<TaskSpec>,
    pub cancel: Arc<AtomicBool>,
    pub sink: Arc<dyn JobSink>,
}

/// How a job ended from the backend's point of view.
#[derive(Clone, Debug)]
pub enum RunOutcome {
    Succeeded { summary: Option<Value> },
    Failed(ErrorInfo),
    Cancelled,
    Unknown(ErrorInfo),
}

/// Long-lived executor behind [`crate::Engine`].
///
/// Implementations own the actual device connection. The engine guarantees
/// that at most one `run` call per device is active, so implementations do not
/// need their own device lease for engine-driven calls.
pub trait Backend: Send + Sync + 'static {
    fn capabilities(&self) -> Capabilities;
    fn devices(&self) -> Vec<DeviceId>;
    fn connect(&self, device: &DeviceId) -> Result<(), ToolError>;
    fn disconnect(&self, device: &DeviceId) -> Result<(), ToolError>;
    /// Block until all tasks finish, are cancelled, or fail. Report events
    /// through `request.sink` and honor `request.cancel` promptly.
    fn run(&self, request: RunRequest) -> RunOutcome;
    /// Ask the currently running job to stop. Must not block for long.
    fn cancel(&self, job_id: &JobId) -> Result<(), ToolError>;
    fn screenshot(&self, device: &DeviceId) -> Result<Vec<u8>, ToolError>;
    /// Optional liveness probe used by the engine heartbeat. The default
    /// (test/fake backends) is always healthy; MaaCoreBackend maps it to
    /// `AsstConnected`.
    fn is_connected(&self, _device: &DeviceId) -> bool {
        true
    }
    /// Optionally register a new device at runtime without restarting the daemon.
    fn add_device(&self, _device: &DeviceId, _address: Option<&str>) -> Result<(), ToolError> {
        Err(ToolError::InvalidParams(
            "backend does not support adding devices at runtime".into(),
        ))
    }
    /// Optionally remove an idle device at runtime and release its backend handle.
    fn remove_device(&self, _device: &DeviceId) -> Result<(), ToolError> {
        Err(ToolError::InvalidParams(
            "backend does not support removing devices at runtime".into(),
        ))
    }
}
