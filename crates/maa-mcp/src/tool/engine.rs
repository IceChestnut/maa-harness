//! Stateful job/device engine shared by the future MCP daemon and other clients.

use crate::tool::backend::{Backend, BackendEvent, Capabilities, JobSink, RunOutcome, RunRequest};
use crate::tool::model::{
    DeviceId, DeviceState, DeviceStatus, ErrorInfo, Event, EventPage, JobId, JobState, JobStatus,
    TaskProgress, TaskSpec, TaskState, ToolError,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Maximum number of events returned by one [`Engine::events`] call.
pub const MAX_EVENTS_PER_PAGE: usize = 1000;

/// Tunables for retention, capacity and validation limits of an [`Engine`].
#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// How long a finished job record (and its idempotency record) is kept.
    /// `Duration::ZERO` keeps records forever.
    pub job_retention: Duration,
    /// Soft cap on retained job records; the oldest finished job is evicted first.
    pub max_jobs: usize,
    /// Maximum number of events stored for one job; further events are dropped.
    pub max_events_per_job: usize,
    /// Maximum number of tasks accepted in one job.
    pub max_tasks_per_job: usize,
    /// Maximum serialized JSON size of one task's params, in bytes.
    pub max_params_bytes: usize,
    /// Wall-clock limit for one job; a job that exceeds it ends as `unknown`.
    pub job_timeout: Option<Duration>,
    /// Optional heartbeat interval. `None` disables the connection monitor.
    pub heartbeat_interval: Option<Duration>,
    /// Consecutive failed health probes before a device is marked Reconnecting.
    pub heartbeat_failure_threshold: usize,
    /// Optional delay before automatically reconnecting a device stuck in
    /// `Restarting` after a worker panic. `None` keeps manual recovery.
    pub auto_restart_delay: Option<Duration>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            job_retention: Duration::from_secs(30 * 60),
            max_jobs: 1024,
            max_events_per_job: 10_000,
            max_tasks_per_job: 16,
            max_params_bytes: 64 * 1024,
            job_timeout: None,
            heartbeat_interval: None,
            heartbeat_failure_threshold: 3,
            auto_restart_delay: None,
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Result of [`Engine::submit`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SubmitResult {
    pub job_id: JobId,
    pub device_id: DeviceId,
    pub state: JobState,
    pub created: bool,
    pub created_at_ms: u64,
}

/// Result of [`Engine::wait_job`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WaitResult {
    pub status: JobStatus,
    pub timed_out: bool,
}

/// Cloneable handle to a shared stateful engine.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<EngineInner>,
}

struct EngineInner {
    backend: Arc<dyn Backend>,
    config: EngineConfig,
    next_job: AtomicU64,
    state: Mutex<EngineState>,
}

struct EngineState {
    devices: BTreeMap<DeviceId, DeviceSlot>,
    jobs: BTreeMap<JobId, Arc<JobSlot>>,
    idempotency: BTreeMap<String, IdempotencyRecord>,
    heartbeat_failures: BTreeMap<DeviceId, usize>,
}

struct DeviceSlot {
    state: DeviceState,
    active_job: Option<JobId>,
    last_heartbeat_ms: Option<u64>,
    /// Serialises device-level operations (connect/disconnect/submit/screenshot).
    op: Arc<Mutex<()>>,
}

impl DeviceSlot {
    fn status(&self, device_id: &DeviceId) -> DeviceStatus {
        DeviceStatus {
            device_id: device_id.clone(),
            state: self.state,
            active_job: self.active_job.clone(),
            last_heartbeat_ms: self.last_heartbeat_ms,
        }
    }
}

struct IdempotencyRecord {
    device_id: DeviceId,
    tasks: Vec<TaskSpec>,
    job_id: JobId,
}

struct JobSlot {
    id: JobId,
    device_id: DeviceId,
    tasks: Vec<TaskSpec>,
    cancel: Arc<AtomicBool>,
    timed_out: AtomicBool,
    data: Mutex<JobData>,
    done: Condvar,
}

