use maa_mcp::tool::{
    Backend, Capabilities, DeviceId, DeviceState, Engine, EngineConfig, FakeBackend, FakeMode,
    JobId, JobState, RunOutcome, RunRequest, TaskSpec, TaskState, ToolError,
};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

fn task(kind: &str) -> TaskSpec {
    TaskSpec::new(kind, json!({}))
}

fn connected(backend: FakeBackend) -> (Engine, DeviceId) {
    let engine = Engine::new(Arc::new(backend)).unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();
    (engine, device)
}

#[test]
fn submit_runs_tasks_and_emits_events() {
    let (engine, device) = connected(FakeBackend::new(&["emu-1"]));
    let capabilities = engine.capabilities();
    assert_eq!(capabilities.core_version.as_deref(), Some("fake-core-1"));
    assert!(capabilities.task_types.contains(&"Fight".to_owned()));

    let submitted = engine
        .submit(&device, vec![task("Fight"), task("Infrast")], "k1")
        .unwrap();
    assert!(submitted.created);
    assert_eq!(submitted.state, JobState::Queued);

    let waited = engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();
    assert!(!waited.timed_out);
    assert_eq!(waited.status.state, JobState::Succeeded);
    assert_eq!(waited.status.tasks.len(), 2);
    assert!(
        waited
            .status
            .tasks
            .iter()
            .all(|task| task.state == TaskState::Succeeded)
    );
    assert_eq!(waited.status.result_summary, Some(json!({"tasks": 2})));
    assert!(waited.status.started_at_ms.is_some());
    assert!(waited.status.ended_at_ms.is_some());
    assert!(waited.status.elapsed_ms.is_some());

    let events = engine.events(&submitted.job_id, 0, 100).unwrap();
    let kinds: Vec<_> = events.events.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(
        kinds,
        vec![
            "TaskChainStart",
            "TaskChainCompleted",
            "TaskChainStart",
            "TaskChainCompleted"
        ]
    );
    assert_eq!(events.next_cursor, 4);
    assert_eq!(events.events[0].seq, 1);
    assert_eq!(events.events[1].seq, 2);
    assert_eq!(events.events[0].task_id, Some(1));

    let status = engine.device_status(&device).unwrap();
    assert_eq!(status.state, DeviceState::Ready);
    assert!(status.active_job.is_none());
}

#[test]
fn only_one_active_job_per_device() {
    let (engine, device) =
        connected(FakeBackend::new(&["emu-1"]).with_delay(Duration::from_millis(300)));
    let first = engine
        .submit(&device, vec![task("Fight")], "only-one-first")
        .unwrap();
    match engine.submit(&device, vec![task("Infrast")], "only-one-busy") {
        Err(ToolError::DeviceBusy { device_id, job_id }) => {
            assert_eq!(device_id, device);
            assert_eq!(job_id, first.job_id);
        }
        other => panic!("expected DeviceBusy, got {other:?}"),
    }
    let waited = engine
        .wait_job(&first.job_id, Duration::from_secs(5))
        .unwrap();
    assert_eq!(waited.status.state, JobState::Succeeded);

    let second = engine
        .submit(&device, vec![task("Infrast")], "only-one-second")
        .unwrap();
    assert!(second.created);
    let waited = engine
        .wait_job(&second.job_id, Duration::from_secs(5))
        .unwrap();
    assert_eq!(waited.status.state, JobState::Succeeded);
}

#[test]
fn idempotency_key_deduplicates_and_rejects_changed_payload() {
    let (engine, device) = connected(FakeBackend::new(&["emu-1"]));
    let first = engine.submit(&device, vec![task("Fight")], "same").unwrap();
    let again = engine.submit(&device, vec![task("Fight")], "same").unwrap();
    assert_eq!(first.job_id, again.job_id);
    assert!(first.created);
    assert!(!again.created);

    let conflict = engine
        .submit(&device, vec![task("Infrast")], "same")
        .unwrap_err();
    assert_eq!(conflict, ToolError::IdempotencyConflict);

    engine
        .wait_job(&first.job_id, Duration::from_secs(5))
        .unwrap();
    let later = engine.submit(&device, vec![task("Fight")], "same").unwrap();
    assert_eq!(later.job_id, first.job_id);
    assert_eq!(later.state, JobState::Succeeded);
}

