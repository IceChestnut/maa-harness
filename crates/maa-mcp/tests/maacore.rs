#![cfg(unix)]

//! Contract tests for the hand-written MaaCore thin FFI wrapper.
//!
//! They build a small mock dynamic library from `tests/fixtures/mock_maa_core.c`
//! with the system C compiler and drive the real `MaaCoreBackend` through
//! `Engine` — no MaaCore installation is required.

use maa_mcp::tool::{
    Backend, DeviceId, DeviceState, Engine, JobState, MaaCoreBackend, MaaCoreConfig,
    MaaCoreDeviceConfig, TaskSpec, TaskState,
};
use serde_json::json;
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

static MOCK_LIBRARY: OnceLock<PathBuf> = OnceLock::new();

fn mock_library() -> &'static Path {
    MOCK_LIBRARY
        .get_or_init(|| {
            let source =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_maa_core.c");
            let dir =
                std::env::temp_dir().join(format!("maa-tool-mock-core-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let output = dir.join(if cfg!(target_os = "macos") {
                "libmock_maa_core.dylib"
            } else {
                "libmock_maa_core.so"
            });
            let mut command = Command::new("cc");
            if cfg!(target_os = "macos") {
                command.arg("-dynamiclib");
            } else {
                command.arg("-shared").arg("-fPIC");
            }
            let status = command
                .arg(&source)
                .arg("-o")
                .arg(&output)
                .output()
                .expect("cc must be available for the mock MaaCore contract test");
            assert!(
                status.status.success(),
                "cc failed: {}",
                String::from_utf8_lossy(&status.stderr)
            );
            output
        })
        .as_path()
}

fn config() -> MaaCoreConfig {
    let mut config = MaaCoreConfig::new(
        mock_library().to_path_buf(),
        std::env::temp_dir(),
        vec![MaaCoreDeviceConfig::new("emu-1", "emulator-5554")],
    );
    config.connect_timeout = Duration::from_secs(2);
    config
}

fn engine_for_backend(config: MaaCoreConfig) -> (Engine, DeviceId) {
    let backend = MaaCoreBackend::load(config).expect("mock MaaCore should load");
    let engine = Engine::new(Arc::new(backend)).unwrap();
    let device = DeviceId::new("emu-1");
    (engine, device)
}

fn mock_string_symbol(symbol_name: &[u8]) -> String {
    let library = unsafe { libloading::Library::new(mock_library()) }.unwrap();
    unsafe {
        let function = library
            .get::<unsafe extern "system" fn() -> *const std::ffi::c_char>(symbol_name)
            .unwrap();
        CStr::from_ptr(function()).to_string_lossy().into_owned()
    }
}

#[test]
fn loads_the_mock_library_and_reports_capabilities() {
    let backend = MaaCoreBackend::load(config()).unwrap();
    let capabilities = backend.capabilities();
    assert_eq!(
        capabilities.core_version.as_deref(),
        Some("mock-maacore-6.23.4")
    );
    assert!(capabilities.task_types.contains(&"Fight".to_owned()));
    assert_eq!(backend.devices(), vec![DeviceId::new("emu-1")]);

    // MaaCore's global state is set up exactly once during load.
    let library = unsafe { libloading::Library::new(mock_library()) }.unwrap();
    let calls = unsafe {
        let function = library
            .get::<unsafe extern "system" fn() -> i32>(b"mock_load_resource_calls\0")
            .unwrap();
        function()
    };
    assert!(calls >= 1);
}

#[test]
fn engine_runs_a_job_through_the_mock_core() {
    let (engine, device) = engine_for_backend(config());
    assert_eq!(engine.connect(&device).unwrap().state, DeviceState::Ready);

    let submitted = engine
        .submit(
            &device,
            vec![TaskSpec::new("Fight", json!({}))],
            "mock-job-1",
        )
        .unwrap();
    let waited = engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();
    assert_eq!(waited.status.state, JobState::Succeeded);
    assert_eq!(waited.status.tasks[0].state, TaskState::Succeeded);

    let events = engine.events(&submitted.job_id, 0, 100).unwrap();
    let kinds: Vec<&str> = events
        .events
        .iter()
        .map(|event| event.kind.as_str())
        .collect();
    assert!(kinds.contains(&"TaskChainStart"));
    assert!(kinds.contains(&"TaskChainCompleted"));
    assert!(kinds.contains(&"AllTasksCompleted"));
    assert_eq!(
        engine.device_status(&device).unwrap().state,
        DeviceState::Ready
    );

    let disconnected = engine.disconnect(&device).unwrap();
    assert_eq!(disconnected.state, DeviceState::Disconnected);
    assert_eq!(engine.connect(&device).unwrap().state, DeviceState::Ready);
}

#[test]
fn playcover_profile_sets_mac_play_tools_touch_mode() {
    let mut config = MaaCoreConfig::new(
        mock_library().to_path_buf(),
        std::env::temp_dir(),
        vec![MaaCoreDeviceConfig::playcover(
            "playcover-1",
            "127.0.0.1:1717",
        )],
    );
    config.connect_timeout = Duration::from_secs(2);
    let backend = MaaCoreBackend::load(config).unwrap();
    let engine = Engine::new(Arc::new(backend)).unwrap();
    let device = DeviceId::new("playcover-1");
    assert_eq!(engine.connect(&device).unwrap().state, DeviceState::Ready);

    let key = unsafe {
        let library = libloading::Library::new(mock_library()).unwrap();
        let function = library
            .get::<unsafe extern "system" fn() -> i32>(b"mock_last_instance_option_key\0")
            .unwrap();
        function()
    };
    assert_eq!(key, 2);
    assert_eq!(
        mock_string_symbol(b"mock_last_instance_option_value\0"),
        "MacPlayTools"
    );
}

