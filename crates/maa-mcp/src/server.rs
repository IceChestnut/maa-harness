//! MCP Streamable HTTP adapter on top of the `maa-tool` engine.
//!
//! This module deliberately uses only the standard library for HTTP: the
//! daemon listens on loopback, serves one JSON-RPC message per `POST /mcp`,
//! and has no need for a web framework. State (devices, jobs, leases, events)
//! lives in [`maa_tool::Engine`]; this file is only the MCP-facing adapter.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use maa_tool::{DeviceId, DeviceState, Engine, JobId, TaskSpec, ToolError};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::launcher::{GameLauncher, PlayCoverLaunchConfig, PlayCoverLauncher, is_open};
use crate::protocol;

/// Default listen address: loopback only.
pub const DEFAULT_BIND: &str = "127.0.0.1:8765";

/// One bearer token accepted by the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessToken {
    pub token: String,
    /// A read-only token may only call read-only tools.
    pub read_only: bool,
}

impl AccessToken {
    pub fn new(token: impl Into<String>, read_only: bool) -> Self {
        Self {
            token: token.into(),
            read_only,
        }
    }
}

/// Server-side configuration. The client never supplies paths, commands or
/// resource directories; it only references `device_id`.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// If non-empty, every request must carry `Authorization: Bearer <token>`.
    pub tokens: Vec<AccessToken>,
    /// `Origin` values accepted for browser requests. Requests without an
    /// `Origin` header (plain MCP clients) are accepted.
    pub allowed_origins: Vec<String>,
    pub max_body_bytes: usize,
    pub default_wait_job_ms: u64,
    pub max_wait_job_ms: u64,
    /// Optional JSONL audit log path.
    pub audit_log: Option<PathBuf>,
    /// Per-device PlayCover launch configuration (server-side only).
    pub playcover_launchers: HashMap<String, PlayCoverLaunchConfig>,
    /// M2-03 gate: Copilot-family tasks stay disabled until the stone-safety
    /// proof is accepted. Not exposed on the CLI while M2-03 is blocked.
    pub allow_copilot: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            tokens: Vec::new(),
            allowed_origins: Vec::new(),
            max_body_bytes: 1024 * 1024,
            default_wait_job_ms: 10_000,
            max_wait_job_ms: 60_000,
            audit_log: None,
            playcover_launchers: HashMap::new(),
            allow_copilot: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: value.to_string().into_bytes(),
        }
    }

    pub fn text(status: u16, text: &str) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "text/plain; charset=utf-8".into())],
            body: text.as_bytes().to_vec(),
        }
    }

    pub fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

#[derive(Clone)]
pub struct Server {
    inner: Arc<ServerInner>,
}