#[test]
fn wait_times_out_while_job_is_still_running() {
    let (engine, device) =
        connected(FakeBackend::new(&["emu-1"]).with_delay(Duration::from_millis(400)));
    let submitted = engine
        .submit(&device, vec![task("Fight")], "wait-timeout")
        .unwrap();
    let short = engine
        .wait_job(&submitted.job_id, Duration::from_millis(10))
        .unwrap();
    assert!(short.timed_out);
    assert!(!short.status.state.is_terminal());

    let done = engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();
    assert!(!done.timed_out);
    assert_eq!(done.status.state, JobState::Succeeded);
}

#[test]
fn cancel_job_stops_running_work() {
    let (engine, device) =
        connected(FakeBackend::new(&["emu-1"]).with_delay(Duration::from_millis(500)));
    let submitted = engine
        .submit(&device, vec![task("Fight")], "cancel")
        .unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let cancelled = engine.cancel_job(&submitted.job_id).unwrap();
    assert!(matches!(
        cancelled.state,
        JobState::Running | JobState::Cancelled
    ));

    let done = engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();
    assert_eq!(done.status.state, JobState::Cancelled);
    assert!(
        done.status
            .tasks
            .iter()
            .all(|task| task.state == TaskState::Cancelled)
    );
    let events = engine.events(&submitted.job_id, 0, 100).unwrap();
    assert!(events.events.iter().any(|e| e.kind == "TaskChainStopped"));
    assert_eq!(
        engine.device_status(&device).unwrap().state,
        DeviceState::Ready
    );
}

#[test]
fn backend_panic_marks_job_unknown_and_sets_restarting() {
    let (engine, device) = connected(FakeBackend::new(&["emu-1"]).with_mode(FakeMode::Panic));
    let submitted = engine
        .submit(&device, vec![task("Fight")], "panic")
        .unwrap();
    let done = engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();
    assert_eq!(done.status.state, JobState::Unknown);
    assert_eq!(done.status.error.as_ref().unwrap().code, "backend_panic");
    assert_eq!(
        engine.device_status(&device).unwrap().state,
        DeviceState::Restarting
    );
}

#[test]
fn backend_failure_marks_job_failed() {
    let (engine, device) = connected(FakeBackend::new(&["emu-1"]).with_mode(FakeMode::Fail));
    let submitted = engine.submit(&device, vec![task("Fight")], "fail").unwrap();
    let done = engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();
    assert_eq!(done.status.state, JobState::Failed);
    assert_eq!(done.status.error.as_ref().unwrap().code, "task_failed");
    assert_eq!(done.status.tasks[0].state, TaskState::Failed);
}

#[test]
fn events_are_paginated_by_cursor() {
    let (engine, device) = connected(FakeBackend::new(&["emu-1"]));
    let submitted = engine
        .submit(&device, vec![task("Fight")], "events")
        .unwrap();
    engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();

    let first = engine.events(&submitted.job_id, 0, 1).unwrap();
    assert_eq!(first.events.len(), 1);
    assert_eq!(first.events[0].seq, 1);
    assert_eq!(first.next_cursor, 1);

    let rest = engine
        .events(&submitted.job_id, first.next_cursor, 100)
        .unwrap();
    assert_eq!(rest.events.len(), 1);
    assert_eq!(rest.events[0].seq, 2);
    assert_eq!(rest.next_cursor, 2);

    let end = engine.events(&submitted.job_id, 2, 100).unwrap();
    assert!(end.events.is_empty());
    assert_eq!(end.next_cursor, 2);

    let error = engine.events(&submitted.job_id, 3, 100).unwrap_err();
    assert_eq!(
        error,
        ToolError::InvalidCursor {
            cursor: 3,
            total: 2
        }
    );
}

