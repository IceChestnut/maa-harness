//! Hand-written, minimal FFI wrapper for the MaaCore C API.
//!
//! This is the only module that knows about the native ABI. The library is
//! loaded at runtime with `libloading` (no link-time dependency), so CI and
//! normal `cargo test` do not need MaaCore installed. The declarations below
//! are a hand-written subset of `AsstCaller.h` and the related enums from
//! MaaCore v6.23.4 — see ADR-014.

use crate::tool::backend::{Backend, BackendEvent, Capabilities, JobSink, RunOutcome, RunRequest};
use crate::tool::model::{DeviceId, ErrorInfo, JobId, TaskState, ToolError};
use libloading::Library;
use serde_json::Value;
use std::collections::HashSet;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

type AsstHandle = *mut c_void;
type AsstBool = u8;
type AsstSize = u64;
type AsstTaskId = i32;
type AsstApiCallback = unsafe extern "system" fn(i32, *const c_char, *mut c_void);

type FnSetUserDir = unsafe extern "system" fn(*const c_char) -> AsstBool;
type FnLoadResource = unsafe extern "system" fn(*const c_char) -> AsstBool;
type FnGetVersion = unsafe extern "system" fn() -> *const c_char;
type FnCreateEx = unsafe extern "system" fn(AsstApiCallback, *mut c_void) -> AsstHandle;
type FnDestroy = unsafe extern "system" fn(AsstHandle);
type FnSetInstanceOption = unsafe extern "system" fn(AsstHandle, i32, *const c_char) -> AsstBool;
type FnConnect =
    unsafe extern "system" fn(AsstHandle, *const c_char, *const c_char, *const c_char) -> AsstBool;
type FnAppendTask =
    unsafe extern "system" fn(AsstHandle, *const c_char, *const c_char) -> AsstTaskId;
type FnStart = unsafe extern "system" fn(AsstHandle) -> AsstBool;
type FnStop = unsafe extern "system" fn(AsstHandle) -> AsstBool;
type FnConnected = unsafe extern "system" fn(AsstHandle) -> AsstBool;
type FnGetImage = unsafe extern "system" fn(AsstHandle, *mut c_void, AsstSize) -> AsstSize;
type FnAsyncScreencap = unsafe extern "system" fn(AsstHandle, AsstBool) -> i32;

/// `AsstLoadResource` is process-global: call it at most once per
/// (library path, resource directory) pair.
static LOADED_RESOURCES: OnceLock<Mutex<HashSet<(PathBuf, PathBuf)>>> = OnceLock::new();

/// `AsstInstanceOptionKey::TouchMode`
const INSTANCE_OPTION_TOUCH_MODE: i32 = 2;
/// `AsstMsg::AllTasksCompleted`
const MSG_ALL_TASKS_COMPLETED: i32 = 3;
/// `AsstMsg::TaskChainError`
const MSG_TASK_CHAIN_ERROR: i32 = 10_000;
/// `AsstMsg::TaskChainStart`
const MSG_TASK_CHAIN_START: i32 = 10_001;
/// `AsstMsg::TaskChainCompleted`
const MSG_TASK_CHAIN_COMPLETED: i32 = 10_002;
/// `AsstMsg::TaskChainStopped`
const MSG_TASK_CHAIN_STOPPED: i32 = 10_004;
/// MaaCore's sentinel meaning the caller-provided buffer is too small.
const ASST_SIZE_TOO_SMALL: AsstSize = AsstSize::MAX;

/// Configuration for one device profile handled by a [`MaaCoreBackend`].
#[derive(Clone, Debug)]
pub struct MaaCoreDeviceConfig {
    pub id: DeviceId,
    /// `adb_path` argument to `AsstConnect`; empty for PlayCover.
    pub adb_path: String,
    /// `address` argument to `AsstConnect` (PlayTools address for PlayCover).
    pub address: String,
    /// `config` argument to `AsstConnect` (`CompatMac` / `General` / ...).
    pub connection_config: String,
    /// Optional `InstanceOptionKey::TouchMode` value (e.g. `MacPlayTools`).
    pub touch_mode: Option<String>,
}