struct ServerInner {
    engine: Mutex<Engine>,
    config: ServerConfig,
    sessions: Mutex<HashMap<String, ()>>,
    next_session: AtomicU64,
    loading_state: Mutex<String>,
    launcher: Arc<dyn GameLauncher>,
    device_ops: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Server {
    pub fn new(engine: Engine, config: ServerConfig) -> Self {
        Self::with_launcher(engine, config, Arc::new(PlayCoverLauncher))
    }

    pub fn with_launcher(
        engine: Engine,
        config: ServerConfig,
        launcher: Arc<dyn GameLauncher>,
    ) -> Self {
        Self {
            inner: Arc::new(ServerInner {
                engine: Mutex::new(engine),
                config,
                sessions: Mutex::new(HashMap::new()),
                next_session: AtomicU64::new(0),
                loading_state: Mutex::new("ready".into()),
                launcher,
                device_ops: Mutex::new(HashMap::new()),
            }),
        }
    }

    fn device_op_lock(&self, device_id: &str) -> Arc<Mutex<()>> {
        self.inner
            .device_ops
            .lock()
            .unwrap()
            .entry(device_id.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// Reflect a non-ready resource loading state in `maa_get_capabilities`.
    pub fn set_loading_state(&self, state: impl Into<String>) {
        *self.inner.loading_state.lock().unwrap() = state.into();
    }

    /// Replace the engine after a background MaaCore resource load finishes.
    pub fn set_engine(&self, engine: Engine) {
        *self.inner.engine.lock().unwrap() = engine;
    }

    fn engine(&self) -> Engine {
        self.inner.engine.lock().unwrap().clone()
    }

    pub fn config(&self) -> &ServerConfig {
        &self.inner.config
    }

    /// Dispatch one parsed HTTP request. This is the testable seam: callers
    /// never need a socket to exercise the MCP protocol.
    pub fn handle(&self, request: &HttpRequest) -> HttpResponse {
        if request.path != "/mcp" {
            return HttpResponse::text(404, "not found");
        }
        match request.method.as_str() {
            "POST" => self.handle_post(request),
            "DELETE" => self.handle_delete(request),
            "GET" => HttpResponse::text(405, "GET /mcp (SSE) is not supported")
                .with_header("Allow", "POST, DELETE"),
            _ => HttpResponse::text(405, "method not allowed").with_header("Allow", "POST, DELETE"),
        }
    }

    fn handle_delete(&self, request: &HttpRequest) -> HttpResponse {
        if let Err(response) = self.authenticate(request) {
            return response;
        }
        let Some(session) = request.header("mcp-session-id") else {
            return HttpResponse::json(
                400,
                protocol::error(
                    Value::Null,
                    protocol::INVALID_REQUEST,
                    "missing Mcp-Session-Id",
                ),
            );
        };
        if self
            .inner
            .sessions
            .lock()
            .unwrap()
            .remove(session)
            .is_none()
        {
            return HttpResponse::json(
                404,
                protocol::error(Value::Null, protocol::INVALID_REQUEST, "unknown session"),
            );
        }
        HttpResponse::empty(204)
    }

    fn handle_post(&self, request: &HttpRequest) -> HttpResponse {
        if !self.origin_allowed(request) {
            return HttpResponse::json(403, json!({"error": "forbidden_origin"}));
        }
        let content_type = request.header("content-type").unwrap_or("");
        if !content_type
            .to_ascii_lowercase()
            .starts_with("application/json")
        {
            return HttpResponse::text(415, "Content-Type must be application/json");
        }
        let access = match self.authenticate(request) {
            Ok(access) => access,
            Err(response) => return response,
        };
        if request.body.len() > self.inner.config.max_body_bytes {
            return HttpResponse::json(
                413,
                protocol::error(
                    Value::Null,
                    protocol::INVALID_REQUEST,
                    "request body too large",
                ),
            );
        }
        let message: Value = match serde_json::from_slice(&request.body) {
            Ok(value) => value,
            Err(_) => {
                return HttpResponse::json(
                    400,
                    protocol::error(Value::Null, protocol::PARSE_ERROR, "parse error"),
                );
            }
        };
        let Some(object) = message.as_object() else {
            return HttpResponse::json(
                400,
                protocol::error(Value::Null, protocol::INVALID_REQUEST, "invalid request"),
            );
        };
        self.dispatch(object, request, access.as_ref())
    }

    fn dispatch(
        &self,
        object: &Map<String, Value>,
        request: &HttpRequest,
        access: Option<&AccessToken>,
    ) -> HttpResponse {
        let id = object.get("id").cloned();
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            return HttpResponse::json(
                400,
                protocol::error(Value::Null, protocol::INVALID_REQUEST, "missing method"),
            );
        };

        if method == "initialize" {
            let session = self.new_session();
            let response =
                protocol::result(id.unwrap_or(Value::Null), protocol::initialize_result());
            return HttpResponse::json(200, response).with_header("Mcp-Session-Id", &session);
        }

        let Some(session) = request.header("mcp-session-id") else {
            return HttpResponse::json(
                400,
                protocol::error(
                    id.unwrap_or(Value::Null),
                    protocol::INVALID_REQUEST,
                    "missing Mcp-Session-Id",
                ),
            );
        };
        if !self.inner.sessions.lock().unwrap().contains_key(session) {
            return HttpResponse::json(
                404,
                protocol::error(
                    id.unwrap_or(Value::Null),
                    protocol::INVALID_REQUEST,
                    "unknown session",
                ),
            );
        }
        if let Some(version) = request.header("mcp-protocol-version")
            && version != protocol::PROTOCOL_VERSION
        {
            return HttpResponse::json(
                400,
                protocol::error(
                    id.unwrap_or(Value::Null),
                    protocol::INVALID_REQUEST,
                    "unsupported MCP-Protocol-Version",
                ),
            );
        }

        // Notifications carry no id and expect no JSON-RPC response.
        if object.get("id").is_none() {
            if method == "notifications/initialized" {
                return HttpResponse::empty(202);
            }
            return HttpResponse::empty(202);
        }
        let id = id.unwrap_or(Value::Null);

        match method {
            "ping" => HttpResponse::json(200, protocol::result(id, json!({}))),
            "tools/list" => HttpResponse::json(
                200,
                protocol::result(id, json!({"tools": protocol::tools()})),
            ),
            "tools/call" => self.handle_tools_call(id, object.get("params"), access),
            _ => HttpResponse::json(
                200,
                protocol::error(id, protocol::METHOD_NOT_FOUND, "method not found"),
            ),
        }
    }

    fn handle_tools_call(
        &self,
        id: Value,
        params: Option<&Value>,
        access: Option<&AccessToken>,
    ) -> HttpResponse {
        let Some(params) = params.and_then(Value::as_object) else {
            return HttpResponse::json(
                200,
                protocol::error(id, protocol::INVALID_PARAMS, "params must be an object"),
            );
        };
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return HttpResponse::json(
                200,
                protocol::error(id, protocol::INVALID_PARAMS, "missing tool name"),
            );
        };
        if access.is_some_and(|token| token.read_only) && !protocol::is_read_only_tool(name) {
            return HttpResponse::json(
                200,
                protocol::error(
                    id,
                    protocol::FORBIDDEN,
                    "this token is read-only and cannot call a mutating tool",
                ),
            );
        }
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return HttpResponse::json(
                200,
                protocol::error(id, protocol::INVALID_PARAMS, "arguments must be an object"),
            );
        }
        match self.call_tool(name, &arguments) {
            Ok(result) => {
                self.audit(name, &arguments, &result);
                HttpResponse::json(200, protocol::result(id, result))
            }
            Err(failure) => {
                let result = error_result(failure.code, &failure.message);
                self.audit(name, &arguments, &result);
                HttpResponse::json(200, protocol::error(id, failure.code, &failure.message))
            }
        }
    }