#[test]
fn rejects_unknown_devices_invalid_tasks_and_disconnected_devices() {
    let engine = Engine::new(Arc::new(FakeBackend::new(&["emu-1"]))).unwrap();
    let unknown = DeviceId::new("nope");
    assert_eq!(
        engine.device_status(&unknown).unwrap_err(),
        ToolError::DeviceNotFound(unknown.clone())
    );
    assert_eq!(
        engine
            .submit(&unknown, vec![task("Fight")], "unknown")
            .unwrap_err(),
        ToolError::DeviceNotFound(unknown.clone())
    );

    let device = DeviceId::new("emu-1");
    assert_eq!(
        engine
            .submit(&device, vec![task("Fight")], "not-connected")
            .unwrap_err(),
        ToolError::NotConnected(device.clone())
    );

    engine.connect(&device).unwrap();
    assert_eq!(
        engine.submit(&device, vec![], "empty").unwrap_err(),
        ToolError::InvalidParams("a job needs at least one task".into())
    );
    let bad = TaskSpec::new("Fight", json!("not-an-object"));
    assert!(matches!(
        engine.submit(&device, vec![bad], "bad").unwrap_err(),
        ToolError::InvalidParams(_)
    ));
    assert!(matches!(
        engine
            .submit(&device, vec![task("Fight")], " ")
            .unwrap_err(),
        ToolError::InvalidParams(_)
    ));

    let missing = JobId::new("missing");
    assert_eq!(
        engine.get_job(&missing).unwrap_err(),
        ToolError::JobNotFound(missing.clone())
    );
    assert_eq!(
        engine
            .wait_job(&missing, Duration::from_millis(1))
            .unwrap_err(),
        ToolError::JobNotFound(missing.clone())
    );
    assert_eq!(
        engine.events(&missing, 0, 10).unwrap_err(),
        ToolError::JobNotFound(missing.clone())
    );
    assert_eq!(
        engine.cancel_job(&missing).unwrap_err(),
        ToolError::JobNotFound(missing)
    );
}

#[test]
fn screenshot_requires_connected_idle_device() {
    let engine = Engine::new(Arc::new(
        FakeBackend::new(&["emu-1"]).with_delay(Duration::from_millis(300)),
    ))
    .unwrap();
    let device = DeviceId::new("emu-1");
    assert_eq!(
        engine.screenshot(&device).unwrap_err(),
        ToolError::NotConnected(device.clone())
    );
    engine.connect(&device).unwrap();
    assert_eq!(
        engine.screenshot(&device).unwrap(),
        b"fake-image:emu-1".to_vec()
    );

    let submitted = engine
        .submit(&device, vec![task("Fight")], "screenshot")
        .unwrap();
    assert!(matches!(
        engine.screenshot(&device).unwrap_err(),
        ToolError::DeviceBusy { .. }
    ));
    engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        engine.screenshot(&device).unwrap(),
        b"fake-image:emu-1".to_vec()
    );
}

#[test]
fn lists_devices_with_state_and_heartbeat() {
    let engine = Engine::new(Arc::new(FakeBackend::new(&["emu-1", "emu-2"]))).unwrap();
    let devices = engine.devices();
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].state, DeviceState::Idle);

    let device = DeviceId::new("emu-1");
    let status = engine.connect(&device).unwrap();
    assert_eq!(status.state, DeviceState::Ready);
    assert!(status.last_heartbeat_ms.is_some());
    let again = engine.connect(&device).unwrap();
    assert_eq!(again.state, DeviceState::Ready);
}

#[test]
fn disconnect_requires_idle_device() {
    let (engine, device) = connected(FakeBackend::new(&["emu-1"]));
    let status = engine.disconnect(&device).unwrap();
    assert_eq!(status.state, DeviceState::Disconnected);
    assert_eq!(
        engine
            .submit(&device, vec![task("Fight")], "disconnected")
            .unwrap_err(),
        ToolError::NotConnected(device.clone())
    );
    engine.connect(&device).unwrap();
}

#[test]
fn validates_task_types_and_configured_limits() {
    let config = EngineConfig {
        max_tasks_per_job: 1,
        max_params_bytes: 16,
        ..EngineConfig::default()
    };
    let engine = Engine::with_config(Arc::new(FakeBackend::new(&["emu-1"])), config).unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();

    assert!(matches!(
        engine
            .submit(&device, vec![task("Unknown")], "unknown-type")
            .unwrap_err(),
        ToolError::InvalidParams(_)
    ));
    assert!(matches!(
        engine
            .submit(&device, vec![task("Fight"), task("Fight")], "too-many")
            .unwrap_err(),
        ToolError::InvalidParams(_)
    ));
    let big = TaskSpec::new("Fight", json!({"pad": "0123456789abcdef"}));
    assert!(matches!(
        engine.submit(&device, vec![big], "too-big").unwrap_err(),
        ToolError::InvalidParams(_)
    ));
    assert!(matches!(
        engine.submit(&device, vec![task("Fight")], "").unwrap_err(),
        ToolError::InvalidParams(_)
    ));
    engine.submit(&device, vec![task("Fight")], "ok").unwrap();
}