impl MaaCoreDeviceConfig {
    /// An ADB-connected device profile with platform-default connection config.
    pub fn new(id: impl Into<DeviceId>, address: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            adb_path: "adb".into(),
            address: address.into(),
            connection_config: default_connection_config().into(),
            touch_mode: None,
        }
    }

    /// The maa-cli `PlayCover` / `PlayTools` preset: no adb_path, PlayTools
    /// address (default `127.0.0.1:1717`), macOS `CompatMac` and MacPlayTools.
    pub fn playcover(id: impl Into<DeviceId>, address: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            adb_path: String::new(),
            address: address.into(),
            connection_config: "CompatMac".into(),
            touch_mode: Some("MacPlayTools".into()),
        }
    }
}

fn default_connection_config() -> &'static str {
    if cfg!(target_os = "macos") {
        "CompatMac"
    } else if cfg!(target_os = "windows") {
        "General"
    } else {
        "CompatPOSIXShell"
    }
}

/// Everything [`MaaCoreBackend::load`] needs to load MaaCore and create one
/// `AsstHandle` per device.
#[derive(Clone, Debug)]
pub struct MaaCoreConfig {
    pub library_path: PathBuf,
    pub resource_dir: PathBuf,
    pub user_dir: Option<PathBuf>,
    pub devices: Vec<MaaCoreDeviceConfig>,
    pub task_types: Vec<String>,
    pub resource_version: Option<String>,
    pub connect_timeout: Duration,
}

impl MaaCoreConfig {
    pub fn new(
        library_path: impl Into<PathBuf>,
        resource_dir: impl Into<PathBuf>,
        devices: Vec<MaaCoreDeviceConfig>,
    ) -> Self {
        Self {
            library_path: library_path.into(),
            resource_dir: resource_dir.into(),
            user_dir: None,
            devices,
            task_types: default_task_types(),
            resource_version: None,
            connect_timeout: Duration::from_secs(10),
        }
    }
}

pub fn default_task_types() -> Vec<String> {
    [
        "StartUp",
        "CloseDown",
        "Fight",
        "Recruit",
        "Infrast",
        "Mall",
        "Award",
        "Roguelike",
        "Copilot",
        "SSSCopilot",
        "Depot",
        "OperBox",
        "Reclamation",
    ]
    .iter()
    .map(|kind| (*kind).to_owned())
    .collect()
}

/// Raw MaaCore function pointers plus the library that keeps them valid.
struct MaaCoreApi {
    _library: Library,
    asst_set_user_dir: FnSetUserDir,
    asst_load_resource: FnLoadResource,
    asst_get_version: FnGetVersion,
    asst_create_ex: FnCreateEx,
    asst_destroy: FnDestroy,
    asst_set_instance_option: FnSetInstanceOption,
    asst_connect: FnConnect,
    asst_append_task: FnAppendTask,
    asst_start: FnStart,
    asst_stop: FnStop,
    asst_connected: FnConnected,
    asst_get_image: FnGetImage,
    asst_async_screencap: FnAsyncScreencap,
}

impl MaaCoreApi {
    fn load(path: &Path) -> Result<Self, ToolError> {
        // SAFETY: loading an arbitrary native library is unsafe; the caller
        // supplies a path from server-side configuration, never from a client.
        let library = unsafe { Library::new(path) }.map_err(|error| {
            ToolError::Backend(format!(
                "cannot load MaaCore library {}: {error}",
                path.display()
            ))
        })?;
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {
                unsafe {
                    *library
                        .get::<$ty>(concat!($name, "\0").as_bytes())
                        .map_err(|error| {
                            ToolError::Backend(format!("missing MaaCore symbol {}: {error}", $name))
                        })?
                }
            };
        }
        Ok(Self {
            asst_set_user_dir: symbol!("AsstSetUserDir", FnSetUserDir),
            asst_load_resource: symbol!("AsstLoadResource", FnLoadResource),
            asst_get_version: symbol!("AsstGetVersion", FnGetVersion),
            asst_create_ex: symbol!("AsstCreateEx", FnCreateEx),
            asst_destroy: symbol!("AsstDestroy", FnDestroy),
            asst_set_instance_option: symbol!("AsstSetInstanceOption", FnSetInstanceOption),
            asst_connect: symbol!("AsstConnect", FnConnect),
            asst_append_task: symbol!("AsstAppendTask", FnAppendTask),
            asst_start: symbol!("AsstStart", FnStart),
            asst_stop: symbol!("AsstStop", FnStop),
            asst_connected: symbol!("AsstConnected", FnConnected),
            asst_get_image: symbol!("AsstGetImage", FnGetImage),
            asst_async_screencap: symbol!("AsstAsyncScreencap", FnAsyncScreencap),
            _library: library,
        })
    }
}