#[test]
fn cancel_stops_a_running_mock_job() {
    let mut config = config();
    config.task_types.push("Slow".into());
    let (engine, device) = engine_for_backend(config);
    engine.connect(&device).unwrap();
    let submitted = engine
        .submit(
            &device,
            vec![TaskSpec::new("Slow", json!({}))],
            "mock-cancel",
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(30));
    engine.cancel_job(&submitted.job_id).unwrap();
    let waited = engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();
    assert_eq!(waited.status.state, JobState::Cancelled);
    assert_eq!(
        engine.device_status(&device).unwrap().state,
        DeviceState::Ready
    );
}

#[test]
fn screenshot_reads_the_mock_image_buffer() {
    let (engine, device) = engine_for_backend(config());
    engine.connect(&device).unwrap();
    assert_eq!(
        engine.screenshot(&device).unwrap(),
        b"mock-png-bytes".to_vec()
    );
}

#[test]
fn load_reports_a_missing_library_as_a_backend_error() {
    let config = MaaCoreConfig::new(
        PathBuf::from("/definitely/not/a/maa-core-library"),
        std::env::temp_dir(),
        vec![MaaCoreDeviceConfig::new("emu-1", "emulator-5554")],
    );
    assert!(matches!(
        MaaCoreBackend::load(config),
        Err(maa_mcp::tool::ToolError::Backend(_))
    ));
}

#[test]
fn load_reports_resource_load_failure_as_a_backend_error() {
    let mut bad_resource = config();
    bad_resource.resource_dir = PathBuf::from("/tmp/maa-tool-fail-resource");
    match MaaCoreBackend::load(bad_resource) {
        Err(maa_mcp::tool::ToolError::Backend(message)) => {
            assert!(message.contains("AsstLoadResource"), "{message}")
        }
        Err(other) => panic!("expected Backend error, got {other:?}"),
        Ok(_) => panic!("expected Backend error, got Ok"),
    }
}

#[test]
fn connect_failure_and_timeout_are_backend_errors() {
    let mut unreachable = config();
    unreachable.devices[0].address = "unreachable".into();
    let backend = MaaCoreBackend::load(unreachable).unwrap();
    let engine = Engine::new(Arc::new(backend)).unwrap();
    let device = DeviceId::new("emu-1");
    assert!(matches!(
        engine.connect(&device).unwrap_err(),
        maa_mcp::tool::ToolError::Backend(_)
    ));
    assert_eq!(
        engine.device_status(&device).unwrap().state,
        DeviceState::Disconnected
    );

    let mut timeout = config();
    timeout.devices[0].address = "timeout".into();
    timeout.connect_timeout = Duration::from_millis(20);
    let backend = MaaCoreBackend::load(timeout).unwrap();
    let engine = Engine::new(Arc::new(backend)).unwrap();
    let error = engine.connect(&device).unwrap_err();
    assert!(
        matches!(error, maa_mcp::tool::ToolError::Backend(message) if message.contains("timed out"))
    );
}

#[test]
fn start_failure_ends_the_job_failed() {
    let mut config = config();
    config.task_types.push("RefuseStart".into());
    let (engine, device) = engine_for_backend(config);
    engine.connect(&device).unwrap();
    let submitted = engine
        .submit(
            &device,
            vec![TaskSpec::new("RefuseStart", json!({}))],
            "refuse",
        )
        .unwrap();
    let waited = engine
        .wait_job(&submitted.job_id, Duration::from_secs(5))
        .unwrap();
    assert_eq!(waited.status.state, JobState::Failed);
    assert_eq!(waited.status.error.as_ref().unwrap().code, "start_failed");
}

fn copied_mock_library(tag: &str) -> PathBuf {
    let source = mock_library();
    let dir = std::env::temp_dir().join(format!("maa-tool-mock-copy-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let destination = dir.join(source.file_name().unwrap());
    std::fs::copy(source, &destination).unwrap();
    destination
}

fn mock_i32(path: &Path, symbol_name: &[u8]) -> i32 {
    let library = unsafe { libloading::Library::new(path) }.unwrap();
    unsafe {
        let function = library
            .get::<unsafe extern "system" fn() -> i32>(symbol_name)
            .unwrap();
        function()
    }
}

#[test]
fn load_resource_is_once_per_process_and_handle_is_reused_for_multiple_jobs() {
    let path = copied_mock_library("once");
    let mut config = MaaCoreConfig::new(
        path.clone(),
        std::env::temp_dir(),
        vec![MaaCoreDeviceConfig::new("emu-1", "emulator-5554")],
    );
    config.connect_timeout = Duration::from_secs(2);
    let backend = MaaCoreBackend::load(config.clone()).unwrap();
    let engine = Engine::new(Arc::new(backend)).unwrap();
    let device = DeviceId::new("emu-1");
    engine.connect(&device).unwrap();

    for key in ["once-1", "once-2"] {
        let submitted = engine
            .submit(&device, vec![TaskSpec::new("Fight", json!({}))], key)
            .unwrap();
        let waited = engine
            .wait_job(&submitted.job_id, Duration::from_secs(5))
            .unwrap();
        assert_eq!(waited.status.state, JobState::Succeeded);
    }
    assert_eq!(mock_i32(&path, b"mock_load_resource_calls\0"), 1);
    assert_eq!(mock_i32(&path, b"mock_create_ex_calls\0"), 1);

    // A second backend for the same library+resource does not reload resources.
    let _second = MaaCoreBackend::load(config).unwrap();
    assert_eq!(mock_i32(&path, b"mock_load_resource_calls\0"), 1);
    assert_eq!(mock_i32(&path, b"mock_create_ex_calls\0"), 2);
}