#[test]
fn expired_jobs_are_removed_after_retention() {
    let config = EngineConfig {
        job_retention: Duration::from_millis(10),
        ..EngineConfig::default()
    };
    let engine = Engine::with_config(Arc::new(FakeBackend::new(&["emu-1"])), config).unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();

    let first = engine
        .submit(&device, vec![task("Fight")], "retention")
        .unwrap();
    engine
        .wait_job(&first.job_id, Duration::from_secs(5))
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));

    assert_eq!(
        engine.get_job(&first.job_id).unwrap_err(),
        ToolError::JobNotFound(first.job_id.clone())
    );
    let again = engine
        .submit(&device, vec![task("Fight")], "retention")
        .unwrap();
    assert!(again.created);
    assert_ne!(again.job_id, first.job_id);
}

#[test]
fn event_buffer_is_capped() {
    let config = EngineConfig {
        max_events_per_job: 2,
        ..EngineConfig::default()
    };
    let engine = Engine::with_config(Arc::new(FakeBackend::new(&["emu-1"])), config).unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();

    let submitted = engine
        .submit(&device, vec![task("Fight"), task("Infrast")], "cap")
        .unwrap();
    engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();

    let page = engine.events(&submitted.job_id, 0, 100).unwrap();
    assert_eq!(page.events.len(), 2);
    assert_eq!(page.events[0].seq, 1);
    assert_eq!(page.events[1].seq, 2);
    assert_eq!(page.next_cursor, 2);
    assert!(
        engine
            .events(&submitted.job_id, 2, 100)
            .unwrap()
            .events
            .is_empty()
    );
}

#[test]
fn oldest_finished_job_is_evicted_at_max_jobs() {
    let config = EngineConfig {
        max_jobs: 1,
        ..EngineConfig::default()
    };
    let engine = Engine::with_config(Arc::new(FakeBackend::new(&["emu-1"])), config).unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();

    let first = engine
        .submit(&device, vec![task("Fight")], "first")
        .unwrap();
    engine
        .wait_job(&first.job_id, Duration::from_secs(5))
        .unwrap();
    let second = engine
        .submit(&device, vec![task("Fight")], "second")
        .unwrap();

    assert_eq!(
        engine.get_job(&first.job_id).unwrap_err(),
        ToolError::JobNotFound(first.job_id.clone())
    );
    assert!(engine.get_job(&second.job_id).is_ok());
    engine
        .wait_job(&second.job_id, Duration::from_secs(5))
        .unwrap();
}

struct CountingConnectBackend {
    inner: FakeBackend,
    connect_calls: AtomicUsize,
}

impl Backend for CountingConnectBackend {
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn devices(&self) -> Vec<DeviceId> {
        self.inner.devices()
    }

    fn connect(&self, device: &DeviceId) -> Result<(), ToolError> {
        self.connect_calls.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(30));
        self.inner.connect(device)
    }

    fn disconnect(&self, device: &DeviceId) -> Result<(), ToolError> {
        self.inner.disconnect(device)
    }

    fn run(&self, request: RunRequest) -> RunOutcome {
        self.inner.run(request)
    }

    fn cancel(&self, job_id: &JobId) -> Result<(), ToolError> {
        self.inner.cancel(job_id)
    }

    fn screenshot(&self, device: &DeviceId) -> Result<Vec<u8>, ToolError> {
        self.inner.screenshot(device)
    }
}