#[derive(Default)]
struct RunState {
    sink: Option<Arc<dyn JobSink>>,
    job: Option<JobId>,
    /// `(MaaCore task id, index in request.tasks)`
    task_index: Vec<(AsstTaskId, usize)>,
    outcome: Option<RunOutcome>,
}

struct DeviceRuntime {
    id: DeviceId,
    config: MaaCoreDeviceConfig,
    handle: AtomicPtr<c_void>,
    run: Mutex<RunState>,
    done: Condvar,
}

/// A real [`Backend`] implemented as a thin hand-written wrapper over the
/// MaaCore C API. One `AsstHandle` is created per configured device.
pub struct MaaCoreBackend {
    api: Arc<MaaCoreApi>,
    devices: Mutex<Vec<Arc<DeviceRuntime>>>,
    task_types: Vec<String>,
    core_version: String,
    resource_version: Option<String>,
    connect_timeout: Duration,
}

impl MaaCoreBackend {
    pub fn load(config: MaaCoreConfig) -> Result<Self, ToolError> {
        let api = Arc::new(MaaCoreApi::load(&config.library_path)?);
        if let Some(user_dir) = &config.user_dir {
            let path = path_to_cstring(user_dir)?;
            let ok = unsafe { (api.asst_set_user_dir)(path.as_ptr()) };
            if ok != 1 {
                return Err(ToolError::Backend("AsstSetUserDir failed".into()));
            }
        }
        let resource = path_to_cstring(&config.resource_dir)?;
        let loaded_key = (config.library_path.clone(), config.resource_dir.clone());
        let mut loaded = LOADED_RESOURCES
            .get_or_init(|| Mutex::new(HashSet::new()))
            .lock()
            .unwrap();
        if !loaded.contains(&loaded_key) {
            let ok = unsafe { (api.asst_load_resource)(resource.as_ptr()) };
            if ok != 1 {
                return Err(ToolError::Backend("AsstLoadResource failed".into()));
            }
            loaded.insert(loaded_key);
        }
        drop(loaded);
        let version_ptr = unsafe { (api.asst_get_version)() };
        if version_ptr.is_null() {
            return Err(ToolError::Backend("AsstGetVersion returned null".into()));
        }
        let core_version = unsafe { CStr::from_ptr(version_ptr) }
            .to_string_lossy()
            .into_owned();

        let mut devices = Vec::with_capacity(config.devices.len());
        for device_config in config.devices {
            let runtime = Arc::new(DeviceRuntime {
                id: device_config.id.clone(),
                config: device_config,
                handle: AtomicPtr::new(std::ptr::null_mut()),
                run: Mutex::new(RunState::default()),
                done: Condvar::new(),
            });
            let context = Arc::as_ptr(&runtime) as *mut c_void;
            let handle = unsafe { (api.asst_create_ex)(maa_core_callback, context) };
            if handle.is_null() {
                return Err(ToolError::Backend(
                    "AsstCreateEx returned a null handle".into(),
                ));
            }
            runtime.handle.store(handle, Ordering::SeqCst);
            devices.push(runtime);
        }

        Ok(Self {
            api,
            devices: Mutex::new(devices),
            task_types: config.task_types,
            core_version,
            resource_version: config.resource_version,
            connect_timeout: config.connect_timeout,
        })
    }

    fn device(&self, device_id: &DeviceId) -> Result<Arc<DeviceRuntime>, ToolError> {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .find(|device| &device.id == device_id)
            .cloned()
            .ok_or_else(|| ToolError::DeviceNotFound(device_id.clone()))
    }
}

impl Drop for MaaCoreBackend {
    fn drop(&mut self) {
        let devices = self.devices.get_mut().unwrap();
        for device in devices.drain(..) {
            let handle = device.handle.swap(std::ptr::null_mut(), Ordering::SeqCst);
            if !handle.is_null() {
                unsafe { (self.api.asst_destroy)(handle) };
            }
        }
    }
}