struct JobData {
    state: JobState,
    task_states: Vec<TaskState>,
    created_at_ms: u64,
    started_at_ms: Option<u64>,
    ended_at_ms: Option<u64>,
    updated_at_ms: u64,
    last_event_at_ms: Option<u64>,
    events: Vec<Event>,
    result_summary: Option<Value>,
    error: Option<ErrorInfo>,
}

impl JobSlot {
    fn snapshot_locked(&self, data: &JobData) -> JobStatus {
        JobStatus {
            job_id: self.id.clone(),
            device_id: self.device_id.clone(),
            state: data.state,
            tasks: self
                .tasks
                .iter()
                .zip(&data.task_states)
                .map(|(task, state)| TaskProgress {
                    task_type: task.task_type.clone(),
                    state: *state,
                })
                .collect(),
            created_at_ms: data.created_at_ms,
            started_at_ms: data.started_at_ms,
            ended_at_ms: data.ended_at_ms,
            updated_at_ms: data.updated_at_ms,
            last_event_at_ms: data.last_event_at_ms,
            elapsed_ms: data.started_at_ms.map(|started| {
                data.ended_at_ms
                    .unwrap_or_else(now_ms)
                    .saturating_sub(started)
            }),
            events_cursor: data.events.len() as u64,
            result_summary: data.result_summary.clone(),
            error: data.error.clone(),
        }
    }

    fn snapshot(&self) -> JobStatus {
        let data = self.data.lock().unwrap();
        self.snapshot_locked(&data)
    }
}

impl Engine {
    pub fn new(backend: Arc<dyn Backend>) -> Result<Self, ToolError> {
        Self::with_config(backend, EngineConfig::default())
    }

    /// Build an engine with explicit [`EngineConfig`] limits.
    pub fn with_config(backend: Arc<dyn Backend>, config: EngineConfig) -> Result<Self, ToolError> {
        let heartbeat_interval = config.heartbeat_interval;
        let mut devices = BTreeMap::new();
        for id in backend.devices() {
            if devices
                .insert(
                    id.clone(),
                    DeviceSlot {
                        state: DeviceState::Idle,
                        active_job: None,
                        last_heartbeat_ms: None,
                        op: Arc::new(Mutex::new(())),
                    },
                )
                .is_some()
            {
                return Err(ToolError::InvalidParams(format!(
                    "duplicate device id: {id}"
                )));
            }
        }
        let inner = Arc::new(EngineInner {
            backend,
            config,
            next_job: AtomicU64::new(0),
            state: Mutex::new(EngineState {
                devices,
                jobs: BTreeMap::new(),
                idempotency: BTreeMap::new(),
                heartbeat_failures: BTreeMap::new(),
            }),
        });
        if let Some(interval) = heartbeat_interval {
            let weak = Arc::downgrade(&inner);
            thread::spawn(move || {
                loop {
                    thread::sleep(interval);
                    let Some(inner) = weak.upgrade() else {
                        break;
                    };
                    heartbeat_tick(&inner);
                }
            });
        }
        Ok(Self { inner })
    }

    pub fn capabilities(&self) -> Capabilities {
        self.inner.backend.capabilities()
    }

    pub fn devices(&self) -> Vec<DeviceStatus> {
        let mut state = self.inner.state.lock().unwrap();
        prune_expired(&mut state, &self.inner.config);
        state
            .devices
            .iter()
            .map(|(id, slot)| slot.status(id))
            .collect()
    }

    pub fn device_status(&self, device_id: &DeviceId) -> Result<DeviceStatus, ToolError> {
        let mut state = self.inner.state.lock().unwrap();
        prune_expired(&mut state, &self.inner.config);
        state
            .devices
            .get(device_id)
            .map(|slot| slot.status(device_id))
            .ok_or_else(|| ToolError::DeviceNotFound(device_id.clone()))
    }

