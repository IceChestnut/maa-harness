use maa_mcp::tool::{Engine, FakeBackend};
use maa_mcp::{
    AccessToken, HttpRequest, HttpResponse, PlayCoverLaunchConfig, Server, ServerConfig, serve,
};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn make_server(config: ServerConfig) -> Server {
    let engine = Engine::new(Arc::new(FakeBackend::new(&["emu-1"]))).unwrap();
    Server::new(engine, config)
}

fn req(server: &Server, method: &str, path: &str, extra: &[(&str, &str)]) -> HttpResponse {
    server.handle(&HttpRequest {
        method: method.into(),
        path: path.into(),
        headers: extra
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        body: Vec::new(),
    })
}

fn post_mcp(server: &Server, body: Value, extra: &[(&str, &str)]) -> HttpResponse {
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    for (k, v) in extra {
        headers.push(((*k).to_owned(), (*v).to_owned()));
    }
    server.handle(&HttpRequest {
        method: "POST".into(),
        path: "/mcp".into(),
        headers,
        body: body.to_string().into_bytes(),
    })
}

fn body_json(response: &HttpResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap()
}

fn mcp_initialize(server: &Server) -> String {
    let response = post_mcp(
        server,
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        &[],
    );
    assert_eq!(response.status, 200);
    response
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("Mcp-Session-Id"))
        .map(|(_, v)| v.clone())
        .unwrap()
}

fn mcp_call(server: &Server, session: &str, name: &str, arguments: Value) -> Value {
    let response = post_mcp(
        server,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }),
        &[
            ("Mcp-Session-Id", session),
            ("MCP-Protocol-Version", "2025-03-26"),
        ],
    );
    assert_eq!(response.status, 200);
    body_json(&response)
}

fn temp_audit_path(tag: &str) -> std::path::PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "maa-mcp-admin-{tag}-{}-{nonce}.jsonl",
        std::process::id()
    ))
}

#[test]
fn healthz_is_unauthenticated_and_get_only() {
    let server = make_server(ServerConfig {
        tokens: vec![AccessToken::new("mcp-secret", false)],
        admin_token: Some("admin-secret".into()),
        ..ServerConfig::default()
    });
    server.set_loading_state("loading");

    let ok = req(&server, "GET", "/healthz", &[]);
    assert_eq!(ok.status, 200);
    let body = body_json(&ok);
    assert_eq!(body["ok"], true);
    assert_eq!(body["loading_state"], "loading");

    let method = req(&server, "POST", "/healthz", &[]);
    assert_eq!(method.status, 405);
}

#[test]
fn admin_auth_matrix_isolates_admin_plane() {
    let mcp_only = make_server(ServerConfig {
        tokens: vec![AccessToken::new("mcp-secret", false)],
        ..ServerConfig::default()
    });
    assert_eq!(req(&mcp_only, "GET", "/admin/overview", &[]).status, 401);
    assert_eq!(
        req(
            &mcp_only,
            "GET",
            "/admin/overview",
            &[("Authorization", "Bearer mcp-secret")]
        )
        .status,
        401
    );

    let with_admin = make_server(ServerConfig {
        tokens: vec![AccessToken::new("mcp-secret", false)],
        admin_token: Some("admin-secret".into()),
        ..ServerConfig::default()
    });
    assert_eq!(req(&with_admin, "GET", "/admin/overview", &[]).status, 401);
    assert_eq!(
        req(
            &with_admin,
            "GET",
            "/admin/overview",
            &[("Authorization", "Bearer mcp-secret")]
        )
        .status,
        401
    );
    assert_eq!(
        req(
            &with_admin,
            "GET",
            "/admin/overview",
            &[("Authorization", "Bearer admin-secret")]
        )
        .status,
        200
    );
    assert_eq!(
        req(
            &with_admin,
            "POST",
            "/admin/overview",
            &[("Authorization", "Bearer admin-secret")]
        )
        .status,
        403
    );
}