    fn call_tool(&self, name: &str, args: &Value) -> Result<Value, RpcFailure> {
        let args = args
            .as_object()
            .ok_or_else(|| RpcFailure::invalid("arguments must be an object"))?;
        let device_lock = args
            .get("device_id")
            .and_then(Value::as_str)
            .map(|device_id| self.device_op_lock(device_id));
        let _device_guard = device_lock.as_ref().map(|lock| lock.lock().unwrap());
        match name {
            "maa_get_capabilities" => {
                let loading = self.inner.loading_state.lock().unwrap().clone();
                if loading != "ready" {
                    return Ok(success(&json!({
                        "daemon_version": protocol::SERVER_VERSION,
                        "core_version": null,
                        "resource_version": null,
                        "task_types": [],
                        "loading_state": loading,
                    })));
                }
                let caps = self.engine().capabilities();
                Ok(success(&json!({
                    "daemon_version": protocol::SERVER_VERSION,
                    "core_version": caps.core_version,
                    "resource_version": caps.resource_version,
                    "task_types": caps.task_types,
                    "loading_state": loading,
                })))
            }
            "maa_list_devices" => {
                let loading = self.inner.loading_state.lock().unwrap().clone();
                if loading != "ready" {
                    let devices: Vec<Value> = self
                        .engine()
                        .devices()
                        .into_iter()
                        .map(|status| json!({"device_id": status.device_id, "state": "loading"}))
                        .collect();
                    Ok(success(
                        &json!({"devices": devices, "loading_state": loading}),
                    ))
                } else {
                    to_success(&json!({"devices": self.engine().devices()}))
                }
            }
            "maa_get_device_status" => {
                let device = DeviceId::new(require_str(args, "device_id")?);
                tool_result(self.engine().device_status(&device))
            }
            "maa_connect" => {
                let device = DeviceId::new(require_str(args, "device_id")?);
                tool_result(self.engine().connect(&device))
            }
            "maa_start_game" => self.start_game(args),
            "maa_submit_job" => self.submit_job(args),
            "maa_get_job" => {
                let job = JobId::new(require_str(args, "job_id")?);
                tool_result(self.engine().get_job(&job))
            }
            "maa_wait_job" => {
                let job = JobId::new(require_str(args, "job_id")?);
                let timeout_ms = optional_u64(args, "timeout_ms")?
                    .unwrap_or(self.inner.config.default_wait_job_ms)
                    .min(self.inner.config.max_wait_job_ms);
                tool_result(
                    self.engine()
                        .wait_job(&job, Duration::from_millis(timeout_ms)),
                )
            }
            "maa_get_job_events" => {
                let job = JobId::new(require_str(args, "job_id")?);
                let cursor = optional_u64(args, "cursor")?.unwrap_or(0);
                let limit = optional_u64(args, "limit")?.unwrap_or(100) as usize;
                tool_result(self.engine().events(&job, cursor, limit))
            }
            "maa_cancel_job" => {
                let job = JobId::new(require_str(args, "job_id")?);
                tool_result(self.engine().cancel_job(&job))
            }
            "maa_screenshot" => {
                let device = DeviceId::new(require_str(args, "device_id")?);
                match self.engine().screenshot(&device) {
                    Ok(bytes) => Ok(json!({
                        "content": [{
                            "type": "image",
                            "data": base64_encode(&bytes),
                            "mimeType": "image/png"
                        }],
                        "isError": false
                    })),
                    Err(error) => Ok(failure_result(&error)),
                }
            }
            other => Err(RpcFailure::invalid(format!("unknown tool: {other}"))),
        }
    }