    pub fn connect(&self, device_id: &DeviceId) -> Result<DeviceStatus, ToolError> {
        let op = self.device_op(device_id)?;
        let _guard = op.lock().unwrap();
        {
            let mut state = self.inner.state.lock().unwrap();
            prune_expired(&mut state, &self.inner.config);
            let slot = state
                .devices
                .get_mut(device_id)
                .ok_or_else(|| ToolError::DeviceNotFound(device_id.clone()))?;
            if let Some(job_id) = &slot.active_job {
                return Err(ToolError::DeviceBusy {
                    device_id: device_id.clone(),
                    job_id: job_id.clone(),
                });
            }
            if slot.state == DeviceState::Ready {
                return Ok(slot.status(device_id));
            }
            slot.state = DeviceState::Connecting;
        }
        match self.inner.backend.connect(device_id) {
            Ok(()) => {
                let mut state = self.inner.state.lock().unwrap();
                let slot = state
                    .devices
                    .get_mut(device_id)
                    .expect("device disappeared");
                slot.state = DeviceState::Ready;
                slot.last_heartbeat_ms = Some(now_ms());
                let status = slot.status(device_id);
                state.heartbeat_failures.remove(device_id);
                Ok(status)
            }
            Err(error) => {
                let mut state = self.inner.state.lock().unwrap();
                if let Some(slot) = state.devices.get_mut(device_id) {
                    slot.state = DeviceState::Disconnected;
                }
                Err(error)
            }
        }
    }

    pub fn disconnect(&self, device_id: &DeviceId) -> Result<DeviceStatus, ToolError> {
        let op = self.device_op(device_id)?;
        let _guard = op.lock().unwrap();
        {
            let mut state = self.inner.state.lock().unwrap();
            prune_expired(&mut state, &self.inner.config);
            let slot = state
                .devices
                .get(device_id)
                .ok_or_else(|| ToolError::DeviceNotFound(device_id.clone()))?;
            if let Some(job_id) = &slot.active_job {
                return Err(ToolError::DeviceBusy {
                    device_id: device_id.clone(),
                    job_id: job_id.clone(),
                });
            }
            if matches!(slot.state, DeviceState::Disconnected | DeviceState::Idle) {
                return Ok(slot.status(device_id));
            }
        }
        self.inner.backend.disconnect(device_id)?;
        let mut state = self.inner.state.lock().unwrap();
        let slot = state
            .devices
            .get_mut(device_id)
            .expect("device disappeared");
        slot.state = DeviceState::Disconnected;
        slot.last_heartbeat_ms = None;
        Ok(slot.status(device_id))
    }

    pub fn add_device(
        &self,
        device_id: &DeviceId,
        address: Option<&str>,
    ) -> Result<DeviceStatus, ToolError> {
        if device_id.as_str().trim().is_empty() || device_id.as_str().contains('/') {
            return Err(ToolError::InvalidParams("invalid device_id".into()));
        }
        {
            let state = self.inner.state.lock().unwrap();
            if state.devices.contains_key(device_id) {
                return Err(ToolError::InvalidParams(format!(
                    "device {device_id} already exists"
                )));
            }
        }
        self.inner.backend.add_device(device_id, address)?;
        let mut state = self.inner.state.lock().unwrap();
        let slot = DeviceSlot {
            state: DeviceState::Idle,
            active_job: None,
            last_heartbeat_ms: None,
            op: Arc::new(Mutex::new(())),
        };
        let status = slot.status(device_id);
        state.devices.insert(device_id.clone(), slot);
        Ok(status)
    }