#[test]
fn admin_overview_devices_jobs_and_events_work_with_filters() {
    let server = make_server(ServerConfig::default());
    let session = mcp_initialize(&server);
    mcp_call(
        &server,
        &session,
        "maa_connect",
        json!({"device_id": "emu-1"}),
    );
    let submit = mcp_call(
        &server,
        &session,
        "maa_submit_job",
        json!({
            "device_id": "emu-1",
            "tasks": [{"type": "StartUp", "params": {}}],
            "idempotency_key": "admin-job-1"
        }),
    );
    let text = submit["result"]["content"][0]["text"].as_str().unwrap();
    let job_id = serde_json::from_str::<Value>(text).unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    mcp_call(
        &server,
        &session,
        "maa_wait_job",
        json!({"job_id": job_id, "timeout_ms": 2000}),
    );

    let overview = body_json(&req(&server, "GET", "/admin/overview", &[]));
    assert_eq!(overview["loading_state"], "ready");
    assert_eq!(overview["guards"]["enforce_no_stone"], true);
    assert_eq!(overview["device_total"], 1);
    assert_eq!(overview["job_total"], 1);
    assert_eq!(overview["job_counts"]["succeeded"], 1);

    let devices = body_json(&req(&server, "GET", "/admin/devices", &[]));
    assert_eq!(devices["devices"][0]["device_id"], "emu-1");
    assert_eq!(devices["devices"][0]["state"], "ready");

    let jobs = body_json(&req(
        &server,
        "GET",
        "/admin/jobs?state=succeeded&device_id=emu-1&limit=10",
        &[],
    ));
    assert_eq!(jobs["total"], 1);
    assert_eq!(jobs["jobs"][0]["job_id"], job_id);

    let empty_jobs = body_json(&req(&server, "GET", "/admin/jobs?state=failed", &[]));
    assert_eq!(empty_jobs["total"], 0);

    assert_eq!(
        req(&server, "GET", "/admin/jobs?state=bogus", &[]).status,
        400
    );
    assert_eq!(
        req(&server, "GET", "/admin/jobs/no-such-job", &[]).status,
        404
    );

    let single = body_json(&req(&server, "GET", &format!("/admin/jobs/{job_id}"), &[]));
    assert_eq!(single["state"], "succeeded");

    let events = body_json(&req(
        &server,
        "GET",
        &format!("/admin/jobs/{job_id}/events?kind=TaskChainCompleted&limit=10"),
        &[],
    ));
    assert_eq!(events["events"].as_array().unwrap().len(), 1);
    assert_eq!(events["events"][0]["kind"], "TaskChainCompleted");
    assert!(events["next_cursor"].as_u64().unwrap() >= 1);

    assert_eq!(
        req(
            &server,
            "GET",
            &format!("/admin/jobs/{job_id}/events?cursor=999"),
            &[]
        )
        .status,
        400
    );
    assert_eq!(
        req(&server, "GET", "/admin/jobs/no-such-job/events", &[]).status,
        404
    );
}

#[test]
fn admin_audit_log_and_redacted_config() {
    let audit_path = temp_audit_path("audit");
    let server = make_server(ServerConfig {
        tokens: vec![
            AccessToken::new("write-secret", false),
            AccessToken::new("read-secret", true),
        ],
        admin_token: Some("admin-secret".into()),
        audit_log: Some(audit_path.clone()),
        ..ServerConfig::default()
    });
    let init = post_mcp(
        &server,
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        &[("Authorization", "Bearer write-secret")],
    );
    assert_eq!(init.status, 200);
    let session = init
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("Mcp-Session-Id"))
        .map(|(_, v)| v.clone())
        .unwrap();
    for tool in ["maa_get_capabilities", "maa_list_devices"] {
        let resp = post_mcp(
            &server,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": tool, "arguments": {}}
            }),
            &[
                ("Authorization", "Bearer write-secret"),
                ("Mcp-Session-Id", &session),
                ("MCP-Protocol-Version", "2025-03-26"),
            ],
        );
        assert_eq!(resp.status, 200);
    }

    let config_resp = req(
        &server,
        "GET",
        "/admin/config",
        &[("Authorization", "Bearer admin-secret")],
    );
    assert_eq!(config_resp.status, 200);
    let raw = String::from_utf8(config_resp.body.clone()).unwrap();
    assert!(!raw.contains("write-secret"));
    assert!(!raw.contains("read-secret"));
    assert!(!raw.contains("admin-secret"));
    let cfg = body_json(&config_resp);
    assert_eq!(cfg["restart_required"]["auth"]["mcp_write_token_count"], 1);
    assert_eq!(
        cfg["restart_required"]["auth"]["mcp_readonly_token_count"],
        1
    );
    assert_eq!(
        cfg["restart_required"]["auth"]["admin_token_configured"],
        true
    );

    let audit_resp = req(
        &server,
        "GET",
        "/admin/logs/audit?limit=1&offset=0",
        &[("Authorization", "Bearer admin-secret")],
    );
    assert_eq!(audit_resp.status, 200);
    let audit = body_json(&audit_resp);
    assert_eq!(audit["configured"], true);
    assert_eq!(audit["total"], 2);
    assert_eq!(audit["entries"].as_array().unwrap().len(), 1);
    assert_eq!(audit["entries"][0]["tool"], "maa_list_devices");

    let _ = std::fs::remove_file(&audit_path);
}

#[test]
fn tcp_transport_preserves_admin_query_string() {
    let server = make_server(ServerConfig::default());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let _ = serve(listener, server);
    });
    std::thread::sleep(Duration::from_millis(20));

    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .write_all(b"GET /admin/jobs?state=succeeded&limit=5 HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(response.contains("\"jobs\":[]"), "{response}");
}

