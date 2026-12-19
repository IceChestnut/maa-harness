//! Public data types shared by the engine, backends and future MCP adapter.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

/// Device identifier configured on the server side.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(String);

impl DeviceId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for DeviceId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for DeviceId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// Opaque job identifier.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobId(String);

impl JobId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for JobId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for JobId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// One MaaCore task submitted as part of a job.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskSpec {
    #[serde(rename = "type")]
    pub task_type: String,
    #[serde(default)]
    pub params: Value,
}

impl TaskSpec {
    pub fn new(task_type: impl Into<String>, params: Value) -> Self {
        Self {
            task_type: task_type.into(),
            params,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Unknown
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}

impl TaskState {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Unknown
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskProgress {
    #[serde(rename = "type")]
    pub task_type: String,
    pub state: TaskState,
}

/// Snapshot of a job returned to callers.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobStatus {
    pub job_id: JobId,
    pub device_id: DeviceId,
    pub state: JobState,
    pub tasks: Vec<TaskProgress>,
    pub created_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
    pub updated_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_event_at_ms: Option<u64>,
    /// Milliseconds since the job started; `None` before it starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    /// Number of events recorded so far; pass it to `events` to continue.
    pub events_cursor: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_summary: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorInfo {
    pub code: String,
    pub message: String,
}

impl ErrorInfo {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// Event produced while a job runs (raw backend callback or synthetic).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub at_ms: u64,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<i64>,
    pub payload: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventPage {
    pub events: Vec<Event>,
    pub next_cursor: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceState {
    Loading,
    Idle,
    Connecting,
    Ready,
    Running,
    Stopping,
    Reconnecting,
    Restarting,
    Disconnected,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceStatus {
    pub device_id: DeviceId,
    pub state: DeviceState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_job: Option<JobId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_heartbeat_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolError {
    DeviceNotFound(DeviceId),
    JobNotFound(JobId),
    NotConnected(DeviceId),
    DeviceBusy { device_id: DeviceId, job_id: JobId },
    InvalidParams(String),
    IdempotencyConflict,
    InvalidCursor { cursor: u64, total: u64 },
    Backend(String),
}

impl ToolError {
    /// Stable error code for MCP adapters.
    pub fn code(&self) -> &'static str {
        match self {
            Self::DeviceNotFound(_) => "DEVICE_NOT_FOUND",
            Self::JobNotFound(_) => "JOB_NOT_FOUND",
            Self::NotConnected(_) => "NOT_CONNECTED",
            Self::DeviceBusy { .. } => "DEVICE_BUSY",
            Self::InvalidParams(_) => "INVALID_PARAMS",
            Self::IdempotencyConflict => "IDEMPOTENCY_CONFLICT",
            Self::InvalidCursor { .. } => "INVALID_CURSOR",
            Self::Backend(_) => "BACKEND_ERROR",
        }
    }

    /// Structured details for MCP error payloads, when the error carries any.
    pub fn details(&self) -> Option<Value> {
        match self {
            Self::DeviceBusy { device_id, job_id } => Some(serde_json::json!({
                "device_id": device_id.as_str(),
                "job_id": job_id.as_str(),
            })),
            Self::InvalidCursor { cursor, total } => {
                Some(serde_json::json!({"cursor": cursor, "total": total}))
            }
            _ => None,
        }
    }

    /// The `{code, message, details?}` object an MCP adapter returns.
    pub fn to_json(&self) -> Value {
        let mut value = serde_json::json!({"code": self.code(), "message": self.to_string()});
        if let Some(details) = self.details() {
            value["details"] = details;
        }
        value
    }
}

impl Serialize for ToolError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.to_json().serialize(serializer)
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DeviceNotFound(id) => write!(f, "unknown device: {id}"),
            Self::JobNotFound(id) => write!(f, "unknown job: {id}"),
            Self::NotConnected(id) => write!(f, "device {id} is not connected"),
            Self::DeviceBusy { device_id, job_id } => {
                write!(f, "device {device_id} is busy with job {job_id}")
            }
            Self::InvalidParams(reason) => write!(f, "invalid params: {reason}"),
            Self::IdempotencyConflict => {
                f.write_str("idempotency key was reused with a different payload")
            }
            Self::InvalidCursor { cursor, total } => {
                write!(f, "cursor {cursor} is beyond the {total} recorded events")
            }
            Self::Backend(reason) => write!(f, "backend error: {reason}"),
        }
    }
}

impl std::error::Error for ToolError {}
