//! MCP Streamable HTTP adapter on top of the `tool` engine.
//!
//! This module deliberately uses only the standard library for HTTP: the
//! daemon listens on loopback, serves one JSON-RPC message per `POST /mcp`,
//! and has no need for a web framework. State (devices, jobs, leases, events)
//! lives in [`crate::tool::Engine`]; this file is only the MCP-facing adapter.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::tool::{
    DeviceId, DeviceState, Engine, JobId, JobState, MAX_EVENTS_PER_PAGE, TaskSpec, ToolError,
};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::installer::{
    DEFAULT_CHANNEL, DEFAULT_MANIFEST_BASE, HttpClient, InstallPaths, UreqClient, install_manifest,
    manifest_url, parse_manifest,
};
use crate::launcher::{
    GameLauncher, PlayCoverLaunchConfig, PlayCoverLauncher, click_normalized, is_open,
};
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
    /// Optional server-side path to MaaCore's `asst.log` for read-only tailing.
    pub maacore_log: Option<PathBuf>,
    /// Optional server-side install root (contains `install.json`) for `/admin/install`.
    pub install_root: Option<PathBuf>,
    /// Maximum number of entries retained in the in-memory daemon log ring buffer.
    pub max_daemon_logs: usize,
    /// Per-device PlayCover launch configuration (server-side only).
    pub playcover_launchers: HashMap<String, PlayCoverLaunchConfig>,
    /// Optional bearer token for read-only `/admin/*` endpoints.
    /// When empty and `tokens` is non-empty, `/admin/*` rejects requests to
    /// avoid exposing the admin plane without authentication.
    pub admin_token: Option<String>,
    /// Optional bearer token for mutating `/admin/*` endpoints (`POST`/`PATCH`).
    /// A read-only `admin_token` cannot call mutating admin endpoints.
    pub admin_write_token: Option<String>,
    /// Optional IPv4 CIDR allowlist (e.g. `192.168.193.0/24`). When non-empty,
    /// loopback and matching IPv4 peers are accepted; all others get 403.
    pub allowed_cidrs: Vec<(Ipv4Addr, u8)>,
    /// Optional explicit proxy URL for MaaCore manifest/asset downloads
    /// (e.g. `http://127.0.0.1:7890`). Falls back to env vars when unset.
    pub download_proxy: Option<String>,
    /// When `true` (default), `Fight` and `Copilot`-family tasks force `stone = 0`
    /// and reject any non-zero `stone`. Hot-reloadable via `PATCH /admin/config`.
    pub enforce_no_stone: bool,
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
            maacore_log: None,
            install_root: None,
            max_daemon_logs: 500,
            playcover_launchers: HashMap::new(),
            admin_token: None,
            admin_write_token: None,
            allowed_cidrs: Vec::new(),
            download_proxy: None,
            enforce_no_stone: true,
        }
    }
}

/// Parse an IPv4 CIDR string such as `192.168.193.0/24`.
pub fn parse_ipv4_cidr(raw: &str) -> Result<(Ipv4Addr, u8), String> {
    let (addr, prefix) = raw
        .split_once('/')
        .ok_or_else(|| format!("invalid CIDR (expected a.b.c.d/prefix): {raw}"))?;
    let ip: Ipv4Addr = addr
        .parse()
        .map_err(|_| format!("invalid IPv4 address in CIDR: {raw}"))?;
    let bits: u8 = prefix
        .parse()
        .map_err(|_| format!("invalid prefix length in CIDR: {raw}"))?;
    if bits > 32 {
        return Err(format!("CIDR prefix out of range (0..=32): {raw}"));
    }
    Ok((ip, bits))
}

fn ip_allowed(peer: IpAddr, cidrs: &[(Ipv4Addr, u8)]) -> bool {
    if cidrs.is_empty() || peer.is_loopback() {
        return true;
    }
    let ip = match peer {
        IpAddr::V4(v4) => v4,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4,
            None => return false,
        },
    };
    let ip_bits = u32::from(ip);
    cidrs.iter().any(|&(net, prefix)| {
        if prefix == 0 {
            return true;
        }
        let mask = !0u32 << (32 - prefix);
        (ip_bits & mask) == (u32::from(net) & mask)
    })
}

#[derive(Clone, Debug)]
struct RuntimeConfig {
    allowed_origins: Vec<String>,
    max_body_bytes: usize,
    default_wait_job_ms: u64,
    max_wait_job_ms: u64,
    download_proxy: Option<String>,
    playcover_launchers: HashMap<String, PlayCoverLaunchConfig>,
    enforce_no_stone: bool,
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

const MAX_STATUS_EVENTS: usize = 500;
const SSE_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone, Debug)]
struct StatusEvent {
    seq: u64,
    kind: &'static str,
    ts_ms: u64,
    data: Value,
}

struct EventHubState {
    next_seq: u64,
    buffer: VecDeque<StatusEvent>,
}

struct EventHub {
    state: Mutex<EventHubState>,
    notify: Condvar,
}

enum WaitEvents {
    Events(Vec<StatusEvent>),
    Resync { earliest_seq: u64, latest_seq: u64 },
    Heartbeat,
}

impl EventHub {
    fn new() -> Self {
        Self {
            state: Mutex::new(EventHubState {
                next_seq: 1,
                buffer: VecDeque::new(),
            }),
            notify: Condvar::new(),
        }
    }

    fn publish(&self, kind: &'static str, data: Value) {
        let mut state = self.state.lock().unwrap();
        let seq = state.next_seq;
        state.next_seq += 1;
        state.buffer.push_back(StatusEvent {
            seq,
            kind,
            ts_ms: now_ms(),
            data,
        });
        while state.buffer.len() > MAX_STATUS_EVENTS {
            state.buffer.pop_front();
        }
        drop(state);
        self.notify.notify_all();
    }

    fn wait_after(&self, last_seq: u64, timeout: Duration) -> WaitEvents {
        let state = self.state.lock().unwrap();
        let (state, _) = self
            .notify
            .wait_timeout_while(state, timeout, |s| {
                s.buffer.back().is_none_or(|ev| ev.seq <= last_seq)
            })
            .unwrap();
        let Some(latest) = state.buffer.back() else {
            return WaitEvents::Heartbeat;
        };
        if latest.seq <= last_seq {
            return WaitEvents::Heartbeat;
        }
        if let Some(earliest) = state.buffer.front()
            && last_seq > 0
            && last_seq + 1 < earliest.seq
        {
            return WaitEvents::Resync {
                earliest_seq: earliest.seq,
                latest_seq: latest.seq,
            };
        }
        let events = state
            .buffer
            .iter()
            .filter(|ev| ev.seq > last_seq)
            .cloned()
            .collect();
        WaitEvents::Events(events)
    }