    fn start_game(&self, args: &Map<String, Value>) -> Result<Value, RpcFailure> {
        let device = DeviceId::new(require_str(args, "device_id")?);
        let status = match self.engine().device_status(&device) {
            Ok(status) => status,
            Err(error) => return Ok(failure_result(&error)),
        };
        if let Some(job_id) = &status.active_job {
            return Ok(failure_result(&ToolError::DeviceBusy {
                device_id: device.clone(),
                job_id: job_id.clone(),
            }));
        }
        let Some(config) = self
            .inner
            .config
            .playcover_launchers
            .get(device.as_str())
            .cloned()
        else {
            return Ok(named_failure_result(
                "START_FAILED",
                "no PlayCover launcher is configured for this device",
            ));
        };
        if status.state == DeviceState::Ready || is_open(&config.address, config.probe_timeout) {
            return Ok(success(&json!({
                "device_id": device.as_str(),
                "state": "already_running",
                "address": config.address,
            })));
        }
        let started_at = Instant::now();
        if let Err(message) = self.inner.launcher.launch(&config) {
            return Ok(named_failure_result("START_FAILED", &message));
        }
        let deadline = started_at + config.launch_timeout;
        loop {
            if is_open(&config.address, config.probe_timeout) {
                return Ok(success(&json!({
                    "device_id": device.as_str(),
                    "state": "started",
                    "address": config.address,
                    "elapsed_ms": started_at.elapsed().as_millis() as u64,
                })));
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(config.poll_interval);
        }
        Ok(named_failure_result(
            "START_FAILED",
            &format!("timed out waiting for PlayTools at {}", config.address),
        ))
    }

    fn submit_job(&self, args: &Map<String, Value>) -> Result<Value, RpcFailure> {
        let device = DeviceId::new(require_str(args, "device_id")?);
        let raw_tasks = args
            .get("tasks")
            .and_then(Value::as_array)
            .ok_or_else(|| RpcFailure::invalid("missing array argument: tasks"))?;
        let mut tasks = Vec::with_capacity(raw_tasks.len());
        for (index, raw) in raw_tasks.iter().enumerate() {
            let object = raw
                .as_object()
                .ok_or_else(|| RpcFailure::invalid(format!("tasks[{index}] must be an object")))?;
            for key in object.keys() {
                if key != "type" && key != "params" {
                    return Err(RpcFailure::invalid(format!(
                        "unknown field in tasks[{index}]: {key}"
                    )));
                }
            }
            let task_type = object.get("type").and_then(Value::as_str).ok_or_else(|| {
                RpcFailure::invalid(format!("tasks[{index}].type must be a string"))
            })?;
            let params = object.get("params").cloned().unwrap_or(Value::Null);
            tasks.push(TaskSpec::new(task_type, params));
        }
        let idempotency_key = require_str(args, "idempotency_key")?;
        let tasks = match self.apply_task_guards(tasks) {
            Ok(tasks) => tasks,
            Err(error) => return Ok(failure_result(&error)),
        };
        tool_result(self.engine().submit(&device, tasks, idempotency_key))
    }

    /// M2-03 input gates applied before a job reaches the engine:
    ///
    /// - Copilot-family tasks (`Copilot`, `SSSCopilot`, ...) are rejected
    ///   unless the server opted in with `allow_copilot`; the stone-safety
    ///   proof for Copilot is still open.
    /// - `Fight` gets `stone` forced to the integer 0; any other value is
    ///   rejected instead of being silently rewritten.
    fn apply_task_guards(&self, mut tasks: Vec<TaskSpec>) -> Result<Vec<TaskSpec>, ToolError> {
        for task in &mut tasks {
            if task.task_type.to_ascii_lowercase().contains("copilot")
                && !self.inner.config.allow_copilot
            {
                return Err(ToolError::InvalidParams(format!(
                    "{} is disabled until M2-03 stone safety is proven (allow_copilot=false)",
                    task.task_type
                )));
            }
            if task.task_type != "Fight" {
                continue;
            }
            match &mut task.params {
                Value::Null => {
                    task.params = json!({ "stone": 0 });
                }
                Value::Object(map) => {
                    if let Some(stone) = map.get("stone")
                        && !is_zero_number(stone)
                    {
                        return Err(ToolError::InvalidParams(
                            "Fight stone must be 0; stone consumption is disabled".into(),
                        ));
                    }
                    map.insert("stone".into(), json!(0));
                }
                _ => {}
            }
        }
        Ok(tasks)
    }

    fn new_session(&self) -> String {
        let n = self.inner.next_session.fetch_add(1, Ordering::SeqCst) + 1;
        let session = format!("maa-mcp-session-{n}");
        self.inner
            .sessions
            .lock()
            .unwrap()
            .insert(session.clone(), ());
        session
    }

    fn origin_allowed(&self, request: &HttpRequest) -> bool {
        let Some(origin) = request.header("origin") else {
            return true;
        };
        self.inner
            .config
            .allowed_origins
            .iter()
            .any(|allowed| allowed == origin)
    }

    fn authenticate(&self, request: &HttpRequest) -> Result<Option<AccessToken>, HttpResponse> {
        if self.inner.config.tokens.is_empty() {
            return Ok(None);
        }
        let token = bearer_token(request).unwrap_or("");
        self.inner
            .config
            .tokens
            .iter()
            .find(|candidate| candidate.token == token)
            .cloned()
            .map(Some)
            .ok_or_else(|| {
                HttpResponse::json(401, json!({"error": "unauthorized"}))
                    .with_header("WWW-Authenticate", "Bearer")
            })
    }

    fn audit(&self, tool: &str, args: &Value, result: &Value) {
        let Some(path) = &self.inner.config.audit_log else {
            return;
        };
        let mut record = json!({
            "ts_ms": now_ms(),
            "tool": tool,
            "is_error": result.get("isError").and_then(Value::as_bool).unwrap_or(false),
            "arguments_digest": digest(&args.to_string()),
        });
        if let Some(device_id) = args.get("device_id").and_then(Value::as_str) {
            record["device_id"] = json!(device_id);
        }
        if let Some(job_id) = args.get("job_id").and_then(Value::as_str) {
            record["job_id"] = json!(job_id);
        }
        if record.get("job_id").is_none()
            && let Some(text) = result.pointer("/content/0/text").and_then(Value::as_str)
            && let Ok(value) = serde_json::from_str::<Value>(text)
            && let Some(job_id) = value.get("job_id").and_then(Value::as_str)
        {
            record["job_id"] = json!(job_id);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{record}");
        }
    }
}

struct RpcFailure {
    code: i64,
    message: String,
}

impl RpcFailure {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: protocol::INVALID_PARAMS,
            message: message.into(),
        }
    }
}