#[test]
fn admin_maacore_log_tails_and_handles_missing() {
    let unconfigured = make_server(ServerConfig::default());
    let body = body_json(&req(&unconfigured, "GET", "/admin/logs/maacore", &[]));
    assert_eq!(body["configured"], false);
    assert_eq!(body["exists"], false);

    let log_path = temp_audit_path("asst-log");
    std::fs::write(&log_path, "line-1\nline-2\nline-3\n").unwrap();
    let server = make_server(ServerConfig {
        maacore_log: Some(log_path.clone()),
        ..ServerConfig::default()
    });
    let body = body_json(&req(&server, "GET", "/admin/logs/maacore?lines=2", &[]));
    assert_eq!(body["configured"], true);
    assert_eq!(body["exists"], true);
    assert_eq!(body["lines"], json!(["line-2", "line-3"]));
    assert_eq!(body["truncated"], false);

    assert_eq!(
        req(&server, "GET", "/admin/logs/maacore?lines=0", &[]).status,
        400
    );
    let _ = std::fs::remove_file(&log_path);
}

#[test]
fn admin_daemon_log_ring_buffer_is_newest_first() {
    let server = make_server(ServerConfig {
        max_daemon_logs: 2,
        ..ServerConfig::default()
    });
    server.log("info", "first");
    server.log("warn", "second");
    server.log("error", "third");

    let body = body_json(&req(&server, "GET", "/admin/logs/daemon?limit=10", &[]));
    assert_eq!(body["total"], 2);
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["message"], "third");
    assert_eq!(entries[0]["level"], "error");
    assert_eq!(entries[1]["message"], "second");
}

#[test]
fn admin_device_screenshot_returns_png_or_conflict() {
    let server = make_server(ServerConfig::default());
    // Not connected yet -> 409
    assert_eq!(
        req(&server, "GET", "/admin/devices/emu-1/screenshot", &[]).status,
        409
    );
    // Unknown device -> 404
    assert_eq!(
        req(&server, "GET", "/admin/devices/missing/screenshot", &[]).status,
        404
    );

    let session = mcp_initialize(&server);
    mcp_call(
        &server,
        &session,
        "maa_connect",
        json!({"device_id": "emu-1"}),
    );
    let shot = req(&server, "GET", "/admin/devices/emu-1/screenshot", &[]);
    assert_eq!(shot.status, 200);
    assert_eq!(
        shot.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Content-Type"))
            .map(|(_, v)| v.as_str()),
        Some("image/png")
    );
    assert_eq!(shot.body, b"fake-image:emu-1");
}

#[test]
fn admin_devices_reports_playtools_reachability() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut cfg = ServerConfig::default();
    cfg.playcover_launchers.insert(
        "emu-1".into(),
        PlayCoverLaunchConfig::new("com.hypergryph.arknights", addr.to_string()),
    );
    let server = make_server(cfg);

    let open = body_json(&req(&server, "GET", "/admin/devices", &[]));
    assert_eq!(open["devices"][0]["playtools_reachable"], true);

    drop(listener);
    let closed = body_json(&req(&server, "GET", "/admin/devices", &[]));
    assert_eq!(closed["devices"][0]["playtools_reachable"], false);
}