    fn latest_seq(&self) -> u64 {
        self.state
            .lock()
            .unwrap()
            .buffer
            .back()
            .map_or(0, |ev| ev.seq)
    }
}

struct ServerInner {
    engine: Mutex<Engine>,
    config: ServerConfig,
    runtime: Mutex<RuntimeConfig>,
    started_at: Instant,
    sessions: Mutex<HashMap<String, ()>>,
    next_session: AtomicU64,
    loading_state: Mutex<String>,
    daemon_logs: Mutex<VecDeque<Value>>,
    launcher: Arc<dyn GameLauncher>,
    device_ops: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    events: EventHub,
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
        let runtime = RuntimeConfig {
            allowed_origins: config.allowed_origins.clone(),
            max_body_bytes: config.max_body_bytes,
            default_wait_job_ms: config.default_wait_job_ms,
            max_wait_job_ms: config.max_wait_job_ms,
            download_proxy: config.download_proxy.clone(),
            playcover_launchers: config.playcover_launchers.clone(),
            enforce_no_stone: config.enforce_no_stone,
        };
        Self {
            inner: Arc::new(ServerInner {
                engine: Mutex::new(engine),
                config,
                runtime: Mutex::new(runtime),
                started_at: Instant::now(),
                sessions: Mutex::new(HashMap::new()),
                next_session: AtomicU64::new(0),
                loading_state: Mutex::new("ready".into()),
                daemon_logs: Mutex::new(VecDeque::new()),
                launcher,
                device_ops: Mutex::new(HashMap::new()),
                events: EventHub::new(),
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

    /// Append one structured entry to the in-memory daemon log ring buffer.
    pub fn log(&self, level: &str, message: impl Into<String>) {
        let cap = self.inner.config.max_daemon_logs;
        if cap == 0 {
            return;
        }
        let entry = json!({
            "ts_ms": now_ms(),
            "level": level,
            "message": message.into(),
        });
        let mut logs = self.inner.daemon_logs.lock().unwrap();
        while logs.len() >= cap {
            logs.pop_front();
        }
        logs.push_back(entry);
    }

    /// Publish a lightweight control-plane event to SSE subscribers (`/events`).
    pub fn publish_event(&self, kind: &'static str, data: Value) {
        self.inner.events.publish(kind, data);
    }

    /// Reflect a non-ready resource loading state in `maa_get_capabilities`.
    pub fn set_loading_state(&self, state: impl Into<String>) {
        let state = state.into();
        self.log("info", format!("loading_state -> {state}"));
        *self.inner.loading_state.lock().unwrap() = state.clone();
        self.publish_event("server.state", json!({ "loading_state": state }));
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
        let (route, query) = request
            .path
            .split_once('?')
            .unwrap_or((request.path.as_str(), ""));
        if route == "/healthz" {
            return self.handle_healthz(request);
        }
        if route == "/admin" || route == "/admin/" {
            if request.method != "GET" {
                return HttpResponse::text(405, "method not allowed").with_header("Allow", "GET");
            }
            return HttpResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "text/html; charset=utf-8".into())],
                body: include_str!("admin_ui.html").as_bytes().to_vec(),
            };
        }
        if route.starts_with("/admin/") {
            return self.handle_admin(route, query, request);
        }
        if route != "/mcp" {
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

    fn handle_healthz(&self, request: &HttpRequest) -> HttpResponse {
        if request.method != "GET" {
            return HttpResponse::text(405, "method not allowed").with_header("Allow", "GET");
        }
        let loading = self.inner.loading_state.lock().unwrap().clone();
        HttpResponse::json(
            200,
            json!({
                "ok": true,
                "daemon_version": protocol::SERVER_VERSION,
                "loading_state": loading,
            }),
        )
    }

    fn handle_admin(&self, route: &str, query: &str, request: &HttpRequest) -> HttpResponse {
        if !self.origin_allowed(request) {
            return admin_error(403, "FORBIDDEN_ORIGIN", "origin is not allowed");
        }
        if matches!(request.method.as_str(), "POST" | "PATCH" | "DELETE") {
            return self.handle_admin_write(route, request);
        }
        if request.method != "GET" {
            return admin_error(
                405,
                "METHOD_NOT_ALLOWED",
                "only GET, POST, PATCH and DELETE are supported on /admin/*",
            )
            .with_header("Allow", "GET, POST, PATCH, DELETE");
        }
        if let Err(response) = self.authenticate_admin(request) {
            return response;
        }
        let params = parse_query(query);
        match route {
            "/admin/overview" => self.admin_overview(),
            "/admin/devices" => self.admin_devices(),
            "/admin/jobs" => self.admin_list_jobs(&params),
            "/admin/logs/audit" => self.admin_audit_log(&params),
            "/admin/logs/maacore" => self.admin_maacore_log(&params),
            "/admin/logs/daemon" => self.admin_daemon_log(&params),
            "/admin/install" => self.admin_install(),
            "/admin/install/check" => self.admin_install_check(),
            "/admin/config" => self.admin_config(),
            _ => {
                if let Some(rest) = route.strip_prefix("/admin/devices/")
                    && let Some(device_id) = rest.strip_suffix("/screenshot")
                    && !device_id.is_empty()
                    && !device_id.contains('/')
                {
                    return self.admin_device_screenshot(device_id);
                }
                if let Some(rest) = route.strip_prefix("/admin/jobs/") {
                    if let Some(job_id) = rest.strip_suffix("/events") {
                        if !job_id.is_empty() && !job_id.contains('/') {
                            return self.admin_job_events(job_id, &params);
                        }
                    } else if !rest.is_empty() && !rest.contains('/') {
                        return self.admin_get_job(rest);
                    }
                }
                admin_error(404, "NOT_FOUND", "unknown admin endpoint")
            }
        }
    }

    fn authenticate_admin(&self, request: &HttpRequest) -> Result<(), HttpResponse> {
        let token = bearer_token(request);
        if let Some(expected_write) = self.inner.config.admin_write_token.as_deref()
            && token == Some(expected_write)
        {
            return Ok(());
        }
        if let Some(expected) = self.inner.config.admin_token.as_deref() {
            if token == Some(expected) {
                return Ok(());
            }
            return Err(
                admin_error(401, "UNAUTHORIZED", "valid admin bearer token required")
                    .with_header("WWW-Authenticate", "Bearer"),
            );
        }
        if self.inner.config.admin_write_token.is_some() || !self.inner.config.tokens.is_empty() {
            return Err(admin_error(
                401,
                "ADMIN_TOKEN_REQUIRED",
                "admin_token must be configured when tokens are enabled",
            )
            .with_header("WWW-Authenticate", "Bearer"));
        }
        Ok(())
    }

    fn authenticate_admin_write(&self, request: &HttpRequest) -> Result<(), HttpResponse> {
        let token = bearer_token(request);
        if let Some(expected_write) = self.inner.config.admin_write_token.as_deref() {
            if token == Some(expected_write) {
                return Ok(());
            }
            if self
                .inner
                .config
                .admin_token
                .as_deref()
                .is_some_and(|ro| token == Some(ro))
            {
                return Err(admin_error(
                    403,
                    "FORBIDDEN",
                    "read-only admin token cannot perform write actions",
                ));
            }
            return Err(admin_error(
                401,
                "UNAUTHORIZED",
                "valid admin write bearer token required",
            )
            .with_header("WWW-Authenticate", "Bearer"));
        }
        if self.inner.config.admin_token.is_some() || !self.inner.config.tokens.is_empty() {
            return Err(admin_error(
                403,
                "ADMIN_WRITE_TOKEN_REQUIRED",
                "admin_write_token must be configured for mutating admin endpoints",
            ));
        }
        Ok(())
    }

    fn handle_admin_write(&self, route: &str, request: &HttpRequest) -> HttpResponse {
        if let Err(response) = self.authenticate_admin_write(request) {
            return response;
        }
        if request.method == "PATCH" && route == "/admin/config" {
            return self.admin_patch_config(&request.body);
        }
        if request.method == "DELETE"
            && let Some(device_id) = route.strip_prefix("/admin/devices/")
            && !device_id.is_empty()
            && !device_id.contains('/')
        {
            return self.admin_remove_device(device_id);
        }
        if request.method != "POST" {
            return admin_error(405, "METHOD_NOT_ALLOWED", "method not allowed for route");
        }
        if route == "/admin/devices" {
            return self.admin_add_device(&request.body);
        }
        if route == "/admin/install/update" {
            return self.admin_install_update();
        }
        if route == "/admin/restart" {
            self.log("info", "admin requested daemon restart");
            self.publish_event(
                "server.state",
                json!({ "loading_state": "restarting", "source": "admin" }),
            );
            self.publish_event("admin.action", json!({ "action": "restart" }));
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                std::process::exit(0);
            });
            return HttpResponse::json(
                202,
                json!({
                    "status": "restarting",
                    "note": "daemon is exiting to apply updated MaaCore; restart with supervisor/launchd if not auto-managed"
                }),
            );
        }
        if let Some(rest) = route.strip_prefix("/admin/jobs/")
            && let Some(job_id) = rest.strip_suffix("/cancel")
            && !job_id.is_empty()
            && !job_id.contains('/')
        {
            let id = JobId::new(job_id);
            self.log("info", format!("admin cancel job {job_id}"));
            return match self.engine().cancel_job(&id) {
                Ok(status) => {
                    let val = serde_json::to_value(&status).unwrap();
                    self.publish_event("job.updated", val.clone());
                    self.publish_event(
                        "admin.action",
                        json!({ "action": "cancel_job", "job_id": job_id }),
                    );
                    HttpResponse::json(200, val)
                }
                Err(error @ ToolError::JobNotFound(_)) => tool_error_http(404, &error),
                Err(error) => tool_error_http(500, &error),
            };
        }
        if let Some(rest) = route.strip_prefix("/admin/devices/") {
            if let Some(device_id) = rest.strip_suffix("/connect")
                && !device_id.is_empty()
                && !device_id.contains('/')
            {
                let lock = self.device_op_lock(device_id);
                let _guard = lock.lock().unwrap();
                let id = DeviceId::new(device_id);
                if let Some(config) = self.playcover_launcher(device_id) {
                    let _ = self.inner.launcher.focus(&config);
                }
                self.log("info", format!("admin connect device {device_id}"));
                return match self.engine().connect(&id) {
                    Ok(status) => {
                        let val = serde_json::to_value(&status).unwrap();
                        self.publish_event("device.updated", val.clone());
                        self.publish_event(
                            "admin.action",
                            json!({ "action": "connect", "device_id": device_id }),
                        );
                        HttpResponse::json(200, val)
                    }
                    Err(error @ ToolError::DeviceNotFound(_)) => tool_error_http(404, &error),
                    Err(error @ ToolError::DeviceBusy { .. }) => tool_error_http(409, &error),
                    Err(error) => tool_error_http(500, &error),
                };
            }
            if let Some(device_id) = rest.strip_suffix("/disconnect")
                && !device_id.is_empty()
                && !device_id.contains('/')
            {
                let lock = self.device_op_lock(device_id);
                let _guard = lock.lock().unwrap();
                let id = DeviceId::new(device_id);
                self.log("info", format!("admin disconnect device {device_id}"));
                return match self.engine().disconnect(&id) {
                    Ok(status) => {
                        let val = serde_json::to_value(&status).unwrap();
                        self.publish_event("device.updated", val.clone());
                        self.publish_event(
                            "admin.action",
                            json!({ "action": "disconnect", "device_id": device_id }),
                        );
                        HttpResponse::json(200, val)
                    }
                    Err(error @ ToolError::DeviceNotFound(_)) => tool_error_http(404, &error),
                    Err(error @ ToolError::DeviceBusy { .. }) => tool_error_http(409, &error),
                    Err(error) => tool_error_http(500, &error),
                };
            }
            if let Some(device_id) = rest.strip_suffix("/start-game")
                && !device_id.is_empty()
                && !device_id.contains('/')
            {
                let lock = self.device_op_lock(device_id);
                let _guard = lock.lock().unwrap();
                self.log("info", format!("admin start-game device {device_id}"));
                let mut args = Map::new();
                args.insert("device_id".into(), json!(device_id));
                return match self.start_game(&args) {
                    Ok(val) => {
                        let is_err = val.get("isError").and_then(Value::as_bool).unwrap_or(false);
                        let text = val
                            .pointer("/content/0/text")
                            .and_then(Value::as_str)
                            .unwrap_or("{}");
                        let parsed = serde_json::from_str::<Value>(text).unwrap_or(json!({}));
                        if is_err {
                            HttpResponse::json(409, json!({"error": parsed}))
                        } else {
                            HttpResponse::json(200, parsed)
                        }
                    }
                    Err(failure) => admin_error(400, "INVALID_PARAMS", &failure.message),
                };
            }
            if let Some(device_id) = rest.strip_suffix("/click")
                && !device_id.is_empty()
                && !device_id.contains('/')
            {
                return self.admin_device_click(device_id, &request.body);
            }
        }
        admin_error(404, "NOT_FOUND", "unknown admin write endpoint")
    }