    pub fn remove_device(&self, device_id: &DeviceId) -> Result<(), ToolError> {
        let op = self.device_op(device_id)?;
        let _guard = op.lock().unwrap();
        {
            let state = self.inner.state.lock().unwrap();
            let slot = state
                .devices
                .get(device_id)
                .ok_or_else(|| ToolError::DeviceNotFound(device_id.clone()))?;
            if let Some(job_id) = &slot.active_job {
                return Err(ToolError::DeviceBusy {
                    device_id: device_id.clone(),
                    job_id: job_id.clone(),
                });
            }
        }
        self.inner.backend.remove_device(device_id)?;
        let mut state = self.inner.state.lock().unwrap();
        state.devices.remove(device_id);
        Ok(())
    }

    pub fn submit(
        &self,
        device_id: &DeviceId,
        tasks: Vec<TaskSpec>,
        idempotency_key: &str,
    ) -> Result<SubmitResult, ToolError> {
        if tasks.is_empty() {
            return Err(ToolError::InvalidParams(
                "a job needs at least one task".into(),
            ));
        }
        if tasks.len() > self.inner.config.max_tasks_per_job {
            return Err(ToolError::InvalidParams(format!(
                "a job accepts at most {} tasks",
                self.inner.config.max_tasks_per_job
            )));
        }
        let capabilities = self.inner.backend.capabilities();
        for task in &tasks {
            if task.task_type.trim().is_empty() {
                return Err(ToolError::InvalidParams(
                    "task type must not be empty".into(),
                ));
            }
            if !capabilities
                .task_types
                .iter()
                .any(|kind| kind == &task.task_type)
            {
                return Err(ToolError::InvalidParams(format!(
                    "unknown task type: {}",
                    task.task_type
                )));
            }
            if !(task.params.is_null() || task.params.is_object()) {
                return Err(ToolError::InvalidParams(format!(
                    "params for task {} must be an object",
                    task.task_type
                )));
            }
            let size = serde_json::to_vec(&task.params)
                .map(|bytes| bytes.len())
                .unwrap_or(usize::MAX);
            if size > self.inner.config.max_params_bytes {
                return Err(ToolError::InvalidParams(format!(
                    "params for task {} exceed {} bytes",
                    task.task_type, self.inner.config.max_params_bytes
                )));
            }
        }
        if idempotency_key.trim().is_empty() {
            return Err(ToolError::InvalidParams(
                "idempotency_key must not be empty".into(),
            ));
        }

        let op = self.device_op(device_id)?;
        let _guard = op.lock().unwrap();
        let mut state = self.inner.state.lock().unwrap();
        prune_expired(&mut state, &self.inner.config);
        if let Some(record) = state.idempotency.get(idempotency_key) {
            if record.device_id != *device_id || record.tasks != tasks {
                return Err(ToolError::IdempotencyConflict);
            }
            let job = state
                .jobs
                .get(&record.job_id)
                .expect("idempotency record points to a missing job")
                .clone();
            let data = job.data.lock().unwrap();
            return Ok(SubmitResult {
                job_id: job.id.clone(),
                device_id: job.device_id.clone(),
                state: data.state,
                created: false,
                created_at_ms: data.created_at_ms,
            });
        }

        {
            let device = state
                .devices
                .get_mut(device_id)
                .ok_or_else(|| ToolError::DeviceNotFound(device_id.clone()))?;
            if let Some(job_id) = &device.active_job {
                return Err(ToolError::DeviceBusy {
                    device_id: device_id.clone(),
                    job_id: job_id.clone(),
                });
            }
            if device.state != DeviceState::Ready {
                return Err(ToolError::NotConnected(device_id.clone()));
            }
            device.state = DeviceState::Running;
            device.active_job = Some(JobId::new(format!(
                "job-{}",
                self.inner.next_job.fetch_add(1, Ordering::SeqCst) + 1
            )));
        }
        let job_id = state
            .devices
            .get(device_id)
            .and_then(|device| device.active_job.clone())
            .expect("active job was just assigned");
        let now = now_ms();
        let task_count = tasks.len();
        let slot = Arc::new(JobSlot {
            id: job_id.clone(),
            device_id: device_id.clone(),
            tasks,
            cancel: Arc::new(AtomicBool::new(false)),
            timed_out: AtomicBool::new(false),
            data: Mutex::new(JobData {
                state: JobState::Queued,
                task_states: vec![TaskState::Pending; task_count],
                created_at_ms: now,
                started_at_ms: None,
                ended_at_ms: None,
                updated_at_ms: now,
                last_event_at_ms: None,
                events: Vec::new(),
                result_summary: None,
                error: None,
            }),
            done: Condvar::new(),
        });
        state.jobs.insert(job_id.clone(), slot.clone());
        state.idempotency.insert(
            idempotency_key.to_owned(),
            IdempotencyRecord {
                device_id: device_id.clone(),
                tasks: slot.tasks.clone(),
                job_id: job_id.clone(),
            },
        );
        enforce_job_cap(&mut state, &self.inner.config);
        drop(state);

        if let Err(error) = self.spawn_worker(&slot) {
            let info = ErrorInfo::new("worker_spawn_failed", error.to_string());
            finish_job(&self.inner, &slot, RunOutcome::Unknown(info));
            return Err(ToolError::Backend(format!(
                "failed to spawn worker: {error}"
            )));
        }
        Ok(SubmitResult {
            job_id,
            device_id: device_id.clone(),
            state: JobState::Queued,
            created: true,
            created_at_ms: now,
        })
    }