fn require_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, RpcFailure> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| RpcFailure::invalid(format!("missing string argument: {key}")))
}

fn optional_u64(args: &Map<String, Value>, key: &str) -> Result<Option<u64>, RpcFailure> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| RpcFailure::invalid(format!("{key} must be a non-negative integer"))),
    }
}

fn is_zero_number(value: &Value) -> bool {
    value.as_i64() == Some(0) || value.as_u64() == Some(0) || value.as_f64() == Some(0.0)
}

fn bearer_token(request: &HttpRequest) -> Option<&str> {
    let header = request.header("authorization")?;
    let (scheme, token) = header.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        Some(token.trim())
    } else {
        None
    }
}

fn success(value: &Value) -> Value {
    json!({
        "content": [{"type": "text", "text": value.to_string()}],
        "isError": false
    })
}

fn to_success<T: Serialize>(value: &T) -> Result<Value, RpcFailure> {
    Ok(success(&serde_json::to_value(value).unwrap()))
}

fn failure_result(error: &ToolError) -> Value {
    json!({
        "content": [{"type": "text", "text": error.to_json().to_string()}],
        "isError": true
    })
}

fn error_result(code: i64, message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": json!({"code": code, "message": message}).to_string()}],
        "isError": true
    })
}

fn named_failure_result(code: &str, message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": json!({"code": code, "message": message}).to_string()}],
        "isError": true
    })
}