    fn playcover_launcher(&self, device_id: &str) -> Option<PlayCoverLaunchConfig> {
        self.inner
            .runtime
            .lock()
            .unwrap()
            .playcover_launchers
            .get(device_id)
            .cloned()
    }

    fn admin_add_device(&self, body: &[u8]) -> HttpResponse {
        let Ok(value) = serde_json::from_slice::<Value>(body) else {
            return admin_error(400, "INVALID_PARAMS", "body must be valid JSON");
        };
        let Some(device_id) = value
            .get("device_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return admin_error(400, "INVALID_PARAMS", "device_id is required");
        };
        let address = value
            .get("address")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let bundle_id = value
            .get("bundle_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let id = DeviceId::new(device_id);
        let status = match self.engine().add_device(&id, address) {
            Ok(status) => status,
            Err(error @ ToolError::InvalidParams(_)) => return tool_error_http(400, &error),
            Err(error) => return tool_error_http(500, &error),
        };
        if let Some(addr) = address {
            let bundle = bundle_id.unwrap_or("com.hypergryph.arknights");
            self.inner
                .runtime
                .lock()
                .unwrap()
                .playcover_launchers
                .insert(
                    device_id.to_owned(),
                    PlayCoverLaunchConfig::new(bundle, addr),
                );
        }
        self.log("info", format!("admin added device {device_id}"));
        let val = serde_json::to_value(&status).unwrap();
        self.publish_event("device.updated", val.clone());
        self.publish_event(
            "admin.action",
            json!({ "action": "add_device", "device_id": device_id }),
        );
        HttpResponse::json(201, val)
    }

    fn admin_remove_device(&self, device_id: &str) -> HttpResponse {
        let id = DeviceId::new(device_id);
        match self.engine().remove_device(&id) {
            Ok(()) => {
                self.inner
                    .runtime
                    .lock()
                    .unwrap()
                    .playcover_launchers
                    .remove(device_id);
                self.log("info", format!("admin removed device {device_id}"));
                let val = json!({ "device_id": device_id, "removed": true });
                self.publish_event("device.updated", val.clone());
                self.publish_event(
                    "admin.action",
                    json!({ "action": "remove_device", "device_id": device_id }),
                );
                HttpResponse::json(200, val)
            }
            Err(error @ ToolError::DeviceNotFound(_)) => tool_error_http(404, &error),
            Err(error @ ToolError::DeviceBusy { .. }) => tool_error_http(409, &error),
            Err(error) => tool_error_http(500, &error),
        }
    }

    fn admin_device_click(&self, device_id: &str, body: &[u8]) -> HttpResponse {
        let Ok(value) = serde_json::from_slice::<Value>(body) else {
            return admin_error(400, "INVALID_PARAMS", "body must be valid JSON");
        };
        let (Some(nx), Some(ny)) = (
            value.get("nx").and_then(Value::as_f64),
            value.get("ny").and_then(Value::as_f64),
        ) else {
            return admin_error(400, "INVALID_PARAMS", "body must include numeric nx and ny");
        };
        let id = DeviceId::new(device_id);
        let status = match self.engine().device_status(&id) {
            Ok(status) => status,
            Err(error @ ToolError::DeviceNotFound(_)) => return tool_error_http(404, &error),
            Err(error) => return tool_error_http(500, &error),
        };
        if let Some(job_id) = status.active_job {
            return tool_error_http(
                409,
                &ToolError::DeviceBusy {
                    device_id: id,
                    job_id,
                },
            );
        }
        let Some(config) = self.playcover_launcher(device_id) else {
            return admin_error(
                409,
                "CLICK_UNSUPPORTED",
                "PlayCover launcher is not configured for this device",
            );
        };
        let _ = self.inner.launcher.focus(&config);
        match click_normalized(&config.address, nx, ny, Duration::from_secs(3)) {
            Ok((x, y, width, height)) => {
                self.log(
                    "info",
                    format!("admin click {device_id} ({x},{y}) on {width}x{height}"),
                );
                let val = json!({
                    "device_id": device_id,
                    "x": x,
                    "y": y,
                    "width": width,
                    "height": height,
                });
                self.publish_event(
                    "admin.action",
                    json!({ "action": "click", "device_id": device_id, "x": x, "y": y }),
                );
                HttpResponse::json(200, val)
            }
            Err(message) => admin_error(500, "CLICK_FAILED", &message),
        }
    }

    fn admin_install_check(&self) -> HttpResponse {
        let Some(root) = &self.inner.config.install_root else {
            return admin_error(
                409,
                "INSTALL_UNCONFIGURED",
                "install_root is not configured",
            );
        };
        let paths = InstallPaths::new(root.clone());
        let current = paths.read_record().ok().map(|r| r.version);
        let url = manifest_url(DEFAULT_MANIFEST_BASE, DEFAULT_CHANNEL);
        let proxy = self.inner.runtime.lock().unwrap().download_proxy.clone();
        let client = match UreqClient::with_proxy(proxy.as_deref()) {
            Ok(client) => client,
            Err(error) => return admin_error(400, "INVALID_PROXY", &error),
        };
        let bytes = match client.get(&url) {
            Ok(bytes) => bytes,
            Err(error) => {
                return admin_error(502, "MANIFEST_FETCH_FAILED", &error);
            }
        };
        let manifest = match parse_manifest(&bytes) {
            Ok(manifest) => manifest,
            Err(error) => {
                return admin_error(502, "MANIFEST_PARSE_FAILED", &error);
            }
        };
        let latest = manifest.version.clone();
        let asset_name = manifest.asset_for_platform().map(|a| a.name.clone());
        let update_available = current.as_deref() != Some(latest.as_str());
        HttpResponse::json(
            200,
            json!({
                "channel": DEFAULT_CHANNEL,
                "current_version": current,
                "latest_version": latest,
                "update_available": update_available,
                "asset_name": asset_name,
            }),
        )
    }

    fn admin_install_update(&self) -> HttpResponse {
        let Some(root) = &self.inner.config.install_root else {
            return admin_error(
                409,
                "INSTALL_UNCONFIGURED",
                "install_root is not configured",
            );
        };
        let paths = InstallPaths::new(root.clone());
        let url = manifest_url(DEFAULT_MANIFEST_BASE, DEFAULT_CHANNEL);
        let proxy = self.inner.runtime.lock().unwrap().download_proxy.clone();
        let client = match UreqClient::with_proxy(proxy.as_deref()) {
            Ok(client) => client,
            Err(error) => return admin_error(400, "INVALID_PROXY", &error),
        };
        let bytes = match client.get(&url) {
            Ok(bytes) => bytes,
            Err(error) => {
                return admin_error(502, "MANIFEST_FETCH_FAILED", &error);
            }
        };
        let manifest = match parse_manifest(&bytes) {
            Ok(manifest) => manifest,
            Err(error) => {
                return admin_error(502, "MANIFEST_PARSE_FAILED", &error);
            }
        };
        match install_manifest(&paths, &client, &manifest, DEFAULT_CHANNEL, true) {
            Ok(record) => {
                self.log(
                    "info",
                    format!("admin updated MaaCore to {}", record.version),
                );
                HttpResponse::json(
                    200,
                    json!({
                        "installed_version": record.version,
                        "restart_required": true,
                    }),
                )
            }
            Err(error) => admin_error(500, "INSTALL_UPDATE_FAILED", &error),
        }
    }

    fn admin_patch_config(&self, body: &[u8]) -> HttpResponse {
        let Ok(value) = serde_json::from_slice::<Value>(body) else {
            return admin_error(400, "INVALID_PARAMS", "body must be valid JSON");
        };
        let Some(object) = value.as_object() else {
            return admin_error(400, "INVALID_PARAMS", "body must be a JSON object");
        };
        let mut runtime = self.inner.runtime.lock().unwrap();
        let mut updated = runtime.clone();
        for (key, val) in object {
            match key.as_str() {
                "default_wait_job_ms" => match val.as_u64() {
                    Some(n) if n > 0 => updated.default_wait_job_ms = n,
                    _ => {
                        return admin_error(
                            400,
                            "INVALID_PARAMS",
                            "default_wait_job_ms must be a positive integer",
                        );
                    }
                },
                "max_wait_job_ms" => match val.as_u64() {
                    Some(n) if n > 0 => updated.max_wait_job_ms = n,
                    _ => {
                        return admin_error(
                            400,
                            "INVALID_PARAMS",
                            "max_wait_job_ms must be a positive integer",
                        );
                    }
                },
                "max_body_bytes" => match val.as_u64() {
                    Some(n) if (1024..=16 * 1024 * 1024).contains(&n) => {
                        updated.max_body_bytes = n as usize;
                    }
                    _ => {
                        return admin_error(
                            400,
                            "INVALID_PARAMS",
                            "max_body_bytes must be between 1024 and 16777216",
                        );
                    }
                },
                "allowed_origins" => match val.as_array() {
                    Some(items) => {
                        let mut origins = Vec::with_capacity(items.len());
                        for item in items {
                            let Some(s) = item.as_str() else {
                                return admin_error(
                                    400,
                                    "INVALID_PARAMS",
                                    "allowed_origins entries must be strings",
                                );
                            };
                            origins.push(s.to_owned());
                        }
                        updated.allowed_origins = origins;
                    }
                    None => {
                        return admin_error(
                            400,
                            "INVALID_PARAMS",
                            "allowed_origins must be an array of strings",
                        );
                    }
                },
                "download_proxy" => match val {
                    Value::Null => updated.download_proxy = None,
                    Value::String(s) => {
                        let trimmed = s.trim();
                        if trimmed.is_empty() {
                            updated.download_proxy = None;
                        } else {
                            if let Err(err) = UreqClient::with_proxy(Some(trimmed)) {
                                return admin_error(400, "INVALID_PARAMS", &err);
                            }
                            updated.download_proxy = Some(trimmed.to_owned());
                        }
                    }
                    _ => {
                        return admin_error(
                            400,
                            "INVALID_PARAMS",
                            "download_proxy must be a string or null",
                        );
                    }
                },
                "enforce_no_stone" => match val.as_bool() {
                    Some(enabled) => updated.enforce_no_stone = enabled,
                    None => {
                        return admin_error(
                            400,
                            "INVALID_PARAMS",
                            "enforce_no_stone must be a boolean",
                        );
                    }
                },
                other => {
                    return admin_error(
                        400,
                        "FIELD_NOT_HOT_RELOADABLE",
                        &format!("field {other} cannot be modified via PATCH /admin/config"),
                    );
                }
            }
        }
        if updated.default_wait_job_ms > updated.max_wait_job_ms {
            return admin_error(
                400,
                "INVALID_PARAMS",
                "default_wait_job_ms cannot exceed max_wait_job_ms",
            );
        }
        *runtime = updated;
        let snapshot = runtime.clone();
        drop(runtime);
        self.log("info", "admin updated hot-reloadable config");
        HttpResponse::json(
            200,
            json!({
                "allowed_origins": snapshot.allowed_origins,
                "max_body_bytes": snapshot.max_body_bytes,
                "default_wait_job_ms": snapshot.default_wait_job_ms,
                "max_wait_job_ms": snapshot.max_wait_job_ms,
            }),
        )
    }

    fn admin_overview(&self) -> HttpResponse {
        let loading = self.inner.loading_state.lock().unwrap().clone();
        let engine = self.engine();
        let devices = engine.devices();
        let jobs = engine.list_jobs();
        let mut device_counts: HashMap<String, usize> = HashMap::new();
        for device in &devices {
            let key = serde_json::to_value(device.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "unknown".into());
            *device_counts.entry(key).or_insert(0) += 1;
        }
        let mut job_counts: HashMap<String, usize> = HashMap::new();
        for job in &jobs {
            let key = serde_json::to_value(job.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "unknown".into());
            *job_counts.entry(key).or_insert(0) += 1;
        }
        let capabilities = if loading == "ready" {
            let caps = engine.capabilities();
            json!({
                "core_version": caps.core_version,
                "resource_version": caps.resource_version,
                "task_types": caps.task_types,
            })
        } else {
            json!({
                "core_version": Value::Null,
                "resource_version": Value::Null,
                "task_types": [],
            })
        };
        HttpResponse::json(
            200,
            json!({
                "daemon_version": protocol::SERVER_VERSION,
                "uptime_ms": self.inner.started_at.elapsed().as_millis() as u64,
                "loading_state": loading,
                "capabilities": capabilities,
                "guards": {
                    "enforce_no_stone": self.inner.runtime.lock().unwrap().enforce_no_stone,
                },
                "device_total": devices.len(),
                "device_counts": device_counts,
                "job_total": jobs.len(),
                "job_counts": job_counts,
            }),
        )
    }

    fn admin_devices(&self) -> HttpResponse {
        let loading = self.inner.loading_state.lock().unwrap().clone();
        let devices = self.engine().devices();
        let items: Vec<Value> = devices
            .into_iter()
            .map(|status| {
                let mut value = if loading != "ready" {
                    json!({"device_id": status.device_id, "state": "loading"})
                } else {
                    serde_json::to_value(&status).unwrap()
                };
                if let Some(launch) = self.playcover_launcher(status.device_id.as_str()) {
                    value["playtools_address"] = json!(launch.address);
                    value["playtools_reachable"] =
                        json!(is_open(&launch.address, launch.probe_timeout));
                }
                value
            })
            .collect();
        HttpResponse::json(200, json!({"loading_state": loading, "devices": items}))
    }

    /// Best-effort auto-connect for every configured PlayCover device whose
    /// PlayTools TCP port is already reachable. Does not steal window focus.
    pub fn auto_connect_reachable(&self) {
        let devices: Vec<String> = self
            .inner
            .runtime
            .lock()
            .unwrap()
            .playcover_launchers
            .keys()
            .cloned()
            .collect();
        for device_id in devices {
            self.maybe_auto_connect(&device_id);
        }
    }

    fn maybe_auto_connect(&self, device_id: &str) {
        let lock = self.device_op_lock(device_id);
        let _guard = lock.lock().unwrap();
        self.maybe_auto_connect_locked(device_id);
    }

    fn maybe_auto_connect_locked(&self, device_id: &str) {
        let Some(config) = self.playcover_launcher(device_id) else {
            return;
        };
        let id = DeviceId::new(device_id);
        let Ok(status) = self.engine().device_status(&id) else {
            return;
        };
        if !matches!(
            status.state,
            DeviceState::Idle | DeviceState::Disconnected | DeviceState::Reconnecting
        ) {
            return;
        }
        if !is_open(&config.address, config.probe_timeout) {
            return;
        }
        match self.engine().connect(&id) {
            Ok(_) => self.log("info", format!("auto-connected device {device_id}")),
            Err(error) => self.log(
                "warn",
                format!("auto-connect failed for {device_id}: {error}"),
            ),
        }
    }

    fn admin_device_screenshot(&self, device_id: &str) -> HttpResponse {
        let device_lock = self.device_op_lock(device_id);
        let _guard = device_lock.lock().unwrap();
        self.maybe_auto_connect_locked(device_id);
        let device = DeviceId::new(device_id);
        match self.engine().screenshot(&device) {
            Ok(bytes) => HttpResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "image/png".into())],
                body: bytes,
            },
            Err(error @ ToolError::DeviceNotFound(_)) => tool_error_http(404, &error),
            Err(error @ ToolError::DeviceBusy { .. }) => tool_error_http(409, &error),
            Err(error @ ToolError::NotConnected(_)) => tool_error_http(409, &error),
            Err(error) => tool_error_http(500, &error),
        }
    }

    fn admin_maacore_log(&self, params: &HashMap<String, String>) -> HttpResponse {
        const MAX_TAIL_BYTES: u64 = 256 * 1024;
        let lines_limit = match parse_bounded_usize(params, "lines", 200, 1, 1000) {
            Ok(lines) => lines,
            Err(message) => return admin_error(400, "INVALID_PARAMS", &message),
        };
        let Some(path) = &self.inner.config.maacore_log else {
            return HttpResponse::json(
                200,
                json!({
                    "configured": false,
                    "exists": false,
                    "lines": [],
                    "truncated": false,
                }),
            );
        };
        if !path.exists() {
            return HttpResponse::json(
                200,
                json!({
                    "configured": true,
                    "exists": false,
                    "lines": [],
                    "truncated": false,
                }),
            );
        }
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(error) => {
                return admin_error(500, "MAACORE_LOG_READ_FAILED", &error.to_string());
            }
        };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let truncated = len > MAX_TAIL_BYTES;
        if truncated && let Err(error) = file.seek(SeekFrom::Start(len - MAX_TAIL_BYTES)) {
            return admin_error(500, "MAACORE_LOG_READ_FAILED", &error.to_string());
        }
        let mut buf = Vec::new();
        if let Err(error) = file.read_to_end(&mut buf) {
            return admin_error(500, "MAACORE_LOG_READ_FAILED", &error.to_string());
        }
        let text = String::from_utf8_lossy(&buf);
        let mut all_lines: Vec<String> = text.lines().map(redact_home).collect();
        if truncated && !all_lines.is_empty() {
            // Drop likely partial leading line after seeking to the tail byte window.
            all_lines.remove(0);
        }
        let start = all_lines.len().saturating_sub(lines_limit);
        let tail = all_lines.split_off(start);
        HttpResponse::json(
            200,
            json!({
                "configured": true,
                "exists": true,
                "lines": tail,
                "truncated": truncated,
            }),
        )
    }

    fn admin_daemon_log(&self, params: &HashMap<String, String>) -> HttpResponse {
        let limit = match parse_bounded_usize(params, "limit", 100, 1, 500) {
            Ok(limit) => limit,
            Err(message) => return admin_error(400, "INVALID_PARAMS", &message),
        };
        let logs = self.inner.daemon_logs.lock().unwrap();
        let total = logs.len();
        let entries: Vec<Value> = logs.iter().rev().take(limit).cloned().collect();
        HttpResponse::json(
            200,
            json!({
                "entries": entries,
                "total": total,
                "limit": limit,
            }),
        )
    }

    fn admin_install(&self) -> HttpResponse {
        let Some(root) = &self.inner.config.install_root else {
            return HttpResponse::json(
                200,
                json!({
                    "configured": false,
                    "installed": false,
                    "record": Value::Null,
                    "resource_version": Value::Null,
                }),
            );
        };
        let paths = InstallPaths::new(root);
        match paths.read_record() {
            Ok(record) => {
                let resource_version = crate::installer::read_resource_version(
                    &paths.version_resource_dir(&record.version),
                );
                HttpResponse::json(
                    200,
                    json!({
                        "configured": true,
                        "installed": true,
                        "record": record,
                        "resource_version": resource_version,
                    }),
                )
            }
            Err(_) => HttpResponse::json(
                200,
                json!({
                    "configured": true,
                    "installed": false,
                    "record": Value::Null,
                    "resource_version": Value::Null,
                }),
            ),
        }
    }

    fn admin_list_jobs(&self, params: &HashMap<String, String>) -> HttpResponse {
        let limit = match parse_bounded_usize(params, "limit", 50, 1, 200) {
            Ok(limit) => limit,
            Err(message) => return admin_error(400, "INVALID_PARAMS", &message),
        };
        let state_filter = match params.get("state") {
            None => None,
            Some(raw) => match parse_job_state(raw) {
                Some(state) => Some(state),
                None => {
                    return admin_error(
                        400,
                        "INVALID_PARAMS",
                        &format!("unknown job state filter: {raw}"),
                    );
                }
            },
        };
        let device_filter = params.get("device_id").map(String::as_str);
        let filtered: Vec<_> = self
            .engine()
            .list_jobs()
            .into_iter()
            .filter(|job| state_filter.is_none_or(|state| job.state == state))
            .filter(|job| device_filter.is_none_or(|id| job.device_id.as_str() == id))
            .collect();
        let total = filtered.len();
        let jobs: Vec<_> = filtered.into_iter().take(limit).collect();
        HttpResponse::json(200, json!({"jobs": jobs, "total": total}))
    }

    fn admin_get_job(&self, job_id: &str) -> HttpResponse {
        let id = JobId::new(job_id);
        match self.engine().get_job(&id) {
            Ok(status) => HttpResponse::json(200, serde_json::to_value(status).unwrap()),
            Err(error) => tool_error_http(404, &error),
        }
    }

    fn admin_job_events(&self, job_id: &str, params: &HashMap<String, String>) -> HttpResponse {
        let cursor = match parse_optional_u64(params, "cursor", 0) {
            Ok(cursor) => cursor,
            Err(message) => return admin_error(400, "INVALID_PARAMS", &message),
        };
        let limit = match parse_bounded_usize(params, "limit", 100, 1, MAX_EVENTS_PER_PAGE) {
            Ok(limit) => limit,
            Err(message) => return admin_error(400, "INVALID_PARAMS", &message),
        };
        let kind_filter = params.get("kind").map(String::as_str);
        let id = JobId::new(job_id);
        match self.engine().events(&id, cursor, limit) {
            Ok(page) => {
                let next_cursor = page.next_cursor;
                let events: Vec<_> = match kind_filter {
                    Some(kind) => page
                        .events
                        .into_iter()
                        .filter(|event| event.kind == kind)
                        .collect(),
                    None => page.events,
                };
                HttpResponse::json(
                    200,
                    json!({
                        "job_id": job_id,
                        "cursor": cursor,
                        "next_cursor": next_cursor,
                        "events": events,
                    }),
                )
            }
            Err(error @ ToolError::JobNotFound(_)) => tool_error_http(404, &error),
            Err(error) => tool_error_http(400, &error),
        }
    }

    fn admin_audit_log(&self, params: &HashMap<String, String>) -> HttpResponse {
        let limit = match parse_bounded_usize(params, "limit", 100, 1, 500) {
            Ok(limit) => limit,
            Err(message) => return admin_error(400, "INVALID_PARAMS", &message),
        };
        let offset = match parse_optional_u64(params, "offset", 0) {
            Ok(offset) => offset as usize,
            Err(message) => return admin_error(400, "INVALID_PARAMS", &message),
        };
        let Some(path) = &self.inner.config.audit_log else {
            return HttpResponse::json(
                200,
                json!({
                    "configured": false,
                    "entries": [],
                    "total": 0,
                    "offset": offset,
                    "limit": limit,
                }),
            );
        };
        if !path.exists() {
            return HttpResponse::json(
                200,
                json!({
                    "configured": true,
                    "entries": [],
                    "total": 0,
                    "offset": offset,
                    "limit": limit,
                }),
            );
        }
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) => {
                return admin_error(500, "AUDIT_LOG_READ_FAILED", &error.to_string());
            }
        };
        let lines: Vec<&str> = content
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        let total = lines.len();
        let entries: Vec<Value> = lines
            .into_iter()
            .rev()
            .skip(offset)
            .take(limit)
            .map(|line| {
                serde_json::from_str::<Value>(line).unwrap_or_else(|_| json!({"raw": line}))
            })
            .collect();
        HttpResponse::json(
            200,
            json!({
                "configured": true,
                "entries": entries,
                "total": total,
                "offset": offset,
                "limit": limit,
            }),
        )
    }

    fn admin_config(&self) -> HttpResponse {
        let cfg = &self.inner.config;
        let rt = self.inner.runtime.lock().unwrap().clone();
        let read_only_tokens = cfg.tokens.iter().filter(|t| t.read_only).count();
        let write_tokens = cfg.tokens.len().saturating_sub(read_only_tokens);
        let playcover_devices: Vec<Value> = rt
            .playcover_launchers
            .iter()
            .map(|(device_id, launch)| {
                json!({
                    "device_id": device_id,
                    "bundle_id": launch.bundle_id,
                    "address": launch.address,
                    "launch_timeout_ms": launch.launch_timeout.as_millis() as u64,
                })
            })
            .collect();
        HttpResponse::json(
            200,
            json!({
                "restart_required": {
                    "auth": {
                        "mcp_tokens_configured": !cfg.tokens.is_empty(),
                        "mcp_write_token_count": write_tokens,
                        "mcp_readonly_token_count": read_only_tokens,
                        "admin_token_configured": cfg.admin_token.is_some(),
                        "admin_write_token_configured": cfg.admin_write_token.is_some(),
                    },
                    "audit_log_configured": cfg.audit_log.is_some(),
                    "maacore_log_configured": cfg.maacore_log.is_some(),
                    "install_root_configured": cfg.install_root.is_some(),
                },
                "hot_reloadable": {
                    "allowed_origins": rt.allowed_origins,
                    "max_body_bytes": rt.max_body_bytes,
                    "default_wait_job_ms": rt.default_wait_job_ms,
                    "max_wait_job_ms": rt.max_wait_job_ms,
                    "download_proxy": rt.download_proxy,
                    "playcover_launchers": playcover_devices,
                    "enforce_no_stone": rt.enforce_no_stone,
                },
            }),
        )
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
        let max_body = self.inner.runtime.lock().unwrap().max_body_bytes;
        if request.body.len() > max_body {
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
                if let Some(config) = self.playcover_launcher(device.as_str()) {
                    let _ = self.inner.launcher.focus(&config);
                }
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
                let rt = self.inner.runtime.lock().unwrap();
                let timeout_ms = optional_u64(args, "timeout_ms")?
                    .unwrap_or(rt.default_wait_job_ms)
                    .min(rt.max_wait_job_ms);
                drop(rt);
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
                let device_id = require_str(args, "device_id")?;
                self.maybe_auto_connect_locked(device_id);
                let device = DeviceId::new(device_id);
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
        let Some(config) = self.playcover_launcher(device.as_str()) else {
            return Ok(named_failure_result(
                "START_FAILED",
                "no PlayCover launcher is configured for this device",
            ));
        };
        if status.state == DeviceState::Ready || is_open(&config.address, config.probe_timeout) {
            let _ = self.inner.launcher.focus(&config);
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
                let _ = self.inner.launcher.focus(&config);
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
        let device_id = require_str(args, "device_id")?;
        self.maybe_auto_connect_locked(device_id);
        let device = DeviceId::new(device_id);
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
        let result = self.engine().submit(&device, tasks, idempotency_key);
        if let Ok(ref submitted) = result
            && let Ok(val) = serde_json::to_value(submitted)
        {
            self.publish_event("job.updated", val);
        }
        tool_result(result)
    }

    /// Stone-consumption guard applied before a job reaches the engine.
    ///
    /// When `enforce_no_stone` is enabled (the default), both `Fight` and
    /// `Copilot`-family tasks get `stone` forced to integer `0` and any
    /// non-zero `stone` is rejected instead of silently rewritten.
    fn apply_task_guards(&self, mut tasks: Vec<TaskSpec>) -> Result<Vec<TaskSpec>, ToolError> {
        let enforce_no_stone = self.inner.runtime.lock().unwrap().enforce_no_stone;
        if !enforce_no_stone {
            self.log(
                "warn",
                "stone lock is disabled (enforce_no_stone=false); allowing job through",
            );
            return Ok(tasks);
        }
        for task in &mut tasks {
            let is_stone_task = task.task_type == "Fight"
                || task.task_type.to_ascii_lowercase().contains("copilot");
            if !is_stone_task {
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
                        return Err(ToolError::InvalidParams(format!(
                            "{} stone must be 0; stone lock is enabled (enforce_no_stone=true)",
                            task.task_type
                        )));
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
        if let Some(host) = request.header("host") {
            let origin_host = origin
                .strip_prefix("http://")
                .or_else(|| origin.strip_prefix("https://"))
                .unwrap_or(origin);
            if origin_host.eq_ignore_ascii_case(host) {
                return true;
            }
        }
        self.inner
            .runtime
            .lock()
            .unwrap()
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

fn admin_error(status: u16, code: &str, message: &str) -> HttpResponse {
    HttpResponse::json(status, json!({"error": {"code": code, "message": message}}))
}

fn tool_error_http(status: u16, error: &ToolError) -> HttpResponse {
    HttpResponse::json(status, json!({"error": error.to_json()}))
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if !key.is_empty() {
            map.insert(percent_decode(key), percent_decode(value));
        }
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
                    out.push(((h << 4) | l) as u8);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_optional_u64(
    params: &HashMap<String, String>,
    key: &str,
    default: u64,
) -> Result<u64, String> {
    match params.get(key) {
        None => Ok(default),
        Some(raw) => raw
            .parse::<u64>()
            .map_err(|_| format!("{key} must be a non-negative integer")),
    }
}

fn parse_bounded_usize(
    params: &HashMap<String, String>,
    key: &str,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize, String> {
    let value = parse_optional_u64(params, key, default as u64)? as usize;
    if value < min || value > max {
        return Err(format!("{key} must be between {min} and {max}"));
    }
    Ok(value)
}

fn parse_job_state(raw: &str) -> Option<JobState> {
    match raw {
        "queued" => Some(JobState::Queued),
        "running" => Some(JobState::Running),
        "succeeded" => Some(JobState::Succeeded),
        "failed" => Some(JobState::Failed),
        "cancelled" => Some(JobState::Cancelled),
        "unknown" => Some(JobState::Unknown),
        _ => None,
    }
}

fn redact_home(line: &str) -> String {
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return line.replace(&home, "$HOME");
    }
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.is_empty()
    {
        return line.replace(&profile, "$HOME");
    }
    line.to_owned()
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
    if !server.inner.config.allowed_cidrs.is_empty() {
        let allowed = stream
            .peer_addr()
            .is_ok_and(|addr| ip_allowed(addr.ip(), &server.inner.config.allowed_cidrs));
        if !allowed {
            let response = admin_error(403, "FORBIDDEN", "client IP is not in allowed_cidrs");
            write_response(&mut stream, &response)?;
            return Ok(());
        }
    }
    let request = match read_request(&mut stream) {
        Ok(request) => request,
        Err(error) => {
            let response = HttpResponse::text(400, &format!("bad request: {error}"));
            write_response(&mut stream, &response)?;
            return Ok(());
        }
    };
    let (route, query) = request
        .path
        .split_once('?')
        .unwrap_or((request.path.as_str(), ""));
    if matches!(route, "/events" | "/admin/events") {
        return handle_sse_stream(&mut stream, server, query, &request);
    }
    let response = server.handle(&request);
    write_response(&mut stream, &response)
}

fn handle_sse_stream(
    stream: &mut TcpStream,
    server: &Server,
    query: &str,
    request: &HttpRequest,
) -> io::Result<()> {
    if !server.origin_allowed(request) {
        let response = admin_error(403, "FORBIDDEN_ORIGIN", "origin is not allowed");
        return write_response(stream, &response);
    }
    if request.method != "GET" {
        let response = admin_error(
            405,
            "METHOD_NOT_ALLOWED",
            "only GET is supported on /events",
        )
        .with_header("Allow", "GET");
        return write_response(stream, &response);
    }
    if let Err(response) = server.authenticate_admin(request) {
        return write_response(stream, &response);
    }

    let params = parse_query(query);
    let mut last_seq = request
        .header("last-event-id")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .or_else(|| {
            params
                .get("since")
                .and_then(|v| v.trim().parse::<u64>().ok())
        })
        .unwrap_or_else(|| server.inner.events.latest_seq());

    let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\nX-Accel-Buffering: no\r\n\r\n";
    stream.write_all(header.as_bytes())?;
    let loading = server.inner.loading_state.lock().unwrap().clone();
    let hello = json!({
        "loading_state": loading,
        "latest_seq": server.inner.events.latest_seq(),
        "ts_ms": now_ms(),
    });
    write_sse_frame(stream, Some(last_seq), "connected", &hello)?;

    loop {
        match server
            .inner
            .events
            .wait_after(last_seq, SSE_HEARTBEAT_INTERVAL)
        {
            WaitEvents::Events(events) => {
                for ev in events {
                    last_seq = ev.seq;
                    let payload = json!({
                        "seq": ev.seq,
                        "ts_ms": ev.ts_ms,
                        "data": ev.data,
                    });
                    write_sse_frame(stream, Some(ev.seq), ev.kind, &payload)?;
                }
            }
            WaitEvents::Resync {
                earliest_seq,
                latest_seq,
            } => {
                last_seq = latest_seq;
                write_sse_frame(
                    stream,
                    Some(latest_seq),
                    "resync",
                    &json!({ "earliest_seq": earliest_seq, "latest_seq": latest_seq }),
                )?;
            }
            WaitEvents::Heartbeat => {
                stream.write_all(b": ping\n\n")?;
                stream.flush()?;
            }
        }
    }
}

fn write_sse_frame(
    stream: &mut TcpStream,
    id: Option<u64>,
    event: &str,
    data: &Value,
) -> io::Result<()> {
    let mut frame = String::new();
    if let Some(seq) = id {
        frame.push_str(&format!("id: {seq}\n"));
    }
    frame.push_str(&format!("event: {event}\ndata: {data}\n\n"));
    stream.write_all(frame.as_bytes())?;
    stream.flush()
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
    let path = target.to_string();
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
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        500 => "Internal Server Error",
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