    fn spawn_worker(&self, slot: &Arc<JobSlot>) -> std::io::Result<()> {
        let backend = self.inner.backend.clone();
        let inner = self.inner.clone();
        let thread_slot = slot.clone();
        thread::Builder::new()
            .name(format!("maa-tool-{}", slot.id))
            .spawn(move || {
                {
                    let mut data = thread_slot.data.lock().unwrap();
                    if data.state == JobState::Queued {
                        let now = now_ms();
                        data.state = JobState::Running;
                        data.started_at_ms = Some(now);
                        data.updated_at_ms = now;
                    }
                }
                let sink: Arc<dyn JobSink> = Arc::new(EngineSink {
                    slot: thread_slot.clone(),
                    max_events: inner.config.max_events_per_job,
                });
                if let Some(timeout) = inner.config.job_timeout {
                    spawn_timeout_watchdog(&inner, &thread_slot, timeout);
                }
                let request = RunRequest {
                    job_id: thread_slot.id.clone(),
                    device_id: thread_slot.device_id.clone(),
                    tasks: thread_slot.tasks.clone(),
                    cancel: thread_slot.cancel.clone(),
                    sink,
                };
                let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| backend.run(request)))
                    .unwrap_or_else(|_| {
                        RunOutcome::Unknown(ErrorInfo::new(
                            "backend_panic",
                            "backend panicked while running the job",
                        ))
                    });
                finish_job(&inner, &thread_slot, outcome);
            })
            .map(|_handle| ())
    }

    pub fn get_job(&self, job_id: &JobId) -> Result<JobStatus, ToolError> {
        Ok(self.slot(job_id)?.snapshot())
    }

    /// Snapshot all retained jobs, newest first. Also prunes expired records.
    pub fn list_jobs(&self) -> Vec<JobStatus> {
        let slots: Vec<Arc<JobSlot>> = {
            let mut state = self.inner.state.lock().unwrap();
            prune_expired(&mut state, &self.inner.config);
            state.jobs.values().cloned().collect()
        };
        let mut jobs: Vec<JobStatus> = slots.into_iter().map(|slot| slot.snapshot()).collect();
        jobs.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| b.job_id.cmp(&a.job_id))
        });
        jobs
    }

    pub fn wait_job(&self, job_id: &JobId, timeout: Duration) -> Result<WaitResult, ToolError> {
        let slot = self.slot(job_id)?;
        let started = Instant::now();
        let mut data = slot.data.lock().unwrap();
        loop {
            if data.state.is_terminal() {
                return Ok(WaitResult {
                    status: slot.snapshot_locked(&data),
                    timed_out: false,
                });
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                return Ok(WaitResult {
                    status: slot.snapshot_locked(&data),
                    timed_out: true,
                });
            }
            let remaining = timeout - elapsed;
            let (guard, wait) = slot.done.wait_timeout(data, remaining).unwrap();
            data = guard;
            if wait.timed_out() && !data.state.is_terminal() {
                return Ok(WaitResult {
                    status: slot.snapshot_locked(&data),
                    timed_out: true,
                });
            }
        }
    }

    pub fn events(
        &self,
        job_id: &JobId,
        cursor: u64,
        limit: usize,
    ) -> Result<EventPage, ToolError> {
        let slot = self.slot(job_id)?;
        let data = slot.data.lock().unwrap();
        let total = data.events.len() as u64;
        if cursor > total {
            return Err(ToolError::InvalidCursor { cursor, total });
        }
        let start = cursor as usize;
        let end = start
            .saturating_add(limit.min(MAX_EVENTS_PER_PAGE))
            .min(data.events.len());
        let events = data.events[start..end].to_vec();
        Ok(EventPage {
            events,
            next_cursor: end as u64,
        })
    }

    pub fn cancel_job(&self, job_id: &JobId) -> Result<JobStatus, ToolError> {
        let slot = self.slot(job_id)?;
        let op = self.device_op(&slot.device_id)?;
        let _guard = op.lock().unwrap();
        {
            let mut state = self.inner.state.lock().unwrap();
            let data = slot.data.lock().unwrap();
            if data.state.is_terminal() {
                return Ok(slot.snapshot_locked(&data));
            }
            if let Some(device) = state.devices.get_mut(&slot.device_id)
                && device.active_job.as_ref() == Some(job_id)
            {
                device.state = DeviceState::Stopping;
            }
        }
        slot.cancel.store(true, Ordering::SeqCst);
        self.inner.backend.cancel(job_id)?;
        Ok(slot.snapshot())
    }

    pub fn screenshot(&self, device_id: &DeviceId) -> Result<Vec<u8>, ToolError> {
        let op = self.device_op(device_id)?;
        let _guard = op.lock().unwrap();
        {
            let mut state = self.inner.state.lock().unwrap();
            prune_expired(&mut state, &self.inner.config);
            let device = state
                .devices
                .get(device_id)
                .ok_or_else(|| ToolError::DeviceNotFound(device_id.clone()))?;
            if let Some(job_id) = &device.active_job {
                return Err(ToolError::DeviceBusy {
                    device_id: device_id.clone(),
                    job_id: job_id.clone(),
                });
            }
            if device.state != DeviceState::Ready {
                return Err(ToolError::NotConnected(device_id.clone()));
            }
        }
        self.inner.backend.screenshot(device_id)
    }

    fn slot(&self, job_id: &JobId) -> Result<Arc<JobSlot>, ToolError> {
        let mut state = self.inner.state.lock().unwrap();
        prune_expired(&mut state, &self.inner.config);
        state
            .jobs
            .get(job_id)
            .cloned()
            .ok_or_else(|| ToolError::JobNotFound(job_id.clone()))
    }

    fn device_op(&self, device_id: &DeviceId) -> Result<Arc<Mutex<()>>, ToolError> {
        let state = self.inner.state.lock().unwrap();
        state
            .devices
            .get(device_id)
            .map(|slot| slot.op.clone())
            .ok_or_else(|| ToolError::DeviceNotFound(device_id.clone()))
    }
}