fn tool_result<T: Serialize>(result: Result<T, ToolError>) -> Result<Value, RpcFailure> {
    match result {
        Ok(value) => to_success(&value),
        Err(error) => Ok(failure_result(&error)),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn digest(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(a >> 2) as usize] as char);
        out.push(TABLE[(((a & 0x03) << 4) | (b >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b & 0x0f) << 2) | (c >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(c & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Serve connections until the listener is closed. Each connection is handled
/// on its own thread; state is shared through the cloneable [`Server`].
pub fn serve(listener: TcpListener, server: Server) -> io::Result<()> {
    for stream in listener.incoming() {
        let stream = stream?;
        let server = server.clone();
        std::thread::spawn(move || {
            let _ = handle_connection(stream, &server);
        });
    }
    Ok(())
}

fn handle_connection(mut stream: TcpStream, server: &Server) -> io::Result<()> {
    let request = match read_request(&mut stream) {
        Ok(request) => request,
        Err(error) => {
            let response = HttpResponse::text(400, &format!("bad request: {error}"));
            write_response(&mut stream, &response)?;
            return Ok(());
        }
    };
    let response = server.handle(&request);
    write_response(&mut stream, &response)
}

fn read_request(stream: &mut TcpStream) -> io::Result<HttpRequest> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(index) = find_subslice(&buf, b"\r\n\r\n") {
            break index;
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "no header terminator",
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 64 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "headers too large",
            ));
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default();
    let path = target.split('?').next().unwrap_or(target).to_string();
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
    let content_length = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let body_start = header_end + 4;
    while buf.len() < body_start + content_length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = buf[body_start..(body_start + content_length).min(buf.len())].to_vec();
    Ok(HttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn write_response(stream: &mut TcpStream, response: &HttpResponse) -> io::Result<()> {
    let reason = match response.status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        _ => "OK",
    };
    let mut head = format!("HTTP/1.1 {} {}\r\n", response.status, reason);
    for (name, value) in &response.headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str(&format!("Content-Length: {}\r\n", response.body.len()));
    head.push_str("Connection: close\r\n\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&response.body)?;
    stream.flush()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
