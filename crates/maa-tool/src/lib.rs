//! Stateful, backend-agnostic MaaCore tooling: devices, exclusive jobs and events.
//!
//! `maa-tool` owns the long-lived state a shared MaaCore service needs: device
//! state, one active job per device, job lifecycle, idempotency and the event
//! stream. It deliberately contains no MCP/HTTP code and no harness policy.
//! The native MaaCore binding implements [`Backend`]; [`FakeBackend`] is used
//! by tests and early daemon prototypes.

pub mod backend;
pub mod engine;
pub mod fake;
pub mod maacore;
pub mod model;

pub use backend::{Backend, BackendEvent, Capabilities, JobSink, RunOutcome, RunRequest};
pub use engine::{Engine, EngineConfig, MAX_EVENTS_PER_PAGE, SubmitResult, WaitResult};
pub use fake::{FakeBackend, FakeMode};
pub use maacore::{MaaCoreBackend, MaaCoreConfig, MaaCoreDeviceConfig};
pub use model::{
    DeviceId, DeviceState, DeviceStatus, ErrorInfo, Event, EventPage, JobId, JobState, JobStatus,
    TaskProgress, TaskSpec, TaskState, ToolError,
};