struct EngineSink {
    slot: Arc<JobSlot>,
    max_events: usize,
}

impl JobSink for EngineSink {
    fn event(&self, event: BackendEvent) {
        let mut data = self.slot.data.lock().unwrap();
        if data.events.len() >= self.max_events {
            return;
        }
        let now = now_ms();
        let seq = data.events.len() as u64 + 1;
        data.events.push(Event {
            seq,
            at_ms: now,
            kind: event.kind,
            task_id: event.task_id,
            payload: event.payload,
        });
        data.last_event_at_ms = Some(now);
        data.updated_at_ms = now;
    }

    fn task_state(&self, index: usize, state: TaskState) {
        let mut data = self.slot.data.lock().unwrap();
        if let Some(current) = data.task_states.get_mut(index) {
            *current = state;
            data.updated_at_ms = now_ms();
        }
    }
}

fn finish_job(inner: &Arc<EngineInner>, slot: &Arc<JobSlot>, outcome: RunOutcome) {
    let outcome =
        if slot.timed_out.load(Ordering::SeqCst) && matches!(outcome, RunOutcome::Cancelled) {
            RunOutcome::Unknown(ErrorInfo::new("job_timeout", "job exceeded its time limit"))
        } else {
            outcome
        };
    let worker_crashed =
        matches!(&outcome, RunOutcome::Unknown(error) if error.code == "backend_panic");
    let now = now_ms();
    let mut state = inner.state.lock().unwrap();
    let mut data = slot.data.lock().unwrap();
    data.ended_at_ms = Some(now);
    data.updated_at_ms = now;
    let (job_state, task_state) = match outcome {
        RunOutcome::Succeeded { summary } => {
            data.result_summary = summary;
            (JobState::Succeeded, TaskState::Succeeded)
        }
        RunOutcome::Failed(error) => {
            data.error = Some(error);
            (JobState::Failed, TaskState::Failed)
        }
        RunOutcome::Cancelled => (JobState::Cancelled, TaskState::Cancelled),
        RunOutcome::Unknown(error) => {
            data.error = Some(error);
            (JobState::Unknown, TaskState::Unknown)
        }
    };
    data.state = job_state;
    for current in &mut data.task_states {
        if !current.is_terminal() {
            *current = task_state;
        }
    }
    if let Some(device) = state.devices.get_mut(&slot.device_id)
        && device.active_job.as_ref() == Some(&slot.id)
    {
        device.active_job = None;
        if matches!(device.state, DeviceState::Running | DeviceState::Stopping) {
            device.state = if worker_crashed {
                DeviceState::Restarting
            } else {
                DeviceState::Ready
            };
        }
        device.last_heartbeat_ms = Some(now);
    }
    let should_restart = worker_crashed && inner.config.auto_restart_delay.is_some();
    let restart_op = if should_restart {
        state
            .devices
            .get(&slot.device_id)
            .map(|device| device.op.clone())
    } else {
        None
    };
    slot.done.notify_all();
    drop(data);
    drop(state);
    if let (Some(delay), Some(op)) = (inner.config.auto_restart_delay, restart_op)
        && worker_crashed
    {
        spawn_auto_restart(inner, slot.device_id.clone(), delay, op);
    }
}