impl Backend for MaaCoreBackend {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            core_version: Some(self.core_version.clone()),
            resource_version: self.resource_version.clone(),
            task_types: self.task_types.clone(),
        }
    }

    fn devices(&self) -> Vec<DeviceId> {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .map(|device| device.id.clone())
            .collect()
    }

    fn add_device(&self, device_id: &DeviceId, address: Option<&str>) -> Result<(), ToolError> {
        let address = address
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ToolError::InvalidParams("address is required for MaaCore".into()))?;
        let mut devices = self.devices.lock().unwrap();
        if devices.iter().any(|d| &d.id == device_id) {
            return Err(ToolError::InvalidParams(format!(
                "device {device_id} already exists"
            )));
        }
        let device_config = MaaCoreDeviceConfig::playcover(device_id.as_str(), address);
        let runtime = Arc::new(DeviceRuntime {
            id: device_id.clone(),
            config: device_config,
            handle: AtomicPtr::new(std::ptr::null_mut()),
            run: Mutex::new(RunState::default()),
            done: Condvar::new(),
        });
        let context = Arc::as_ptr(&runtime) as *mut c_void;
        let handle = unsafe { (self.api.asst_create_ex)(maa_core_callback, context) };
        if handle.is_null() {
            return Err(ToolError::Backend(
                "AsstCreateEx returned a null handle".into(),
            ));
        }
        runtime.handle.store(handle, Ordering::SeqCst);
        devices.push(runtime);
        Ok(())
    }

    fn remove_device(&self, device_id: &DeviceId) -> Result<(), ToolError> {
        let removed = {
            let mut devices = self.devices.lock().unwrap();
            let Some(pos) = devices.iter().position(|d| &d.id == device_id) else {
                return Err(ToolError::DeviceNotFound(device_id.clone()));
            };
            devices.remove(pos)
        };
        let handle = removed.handle.swap(std::ptr::null_mut(), Ordering::SeqCst);
        if !handle.is_null() {
            unsafe { (self.api.asst_destroy)(handle) };
        }
        Ok(())
    }

    fn connect(&self, device_id: &DeviceId) -> Result<(), ToolError> {
        let device = self.device(device_id)?;
        let handle = device.handle.load(Ordering::SeqCst);
        if let Some(touch_mode) = &device.config.touch_mode {
            let value = CString::new(touch_mode.as_str())
                .map_err(|_| ToolError::Backend("touch_mode contains NUL".into()))?;
            let ok = unsafe {
                (self.api.asst_set_instance_option)(
                    handle,
                    INSTANCE_OPTION_TOUCH_MODE,
                    value.as_ptr(),
                )
            };
            if ok != 1 {
                return Err(ToolError::Backend(
                    "AsstSetInstanceOption(TouchMode) failed".into(),
                ));
            }
        }
        let adb = CString::new(device.config.adb_path.as_str())
            .map_err(|_| ToolError::Backend("adb_path contains NUL".into()))?;
        let address = CString::new(device.config.address.as_str())
            .map_err(|_| ToolError::Backend("address contains NUL".into()))?;
        let config = CString::new(device.config.connection_config.as_str())
            .map_err(|_| ToolError::Backend("connection_config contains NUL".into()))?;
        let ok = unsafe {
            (self.api.asst_connect)(handle, adb.as_ptr(), address.as_ptr(), config.as_ptr())
        };
        if ok != 1 {
            return Err(ToolError::Backend(format!(
                "AsstConnect failed for {device_id}"
            )));
        }
        let deadline = Instant::now() + self.connect_timeout;
        loop {
            if unsafe { (self.api.asst_connected)(handle) } == 1 {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(ToolError::Backend(format!(
                    "connect timed out for {device_id}"
                )));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn disconnect(&self, device_id: &DeviceId) -> Result<(), ToolError> {
        let device = self.device(device_id)?;
        let handle = device.handle.swap(std::ptr::null_mut(), Ordering::SeqCst);
        if !handle.is_null() {
            unsafe { (self.api.asst_stop)(handle) };
            unsafe { (self.api.asst_destroy)(handle) };
        }
        let context = Arc::as_ptr(&device) as *mut c_void;
        let new_handle = unsafe { (self.api.asst_create_ex)(maa_core_callback, context) };
        if new_handle.is_null() {
            return Err(ToolError::Backend(
                "AsstCreateEx returned a null handle on reconnect".into(),
            ));
        }
        device.handle.store(new_handle, Ordering::SeqCst);
        Ok(())
    }

    fn run(&self, request: RunRequest) -> RunOutcome {
        let Ok(device) = self.device(&request.device_id) else {
            return RunOutcome::Unknown(ErrorInfo::new("device_not_found", "unknown device"));
        };
        {
            let mut state = device.run.lock().unwrap();
            state.sink = Some(request.sink.clone());
            state.job = Some(request.job_id.clone());
            state.task_index.clear();
            state.outcome = None;
        }
        let handle = device.handle.load(Ordering::SeqCst);
        let mut appended = 0usize;
        for (index, task) in request.tasks.iter().enumerate() {
            let Ok(task_type) = CString::new(task.task_type.as_str()) else {
                return self.abort_run(&device, "invalid_task_type", "task type contains NUL");
            };
            let params = if task.params.is_null() {
                serde_json::json!({})
            } else {
                task.params.clone()
            };
            let Ok(params) = CString::new(params.to_string()) else {
                return self.abort_run(&device, "invalid_task_params", "task params contains NUL");
            };
            let task_id =
                unsafe { (self.api.asst_append_task)(handle, task_type.as_ptr(), params.as_ptr()) };
            if task_id == 0 {
                return self.abort_run(&device, "append_task_failed", "AsstAppendTask returned 0");
            }
            device.run.lock().unwrap().task_index.push((task_id, index));
            appended += 1;
        }
        if appended == 0 {
            return self.abort_run(&device, "empty_task_list", "a job needs at least one task");
        }
        if unsafe { (self.api.asst_start)(handle) } != 1 {
            return self.abort_run(&device, "start_failed", "AsstStart returned false");
        }

        let mut stop_sent = false;
        loop {
            let mut state = device.run.lock().unwrap();
            if let Some(outcome) = state.outcome.clone() {
                state.sink = None;
                state.job = None;
                state.task_index.clear();
                return outcome;
            }
            if request.cancel.load(Ordering::SeqCst) && !stop_sent {
                drop(state);
                unsafe { (self.api.asst_stop)(handle) };
                stop_sent = true;
                continue;
            }
            let (guard, _) = device
                .done
                .wait_timeout(state, Duration::from_millis(25))
                .unwrap();
            drop(guard);
        }
    }

    fn cancel(&self, job_id: &JobId) -> Result<(), ToolError> {
        let devices: Vec<Arc<DeviceRuntime>> = self.devices.lock().unwrap().clone();
        for device in &devices {
            let matches = device.run.lock().unwrap().job.as_ref() == Some(job_id);
            if matches {
                let handle = device.handle.load(Ordering::SeqCst);
                if unsafe { (self.api.asst_stop)(handle) } != 1 {
                    return Err(ToolError::Backend("AsstStop returned false".into()));
                }
                return Ok(());
            }
        }
        Ok(())
    }

    fn is_connected(&self, device_id: &DeviceId) -> bool {
        match self.device(device_id) {
            Ok(device) => {
                let handle = device.handle.load(Ordering::SeqCst);
                unsafe { (self.api.asst_connected)(handle) == 1 }
            }
            Err(_) => false,
        }
    }

    fn screenshot(&self, device_id: &DeviceId) -> Result<Vec<u8>, ToolError> {
        let device = self.device(device_id)?;
        let handle = device.handle.load(Ordering::SeqCst);
        // AsstGetImage only returns the most recent screenshot; ask MaaCore
        // to take a fresh one first (maa-core's get_fresh_image does the same).
        if unsafe { (self.api.asst_async_screencap)(handle, 1) } == 0 {
            return Err(ToolError::Backend("AsstAsyncScreencap returned 0".into()));
        }
        let mut size = 1024 * 1024;
        loop {
            let mut buffer = vec![0u8; size];
            let written = unsafe {
                (self.api.asst_get_image)(
                    handle,
                    buffer.as_mut_ptr() as *mut c_void,
                    size as AsstSize,
                )
            };
            if written == ASST_SIZE_TOO_SMALL {
                if size >= 32 * 1024 * 1024 {
                    return Err(ToolError::Backend("screenshot exceeds 32 MiB".into()));
                }
                size *= 2;
                continue;
            }
            if written == 0 {
                return Err(ToolError::Backend("no screenshot is available".into()));
            }
            buffer.truncate(written as usize);
            return Ok(buffer);
        }
    }
}

impl MaaCoreBackend {
    fn abort_run(&self, device: &Arc<DeviceRuntime>, code: &str, message: &str) -> RunOutcome {
        let outcome = RunOutcome::Failed(ErrorInfo::new(code, message));
        let mut state = device.run.lock().unwrap();
        state.outcome = Some(outcome.clone());
        state.sink = None;
        state.job = None;
        state.task_index.clear();
        outcome
    }
}

fn path_to_cstring(path: &Path) -> Result<CString, ToolError> {
    CString::new(path.to_string_lossy().as_bytes().to_vec())
        .map_err(|_| ToolError::Backend("path contains NUL".into()))
}

fn message_kind(msg: i32) -> &'static str {
    match msg {
        0 => "InternalError",
        1 => "InitFailed",
        2 => "ConnectionInfo",
        3 => "AllTasksCompleted",
        4 => "AsyncCallInfo",
        5 => "Destroyed",
        10_000 => "TaskChainError",
        10_001 => "TaskChainStart",
        10_002 => "TaskChainCompleted",
        10_003 => "TaskChainExtraInfo",
        10_004 => "TaskChainStopped",
        20_000 => "SubTaskError",
        20_001 => "SubTaskStart",
        20_002 => "SubTaskCompleted",
        20_003 => "SubTaskExtraInfo",
        20_004 => "SubTaskStopped",
        30_000 => "ReportRequest",
        _ => "Unknown",
    }
}

/// `AsstApiCallback` trampoline. `custom_arg` is the `Arc<DeviceRuntime>`
/// pointer registered with `AsstCreateEx`.
unsafe extern "system" fn maa_core_callback(
    msg: i32,
    details_json: *const c_char,
    custom_arg: *mut c_void,
) {
    if custom_arg.is_null() {
        return;
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let device = unsafe { &*(custom_arg as *const DeviceRuntime) };
        let payload = if details_json.is_null() {
            Value::Null
        } else {
            let text = unsafe { CStr::from_ptr(details_json) }.to_string_lossy();
            serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text.into_owned()))
        };
        let task_id = payload
            .get("taskid")
            .and_then(Value::as_i64)
            .map(|id| id as i32);
        let (sink, index) = {
            let state = device.run.lock().unwrap();
            let Some(sink) = state.sink.clone() else {
                return;
            };
            let index = task_id.and_then(|id| {
                state
                    .task_index
                    .iter()
                    .find(|(candidate, _)| *candidate == id)
                    .map(|(_, index)| *index)
            });
            (sink, index)
        };
        sink.event(BackendEvent {
            kind: message_kind(msg).to_string(),
            task_id: task_id.map(i64::from),
            payload: payload.clone(),
        });
        if let Some(index) = index {
            let state = match msg {
                MSG_TASK_CHAIN_START => Some(TaskState::Running),
                MSG_TASK_CHAIN_COMPLETED => Some(TaskState::Succeeded),
                MSG_TASK_CHAIN_ERROR => Some(TaskState::Failed),
                MSG_TASK_CHAIN_STOPPED => Some(TaskState::Cancelled),
                _ => None,
            };
            if let Some(state) = state {
                sink.task_state(index, state);
            }
        }
        let terminal = match msg {
            MSG_ALL_TASKS_COMPLETED => Some(RunOutcome::Succeeded {
                summary: Some(payload.clone()),
            }),
            MSG_TASK_CHAIN_ERROR => Some(RunOutcome::Failed(ErrorInfo::new(
                "task_chain_error",
                payload.to_string(),
            ))),
            MSG_TASK_CHAIN_STOPPED => Some(RunOutcome::Cancelled),
            0 | 1 => Some(RunOutcome::Unknown(ErrorInfo::new(
                "maa_core_error",
                payload.to_string(),
            ))),
            _ => None,
        };
        if let Some(outcome) = terminal {
            let mut state = device.run.lock().unwrap();
            if state.outcome.is_none() {
                state.outcome = Some(outcome);
            }
            device.done.notify_all();
        }
    }));
    let _ = result;
}