#[test]
fn admin_install_reports_unconfigured_and_missing() {
    let unconfigured = make_server(ServerConfig::default());
    let body = body_json(&req(&unconfigured, "GET", "/admin/install", &[]));
    assert_eq!(body["configured"], false);
    assert_eq!(body["installed"], false);

    let root = temp_audit_path("install-root");
    let server = make_server(ServerConfig {
        install_root: Some(root.clone()),
        ..ServerConfig::default()
    });
    let body = body_json(&req(&server, "GET", "/admin/install", &[]));
    assert_eq!(body["configured"], true);
    assert_eq!(body["installed"], false);
    assert!(body["record"].is_null());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn admin_html_panel_is_served_at_admin_root() {
    let server = make_server(ServerConfig::default());
    for path in ["/admin", "/admin/"] {
        let resp = req(&server, "GET", path, &[]);
        assert_eq!(resp.status, 200);
        let text = String::from_utf8(resp.body).unwrap();
        assert!(text.contains("MAA MCP 控制台"));
        assert!(text.contains("/admin/overview"));
    }
    assert_eq!(req(&server, "POST", "/admin/", &[]).status, 405);
}

#[test]
fn admin_write_endpoints_enforce_separate_write_token_and_hot_reload_config() {
    let server = make_server(ServerConfig {
        tokens: vec![AccessToken::new("mcp-secret", false)],
        admin_token: Some("admin-ro".into()),
        admin_write_token: Some("admin-rw".into()),
        ..ServerConfig::default()
    });

    // Read-only admin token can read, but cannot write.
    assert_eq!(
        req(
            &server,
            "GET",
            "/admin/overview",
            &[("Authorization", "Bearer admin-ro")]
        )
        .status,
        200
    );
    assert_eq!(
        req(
            &server,
            "POST",
            "/admin/devices/emu-1/connect",
            &[("Authorization", "Bearer admin-ro")]
        )
        .status,
        403
    );
    // MCP token is rejected on write endpoints.
    assert_eq!(
        req(
            &server,
            "POST",
            "/admin/devices/emu-1/connect",
            &[("Authorization", "Bearer mcp-secret")]
        )
        .status,
        401
    );
    // Write admin token can connect device.
    let connected = req(
        &server,
        "POST",
        "/admin/devices/emu-1/connect",
        &[("Authorization", "Bearer admin-rw")],
    );
    assert_eq!(connected.status, 200);
    assert_eq!(body_json(&connected)["state"], "ready");

    // PATCH /admin/config updates whitelisted fields and rejects allow_copilot.
    let patch_ok = server.handle(&HttpRequest {
        method: "PATCH".into(),
        path: "/admin/config".into(),
        headers: vec![
            ("Authorization".into(), "Bearer admin-rw".into()),
            ("Content-Type".into(), "application/json".into()),
        ],
        body: json!({
            "default_wait_job_ms": 5000,
            "max_wait_job_ms": 15000,
            "allowed_origins": ["http://127.0.0.1:8765"]
        })
        .to_string()
        .into_bytes(),
    });
    assert_eq!(patch_ok.status, 200);
    assert_eq!(body_json(&patch_ok)["default_wait_job_ms"], 5000);

    let patch_bad = server.handle(&HttpRequest {
        method: "PATCH".into(),
        path: "/admin/config".into(),
        headers: vec![
            ("Authorization".into(), "Bearer admin-rw".into()),
            ("Content-Type".into(), "application/json".into()),
        ],
        body: json!({"allow_copilot": true}).to_string().into_bytes(),
    });
    assert_eq!(patch_bad.status, 400);
    assert_eq!(
        body_json(&patch_bad)["error"]["code"],
        "FIELD_NOT_HOT_RELOADABLE"
    );

    // Unknown job cancel returns 404.
    assert_eq!(
        req(
            &server,
            "POST",
            "/admin/jobs/no-such-job/cancel",
            &[("Authorization", "Bearer admin-rw")]
        )
        .status,
        404
    );
}

#[test]
fn sse_events_stream_pushes_updates_and_replays_last_event_id() {
    let server = make_server(ServerConfig::default());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let serve_server = server.clone();
    std::thread::spawn(move || {
        let _ = serve(listener, serve_server);
    });

    // Open a live SSE stream.
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    stream
        .write_all(b"GET /events HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        .unwrap();

    // Read headers + initial `connected` frame.
    let mut buf = [0u8; 4096];
    let mut initial = String::new();
    for _ in 0..4 {
        let n = stream.read(&mut buf).unwrap();
        initial.push_str(&String::from_utf8_lossy(&buf[..n]));
        if initial.contains("event: connected") {
            break;
        }
    }
    assert!(initial.contains("text/event-stream"));
    assert!(initial.contains("event: connected"));

    // Trigger a dynamic device addition -> should push `device.updated` live.
    let added = server.handle(&HttpRequest {
        method: "POST".into(),
        path: "/admin/devices".into(),
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: json!({"device_id": "emu-2"}).to_string().into_bytes(),
    });
    assert_eq!(added.status, 201);

    let mut collected = String::new();
    for _ in 0..4 {
        let n = stream.read(&mut buf).unwrap();
        collected.push_str(&String::from_utf8_lossy(&buf[..n]));
        if collected.contains("event: device.updated") && collected.contains("emu-2") {
            break;
        }
    }
    assert!(collected.contains("event: device.updated"));
    assert!(collected.contains("emu-2"));
    drop(stream);

    // Reconnect with `Last-Event-ID: 0` -> should replay the missed event immediately.
    let mut replay = TcpStream::connect(addr).unwrap();
    replay
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    replay
        .write_all(b"GET /admin/events HTTP/1.1\r\nHost: 127.0.0.1\r\nLast-Event-ID: 0\r\n\r\n")
        .unwrap();
    let mut replayed = String::new();
    for _ in 0..4 {
        let n = replay.read(&mut buf).unwrap();
        replayed.push_str(&String::from_utf8_lossy(&buf[..n]));
        if replayed.contains("event: device.updated") && replayed.contains("emu-2") {
            break;
        }
    }
    assert!(replayed.contains("event: device.updated"));
    assert!(replayed.contains("emu-2"));
}