fn spawn_auto_restart(
    inner: &Arc<EngineInner>,
    device_id: DeviceId,
    delay: Duration,
    op: Arc<Mutex<()>>,
) {
    let weak = Arc::downgrade(inner);
    thread::spawn(move || {
        thread::sleep(delay);
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let _guard = op.lock().unwrap();
        {
            let mut state = inner.state.lock().unwrap();
            let Some(slot) = state.devices.get_mut(&device_id) else {
                return;
            };
            if slot.state != DeviceState::Restarting || slot.active_job.is_some() {
                return;
            }
            slot.state = DeviceState::Connecting;
        }
        let _ = inner.backend.disconnect(&device_id);
        let result = inner.backend.connect(&device_id);
        let mut state = inner.state.lock().unwrap();
        if let Some(slot) = state.devices.get_mut(&device_id) {
            match result {
                Ok(()) => {
                    slot.state = DeviceState::Ready;
                    slot.last_heartbeat_ms = Some(now_ms());
                    state.heartbeat_failures.remove(&device_id);
                }
                Err(_) => {
                    slot.state = DeviceState::Disconnected;
                }
            }
        }
    });
}

fn heartbeat_tick(inner: &Arc<EngineInner>) {
    let ids: Vec<DeviceId> = inner
        .state
        .lock()
        .unwrap()
        .devices
        .keys()
        .cloned()
        .collect();
    for id in ids {
        let state = match inner.state.lock().unwrap().devices.get(&id) {
            Some(slot) => slot.state,
            None => continue,
        };
        if !matches!(state, DeviceState::Ready | DeviceState::Running) {
            continue;
        }
        let healthy = inner.backend.is_connected(&id);
        let now = now_ms();
        let mut state = inner.state.lock().unwrap();
        if healthy {
            state.heartbeat_failures.insert(id.clone(), 0);
            if let Some(slot) = state.devices.get_mut(&id) {
                slot.last_heartbeat_ms = Some(now);
            }
            continue;
        }
        let count = state.heartbeat_failures.entry(id.clone()).or_insert(0);
        *count += 1;
        if *count < inner.config.heartbeat_failure_threshold {
            continue;
        }
        state.heartbeat_failures.remove(&id);
        let job = match state.devices.get_mut(&id) {
            Some(slot) if slot.state == DeviceState::Running => {
                slot.state = DeviceState::Reconnecting;
                slot.active_job
                    .clone()
                    .and_then(|job_id| state.jobs.get(&job_id).cloned())
            }
            Some(slot) if slot.state == DeviceState::Ready => {
                slot.state = DeviceState::Reconnecting;
                None
            }
            _ => None,
        };
        drop(state);
        if let Some(job) = job {
            finish_job(
                inner,
                &job,
                RunOutcome::Unknown(ErrorInfo::new(
                    "connection_lost",
                    "heartbeat failed; job result is unknown",
                )),
            );
        }
    }
}