#[test]
fn concurrent_connects_are_serialized_per_device() {
    let backend = Arc::new(CountingConnectBackend {
        inner: FakeBackend::new(&["emu-1"]),
        connect_calls: AtomicUsize::new(0),
    });
    let engine = Engine::new(backend.clone()).unwrap();
    let device = DeviceId::new("emu-1");

    let mut handles = Vec::new();
    for _ in 0..4 {
        let engine = engine.clone();
        let device = device.clone();
        handles.push(std::thread::spawn(move || {
            engine.connect(&device).unwrap();
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }

    assert_eq!(backend.connect_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        engine.device_status(&device).unwrap().state,
        DeviceState::Ready
    );
}

#[test]
fn job_timeout_ends_job_unknown() {
    let config = EngineConfig {
        job_timeout: Some(Duration::from_millis(30)),
        ..EngineConfig::default()
    };
    let engine = Engine::with_config(
        Arc::new(FakeBackend::new(&["emu-1"]).with_delay(Duration::from_millis(500))),
        config,
    )
    .unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();

    let submitted = engine
        .submit(&device, vec![task("Fight")], "timeout")
        .unwrap();
    let waited = engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();
    assert_eq!(waited.status.state, JobState::Unknown);
    assert_eq!(waited.status.error.as_ref().unwrap().code, "job_timeout");
    assert_eq!(
        engine.device_status(&device).unwrap().state,
        DeviceState::Ready
    );
}

#[test]
fn tool_error_serializes_to_mcp_shape() {
    let error = ToolError::DeviceBusy {
        device_id: DeviceId::new("emu-1"),
        job_id: JobId::new("job-1"),
    };
    let value = serde_json::to_value(&error).unwrap();
    assert_eq!(value["code"], "DEVICE_BUSY");
    assert_eq!(value["details"]["device_id"], "emu-1");
    assert_eq!(value["details"]["job_id"], "job-1");
    assert!(value["message"].is_string());

    let missing = serde_json::to_value(ToolError::DeviceNotFound(DeviceId::new("nope"))).unwrap();
    assert_eq!(missing["code"], "DEVICE_NOT_FOUND");
    assert!(missing.get("details").is_none());
}

struct HealthBackend {
    inner: FakeBackend,
    healthy: AtomicBool,
}

impl Backend for HealthBackend {
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn devices(&self) -> Vec<DeviceId> {
        self.inner.devices()
    }

    fn connect(&self, device: &DeviceId) -> Result<(), ToolError> {
        self.inner.connect(device)
    }

    fn disconnect(&self, device: &DeviceId) -> Result<(), ToolError> {
        self.inner.disconnect(device)
    }

    fn run(&self, request: RunRequest) -> RunOutcome {
        self.inner.run(request)
    }

    fn cancel(&self, job_id: &JobId) -> Result<(), ToolError> {
        self.inner.cancel(job_id)
    }

    fn screenshot(&self, device: &DeviceId) -> Result<Vec<u8>, ToolError> {
        self.inner.screenshot(device)
    }

    fn is_connected(&self, _device: &DeviceId) -> bool {
        self.healthy.load(Ordering::SeqCst)
    }
}

fn wait_for(mut condition: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !condition() {
        assert!(
            std::time::Instant::now() < deadline,
            "condition not reached in time"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn heartbeat_failure_marks_ready_device_reconnecting_and_allows_reconnect() {
    let backend = Arc::new(HealthBackend {
        inner: FakeBackend::new(&["emu-1"]),
        healthy: AtomicBool::new(true),
    });
    let config = EngineConfig {
        heartbeat_interval: Some(Duration::from_millis(10)),
        heartbeat_failure_threshold: 3,
        ..EngineConfig::default()
    };
    let engine = Engine::with_config(backend.clone(), config).unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();

    backend.healthy.store(false, Ordering::SeqCst);
    wait_for(|| engine.device_status(&device).unwrap().state == DeviceState::Reconnecting);

    backend.healthy.store(true, Ordering::SeqCst);
    assert_eq!(engine.connect(&device).unwrap().state, DeviceState::Ready);
}

#[test]
fn heartbeat_failure_marks_active_job_unknown() {
    let backend = Arc::new(HealthBackend {
        inner: FakeBackend::new(&["emu-1"]).with_delay(Duration::from_millis(500)),
        healthy: AtomicBool::new(true),
    });
    let config = EngineConfig {
        heartbeat_interval: Some(Duration::from_millis(10)),
        heartbeat_failure_threshold: 3,
        ..EngineConfig::default()
    };
    let engine = Engine::with_config(backend.clone(), config).unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();
    let submitted = engine
        .submit(&device, vec![task("Fight")], "heartbeat-job")
        .unwrap();
    wait_for(|| engine.get_job(&submitted.job_id).unwrap().state == JobState::Running);

    backend.healthy.store(false, Ordering::SeqCst);
    wait_for(|| engine.get_job(&submitted.job_id).unwrap().state == JobState::Unknown);
    let status = engine.get_job(&submitted.job_id).unwrap();
    assert_eq!(status.error.as_ref().unwrap().code, "connection_lost");
    assert_eq!(
        engine.device_status(&device).unwrap().state,
        DeviceState::Reconnecting
    );
}

#[test]
fn list_jobs_returns_newest_first_and_prunes_expired() {
    let backend = Arc::new(FakeBackend::new(&["emu-1"]));
    let config = EngineConfig {
        job_retention: Duration::from_millis(60),
        ..EngineConfig::default()
    };
    let engine = Engine::with_config(backend, config).unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();

    let first = engine
        .submit(&device, vec![task("StartUp")], "k-1")
        .unwrap();
    engine
        .wait_job(&first.job_id, Duration::from_secs(2))
        .unwrap();
    let second = engine
        .submit(&device, vec![task("Recruit")], "k-2")
        .unwrap();
    engine
        .wait_job(&second.job_id, Duration::from_secs(2))
        .unwrap();

    let jobs = engine.list_jobs();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].job_id, second.job_id);
    assert_eq!(jobs[1].job_id, first.job_id);

    std::thread::sleep(Duration::from_millis(80));
    assert!(engine.list_jobs().is_empty());
}

#[test]
fn auto_restart_recovers_device_from_restarting_without_replaying_job() {
    struct PanicOnceBackend {
        inner: FakeBackend,
        panicked: AtomicBool,
    }
    impl Backend for PanicOnceBackend {
        fn capabilities(&self) -> Capabilities {
            self.inner.capabilities()
        }
        fn devices(&self) -> Vec<DeviceId> {
            self.inner.devices()
        }
        fn connect(&self, device: &DeviceId) -> Result<(), ToolError> {
            self.inner.connect(device)
        }
        fn disconnect(&self, device: &DeviceId) -> Result<(), ToolError> {
            self.inner.disconnect(device)
        }
        fn run(&self, request: RunRequest) -> RunOutcome {
            if !self.panicked.swap(true, Ordering::SeqCst) {
                panic!("simulated worker crash");
            }
            self.inner.run(request)
        }
        fn cancel(&self, job_id: &JobId) -> Result<(), ToolError> {
            self.inner.cancel(job_id)
        }
        fn screenshot(&self, device: &DeviceId) -> Result<Vec<u8>, ToolError> {
            self.inner.screenshot(device)
        }
    }

    let backend = Arc::new(PanicOnceBackend {
        inner: FakeBackend::new(&["emu-1"]),
        panicked: AtomicBool::new(false),
    });
    let config = EngineConfig {
        auto_restart_delay: Some(Duration::from_millis(20)),
        ..EngineConfig::default()
    };
    let engine = Engine::with_config(backend, config).unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();

    let crashed = engine
        .submit(&device, vec![task("Fight")], "crash-1")
        .unwrap();
    let done = engine
        .wait_job(&crashed.job_id, Duration::from_secs(3))
        .unwrap();
    assert_eq!(done.status.state, JobState::Unknown);
    assert_eq!(done.status.error.as_ref().unwrap().code, "backend_panic");

    // Wait for auto-restart to return the device to Ready.
    wait_for(|| engine.device_status(&device).unwrap().state == DeviceState::Ready);
    // Crashed job stays Unknown (never replayed).
    assert_eq!(
        engine.get_job(&crashed.job_id).unwrap().state,
        JobState::Unknown
    );
    // New job succeeds cleanly.
    let next = engine
        .submit(&device, vec![task("StartUp")], "recover-2")
        .unwrap();
    let next_done = engine
        .wait_job(&next.job_id, Duration::from_secs(3))
        .unwrap();
    assert_eq!(next_done.status.state, JobState::Succeeded);
}