fn spawn_timeout_watchdog(inner: &Arc<EngineInner>, slot: &Arc<JobSlot>, timeout: Duration) {
    let inner = inner.clone();
    let slot = slot.clone();
    thread::spawn(move || {
        let deadline = Instant::now() + timeout;
        let mut data = slot.data.lock().unwrap();
        while !data.state.is_terminal() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, _) = slot.done.wait_timeout(data, deadline - now).unwrap();
            data = guard;
        }
        if data.state.is_terminal() {
            return;
        }
        drop(data);
        slot.timed_out.store(true, Ordering::SeqCst);
        slot.cancel.store(true, Ordering::SeqCst);
        let _ = inner.backend.cancel(&slot.id);
    });
}

fn prune_expired(state: &mut EngineState, config: &EngineConfig) {
    let ttl_ms = config.job_retention.as_millis() as u64;
    if ttl_ms == 0 {
        return;
    }
    let now = now_ms();
    let expired: Vec<JobId> = state
        .jobs
        .iter()
        .filter(|(_, job)| {
            let data = job.data.lock().unwrap();
            data.state.is_terminal()
                && data
                    .ended_at_ms
                    .unwrap_or(data.updated_at_ms)
                    .saturating_add(ttl_ms)
                    <= now
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in &expired {
        state.jobs.remove(id);
    }
    if !expired.is_empty() {
        let jobs = &state.jobs;
        state
            .idempotency
            .retain(|_, record| jobs.contains_key(&record.job_id));
    }
}

fn enforce_job_cap(state: &mut EngineState, config: &EngineConfig) {
    while state.jobs.len() > config.max_jobs {
        let mut victim: Option<(JobId, u64)> = None;
        for (id, job) in &state.jobs {
            let data = job.data.lock().unwrap();
            if !data.state.is_terminal() {
                continue;
            }
            let ended = data.ended_at_ms.unwrap_or(data.updated_at_ms);
            if victim.as_ref().is_none_or(|(_, at)| ended < *at) {
                victim = Some((id.clone(), ended));
            }
        }
        let Some((id, _)) = victim else {
            break;
        };
        state.jobs.remove(&id);
        state.idempotency.retain(|_, record| record.job_id != id);
    }
}
