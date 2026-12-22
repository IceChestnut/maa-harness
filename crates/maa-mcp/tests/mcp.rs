use maa_mcp::tool::{Engine, FakeBackend};
use maa_mcp::{
    AccessToken, GameLauncher, HttpRequest, HttpResponse, PlayCoverLaunchConfig, Server,
    ServerConfig,
};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn make_server(config: ServerConfig) -> Server {
    let engine = Engine::new(Arc::new(FakeBackend::new(&["emu-1"]))).unwrap();
    Server::new(engine, config)
}

fn post(server: &Server, body: Value, extra: &[(&str, &str)]) -> HttpResponse {
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    for (name, value) in extra {
        headers.push((name.to_string(), value.to_string()));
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

fn response_header<'a>(response: &'a HttpResponse, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn initialize(server: &Server) -> String {
    let response = post(
        server,
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        &[],
    );
    assert_eq!(response.status, 200);
    response_header(&response, "Mcp-Session-Id")
        .expect("initialize must set Mcp-Session-Id")
        .to_owned()
}

fn call(server: &Server, session: &str, name: &str, arguments: Value) -> Value {
    let response = post(
        server,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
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

fn call_with_token(
    server: &Server,
    session: &str,
    token: &str,
    name: &str,
    arguments: Value,
) -> Value {
    let auth = format!("Bearer {token}");
    let response = post(
        server,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }),
        &[
            ("Mcp-Session-Id", session),
            ("MCP-Protocol-Version", "2025-03-26"),
            ("Authorization", &auth),
        ],
    );
    assert_eq!(response.status, 200);
    body_json(&response)
}

fn text_content(response: &Value) -> Value {
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

fn send_http(
    addr: SocketAddr,
    body: &Value,
    session: Option<&str>,
) -> (u16, Vec<(String, String)>, Value) {
    let mut stream = TcpStream::connect(addr).unwrap();
    let text = body.to_string();
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n",
        text.len()
    );
    if let Some(session) = session {
        request.push_str(&format!(
            "Mcp-Session-Id: {session}\r\nMCP-Protocol-Version: 2025-03-26\r\n"
        ));
    }
    request.push_str("Connection: close\r\n\r\n");
    request.push_str(&text);
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .filter_map(|line| {
            line.split_once(':')
                .map(|(k, v)| (k.to_string(), v.trim().to_string()))
        })
        .collect();
    let value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(body).unwrap()
    };
    (status, headers, value)
}

fn http_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[test]
fn http_streamable_roundtrip_runs_the_full_job_flow() {
    let server = make_server(ServerConfig::default());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let _ = maa_mcp::serve(listener, server);
    });

    let init = send_http(
        addr,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        None,
    );
    assert_eq!(init.0, 200);
    assert_eq!(init.2["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init.2["result"]["serverInfo"]["name"], "maa-mcp");
    let session = http_header(&init.1, "Mcp-Session-Id").unwrap().to_owned();

    let note = send_http(
        addr,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        Some(&session),
    );
    assert_eq!(note.0, 202);

    let list = send_http(
        addr,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        Some(&session),
    );
    assert_eq!(list.0, 200);
    let names: Vec<&str> = list.2["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 11);
    assert!(names.contains(&"maa_submit_job"));
    assert!(names.contains(&"maa_get_job_events"));
    assert!(names.contains(&"maa_start_game"));

    let caps = send_http(
        addr,
        &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"maa_get_capabilities","arguments":{}}}),
        Some(&session),
    );
    let caps = text_content(&caps.2);
    assert_eq!(caps["daemon_version"], env!("CARGO_PKG_VERSION"));
    assert!(
        caps["task_types"]
            .as_array()
            .unwrap()
            .contains(&json!("Fight"))
    );

    let connect = send_http(
        addr,
        &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"maa_connect","arguments":{"device_id":"emu-1"}}}),
        Some(&session),
    );
    assert_eq!(text_content(&connect.2)["state"], "ready");

    let submit = send_http(
        addr,
        &json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{
        "name":"maa_submit_job","arguments":{
            "device_id":"emu-1","tasks":[{"type":"Fight","params":{}}],"idempotency_key":"http-k1"
        }}}),
        Some(&session),
    );
    let submitted = text_content(&submit.2);
    let job_id = submitted["job_id"].as_str().unwrap().to_owned();
    assert_eq!(submit.2["result"]["isError"], false);

    let wait = send_http(
        addr,
        &json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{
            "name":"maa_wait_job","arguments":{"job_id": job_id, "timeout_ms": 3000}}}),
        Some(&session),
    );
    let waited = text_content(&wait.2);
    assert_eq!(waited["timed_out"], false);
    assert_eq!(waited["status"]["state"], "succeeded");
    assert!(waited["status"]["elapsed_ms"].is_number());

    let events = send_http(
        addr,
        &json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{
            "name":"maa_get_job_events","arguments":{"job_id": job_id, "cursor": 0, "limit": 100}}}),
        Some(&session),
    );
    let page = text_content(&events.2);
    assert_eq!(page["events"].as_array().unwrap().len(), 2);
    assert_eq!(page["next_cursor"], 2);

    let shot = send_http(
        addr,
        &json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"maa_screenshot","arguments":{"device_id":"emu-1"}}}),
        Some(&session),
    );
    assert_eq!(shot.2["result"]["content"][0]["type"], "image");
    assert_eq!(shot.2["result"]["content"][0]["mimeType"], "image/png");
    assert!(
        !shot.2["result"]["content"][0]["data"]
            .as_str()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn auth_tokens_scopes_and_origin_are_enforced() {
    let config = ServerConfig {
        tokens: vec![
            AccessToken::new("rw-token", false),
            AccessToken::new("ro-token", true),
        ],
        allowed_origins: vec!["http://localhost:3000".into()],
        ..ServerConfig::default()
    };
    let server = make_server(config);
    let init_body = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});

    assert_eq!(post(&server, init_body.clone(), &[]).status, 401);
    assert_eq!(
        post(
            &server,
            init_body.clone(),
            &[("Authorization", "Bearer wrong")]
        )
        .status,
        401
    );
    assert_eq!(
        post(
            &server,
            init_body.clone(),
            &[
                ("Authorization", "Bearer rw-token"),
                ("Origin", "http://evil.example")
            ]
        )
        .status,
        403
    );
    let ok_init = post(
        &server,
        init_body.clone(),
        &[
            ("Authorization", "Bearer rw-token"),
            ("Origin", "http://localhost:3000"),
        ],
    );
    assert_eq!(ok_init.status, 200);
    let session = response_header(&ok_init, "Mcp-Session-Id")
        .unwrap()
        .to_owned();

    // A read-only token may list devices but not submit.
    let ro_init = post(&server, init_body, &[("Authorization", "Bearer ro-token")]);
    assert_eq!(ro_init.status, 200);
    let ro_session = response_header(&ro_init, "Mcp-Session-Id")
        .unwrap()
        .to_owned();
    let listed = call_with_token(
        &server,
        &ro_session,
        "ro-token",
        "maa_list_devices",
        json!({}),
    );
    assert!(listed["error"].is_null());
    let denied = call_with_token(
        &server,
        &ro_session,
        "ro-token",
        "maa_submit_job",
        json!({"device_id":"emu-1","tasks":[{"type":"Fight"}],"idempotency_key":"ro"}),
    );
    assert_eq!(denied["error"]["code"], -32001);
    let denied_start = call_with_token(
        &server,
        &ro_session,
        "ro-token",
        "maa_start_game",
        json!({"device_id":"emu-1"}),
    );
    assert_eq!(denied_start["error"]["code"], -32001);

    // The same mutating call is allowed with the read-write token's session.
    let allowed = call_with_token(
        &server,
        &session,
        "rw-token",
        "maa_submit_job",
        json!({"device_id":"emu-1","tasks":[{"type":"Fight"}],"idempotency_key":"rw"}),
    );
    assert!(allowed.get("error").is_none());
}

#[test]
fn session_protocol_and_parameter_errors_are_structured() {
    let server = make_server(ServerConfig::default());
    let session = initialize(&server);

    // No session -> 400.
    let no_session = post(
        &server,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        &[],
    );
    assert_eq!(no_session.status, 400);
    assert_eq!(body_json(&no_session)["error"]["code"], -32600);

    // Unknown session -> 404.
    let unknown = post(
        &server,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        &[("Mcp-Session-Id", "does-not-exist")],
    );
    assert_eq!(unknown.status, 404);

    // Wrong protocol version -> 400.
    let wrong_version = post(
        &server,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        &[
            ("Mcp-Session-Id", &session),
            ("MCP-Protocol-Version", "1999-01-01"),
        ],
    );
    assert_eq!(wrong_version.status, 400);

    // Invalid JSON -> 400 with PARSE_ERROR.
    let mut bad = HttpRequest {
        method: "POST".into(),
        path: "/mcp".into(),
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: b"{not json".to_vec(),
    };
    bad.headers.push(("Mcp-Session-Id".into(), session.clone()));
    let parsed = server.handle(&bad);
    assert_eq!(parsed.status, 400);
    assert_eq!(body_json(&parsed)["error"]["code"], -32700);

    // Unknown method -> METHOD_NOT_FOUND.
    let unknown_method = post(
        &server,
        json!({"jsonrpc":"2.0","id":1,"method":"nope"}),
        &[("Mcp-Session-Id", &session)],
    );
    assert_eq!(body_json(&unknown_method)["error"]["code"], -32601);

    // Missing argument -> INVALID_PARAMS.
    let missing = call(&server, &session, "maa_get_device_status", json!({}));
    assert_eq!(missing["error"]["code"], -32602);

    // Unknown tool -> INVALID_PARAMS.
    let unknown_tool = call(&server, &session, "maa_not_a_tool", json!({}));
    assert_eq!(unknown_tool["error"]["code"], -32602);

    // A ToolError comes back as an MCP tool result with isError true.
    let not_found = call(
        &server,
        &session,
        "maa_get_device_status",
        json!({"device_id":"nope"}),
    );
    assert_eq!(not_found["result"]["isError"], true);
    let payload = text_content(&not_found);
    assert_eq!(payload["code"], "DEVICE_NOT_FOUND");

    // DELETE ends the session.
    let delete = server.handle(&HttpRequest {
        method: "DELETE".into(),
        path: "/mcp".into(),
        headers: vec![("Mcp-Session-Id".into(), session.clone())],
        body: Vec::new(),
    });
    assert_eq!(delete.status, 204);
    let after = post(
        &server,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        &[("Mcp-Session-Id", &session)],
    );
    assert_eq!(after.status, 404);
}

#[test]
fn loading_state_and_audit_log_are_visible() {
    let path = std::env::temp_dir().join(format!("maa-mcp-audit-{}.jsonl", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let config = ServerConfig {
        audit_log: Some(path.clone()),
        ..ServerConfig::default()
    };
    let server = make_server(config);
    server.set_loading_state("loading");
    let session = initialize(&server);
    let caps = call(&server, &session, "maa_get_capabilities", json!({}));
    assert_eq!(text_content(&caps)["loading_state"], "loading");
    server.set_loading_state("ready");

    let _ = call(&server, &session, "maa_list_devices", json!({}));
    let _ = call(
        &server,
        &session,
        "maa_get_device_status",
        json!({"device_id": "nope"}),
    );

    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["tool"], "maa_get_capabilities");
    assert_eq!(lines[1]["tool"], "maa_list_devices");
    assert_eq!(lines[1]["is_error"], false);
    assert_eq!(lines[2]["is_error"], true);
    assert_eq!(lines[2]["device_id"], "nope");
    assert!(lines[1]["arguments_digest"].is_string());
    assert!(!text.contains("token"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn submit_validation_errors_are_tool_errors() {
    let server = make_server(ServerConfig::default());
    let session = initialize(&server);
    let _ = call(
        &server,
        &session,
        "maa_connect",
        json!({"device_id": "emu-1"}),
    );

    let bad = call(
        &server,
        &session,
        "maa_submit_job",
        json!({"device_id":"emu-1","tasks":[{"type":"NotATask"}],"idempotency_key":"x"}),
    );
    assert_eq!(bad["result"]["isError"], true);
    assert_eq!(text_content(&bad)["code"], "INVALID_PARAMS");

    let missing_key = call(
        &server,
        &session,
        "maa_submit_job",
        json!({"device_id":"emu-1","tasks":[{"type":"Fight"}]}),
    );
    assert_eq!(missing_key["error"]["code"], -32602);

    let unknown_field = call(
        &server,
        &session,
        "maa_submit_job",
        json!({"device_id":"emu-1","tasks":[{"type":"Fight","bogus":1}],"idempotency_key":"x"}),
    );
    assert_eq!(unknown_field["error"]["code"], -32602);
}

struct RecordingLauncher {
    address: SocketAddr,
    calls: AtomicUsize,
    listener: Mutex<Option<TcpListener>>,
}

impl GameLauncher for RecordingLauncher {
    fn launch(&self, _config: &PlayCoverLaunchConfig) -> Result<(), String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let listener = TcpListener::bind(self.address).map_err(|error| error.to_string())?;
        *self.listener.lock().unwrap() = Some(listener);
        Ok(())
    }
}

fn playcover_launcher_config(address: &str) -> PlayCoverLaunchConfig {
    let mut config = PlayCoverLaunchConfig::new("com.hypergryph.arknights", address);
    config.launch_timeout = Duration::from_secs(2);
    config.poll_interval = Duration::from_millis(10);
    config.probe_timeout = Duration::from_millis(100);
    config
}

#[test]
fn start_game_reports_already_running_when_playtools_port_is_open() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let mut config = ServerConfig::default();
    config
        .playcover_launchers
        .insert("emu-1".into(), playcover_launcher_config(&address));
    let server = make_server(config);
    let session = initialize(&server);

    let response = call(
        &server,
        &session,
        "maa_start_game",
        json!({"device_id": "emu-1"}),
    );
    assert_eq!(response["result"]["isError"], false);
    assert_eq!(text_content(&response)["state"], "already_running");
    drop(listener);
}

#[test]
fn start_game_launches_playcover_and_waits_for_playtools() {
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = probe.local_addr().unwrap();
    drop(probe);
    let launcher = Arc::new(RecordingLauncher {
        address,
        calls: AtomicUsize::new(0),
        listener: Mutex::new(None),
    });
    let mut config = ServerConfig::default();
    config.playcover_launchers.insert(
        "emu-1".into(),
        playcover_launcher_config(&address.to_string()),
    );
    let engine = Engine::new(Arc::new(FakeBackend::new(&["emu-1"]))).unwrap();
    let server = Server::with_launcher(engine, config, launcher.clone());
    let session = initialize(&server);

    let response = call(
        &server,
        &session,
        "maa_start_game",
        json!({"device_id": "emu-1"}),
    );
    assert_eq!(response["result"]["isError"], false);
    assert_eq!(text_content(&response)["state"], "started");
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn start_game_is_a_tool_error_without_launcher_config_or_during_a_job() {
    let server = make_server(ServerConfig::default());
    let session = initialize(&server);
    let response = call(
        &server,
        &session,
        "maa_start_game",
        json!({"device_id": "emu-1"}),
    );
    assert_eq!(response["result"]["isError"], true);
    assert_eq!(text_content(&response)["code"], "START_FAILED");

    let busy_engine = Engine::new(Arc::new(
        FakeBackend::new(&["emu-1"]).with_delay(Duration::from_millis(500)),
    ))
    .unwrap();
    let mut config = ServerConfig::default();
    config
        .playcover_launchers
        .insert("emu-1".into(), playcover_launcher_config("127.0.0.1:1"));
    let busy_server = Server::new(busy_engine, config);
    let busy_session = initialize(&busy_server);
    let connected = call(
        &busy_server,
        &busy_session,
        "maa_connect",
        json!({"device_id": "emu-1"}),
    );
    assert_eq!(connected["result"]["isError"], false);
    let submitted = call(
        &busy_server,
        &busy_session,
        "maa_submit_job",
        json!({"device_id":"emu-1","tasks":[{"type":"Fight"}],"idempotency_key":"busy-start"}),
    );
    assert_eq!(submitted["result"]["isError"], false);
    let busy = call(
        &busy_server,
        &busy_session,
        "maa_start_game",
        json!({"device_id":"emu-1"}),
    );
    assert_eq!(busy["result"]["isError"], true);
    assert_eq!(text_content(&busy)["code"], "DEVICE_BUSY");
}

#[test]
fn loading_state_is_visible_and_engine_can_be_swapped_after_load() {
    let server = make_server(ServerConfig::default());
    server.set_loading_state("loading");
    let session = initialize(&server);

    let caps = call(&server, &session, "maa_get_capabilities", json!({}));
    let caps = text_content(&caps);
    assert_eq!(caps["loading_state"], "loading");
    assert!(caps["core_version"].is_null());
    assert_eq!(caps["task_types"].as_array().unwrap().len(), 0);

    let listed = text_content(&call(&server, &session, "maa_list_devices", json!({})));
    assert_eq!(listed["devices"][0]["state"], "loading");

    let loaded = Engine::new(Arc::new(FakeBackend::new(&["another-device"]))).unwrap();
    server.set_engine(loaded);
    server.set_loading_state("ready");
    let caps = text_content(&call(&server, &session, "maa_get_capabilities", json!({})));
    assert_eq!(caps["loading_state"], "ready");
    assert_eq!(caps["core_version"], "fake-core-1");
    let listed = text_content(&call(&server, &session, "maa_list_devices", json!({})));
    assert_eq!(listed["devices"][0]["device_id"], "another-device");
    assert_eq!(listed["devices"][0]["state"], "idle");
}

#[test]
fn job_queries_survive_a_new_mcp_session() {
    let server = make_server(ServerConfig::default());
    let session = initialize(&server);
    assert_eq!(
        call(
            &server,
            &session,
            "maa_connect",
            json!({"device_id": "emu-1"})
        )["result"]["isError"],
        false
    );
    let submitted = call(
        &server,
        &session,
        "maa_submit_job",
        json!({"device_id":"emu-1","tasks":[{"type":"Fight"}],"idempotency_key":"cross-session"}),
    );
    let job_id = text_content(&submitted)["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let waited = call(
        &server,
        &session,
        "maa_wait_job",
        json!({"job_id": job_id, "timeout_ms": 5000}),
    );
    assert!(!text_content(&waited)["timed_out"].as_bool().unwrap());

    // A fresh MCP session can still query the daemon-owned job.
    let other_session = initialize(&server);
    assert_ne!(session, other_session);
    let got = text_content(&call(
        &server,
        &other_session,
        "maa_get_job",
        json!({"job_id": job_id}),
    ));
    assert_eq!(got["state"], "succeeded");
    let events = text_content(&call(
        &server,
        &other_session,
        "maa_get_job_events",
        json!({"job_id": job_id, "cursor": 0, "limit": 100}),
    ));
    assert_eq!(events["next_cursor"], 2);
}

#[test]
fn m2_03_copilot_allowed_by_default_and_gate_can_still_be_closed() {
    assert!(ServerConfig::default().allow_copilot);
    let server = make_server(ServerConfig::default());
    let session = initialize(&server);
    assert_eq!(
        call(
            &server,
            &session,
            "maa_connect",
            json!({"device_id": "emu-1"})
        )["result"]["isError"],
        false
    );

    // M2-03 accepted: the Copilot family is accepted with no opt-in flag.
    let allowed = call(
        &server,
        &session,
        "maa_submit_job",
        json!({
            "device_id": "emu-1",
            "tasks": [{"type": "Copilot", "params": {"filename": "x.json"}}],
            "idempotency_key": "copilot-default"
        }),
    );
    assert_eq!(allowed["result"]["isError"], false);
    let allowed_job = text_content(&allowed)["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = call(
        &server,
        &session,
        "maa_wait_job",
        json!({"job_id": allowed_job, "timeout_ms": 5000}),
    );

    // Fight with no stone parameter: the submitted task gets stone = 0.
    let submitted = call(
        &server,
        &session,
        "maa_submit_job",
        json!({
            "device_id": "emu-1",
            "tasks": [{"type": "Fight", "params": {}}],
            "idempotency_key": "fight-zero"
        }),
    );
    assert_eq!(submitted["result"]["isError"], false);
    let job_id = text_content(&submitted)["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = call(
        &server,
        &session,
        "maa_wait_job",
        json!({"job_id": job_id, "timeout_ms": 5000}),
    );
    let events = text_content(&call(
        &server,
        &session,
        "maa_get_job_events",
        json!({"job_id": job_id, "cursor": 0, "limit": 100}),
    ));
    assert_eq!(events["events"][0]["kind"], "TaskChainStart");
    assert_eq!(events["events"][0]["payload"]["params"]["stone"], 0);

    // Non-zero stone is rejected, not silently rewritten.
    let rejected = call(
        &server,
        &session,
        "maa_submit_job",
        json!({
            "device_id": "emu-1",
            "tasks": [{"type": "Fight", "params": {"stone": 3}}],
            "idempotency_key": "fight-stone"
        }),
    );
    assert_eq!(rejected["result"]["isError"], true);
    assert_eq!(text_content(&rejected)["code"], "INVALID_PARAMS");

    // Explicit stone: 0 is accepted and kept at 0.
    let zero = call(
        &server,
        &session,
        "maa_submit_job",
        json!({
            "device_id": "emu-1",
            "tasks": [{"type": "Fight", "params": {"stone": 0}}],
            "idempotency_key": "fight-stone-zero"
        }),
    );
    assert_eq!(zero["result"]["isError"], false);

    // Explicit allow_copilot=false still restores the old gate.
    let closed = ServerConfig {
        allow_copilot: false,
        ..ServerConfig::default()
    };
    let closed_server = make_server(closed);
    let closed_session = initialize(&closed_server);
    assert_eq!(
        call(
            &closed_server,
            &closed_session,
            "maa_connect",
            json!({"device_id": "emu-1"})
        )["result"]["isError"],
        false
    );
    for (task_type, key) in [
        ("Copilot", "copilot-closed"),
        ("SSSCopilot", "ssscopilot-closed"),
    ] {
        let blocked = call(
            &closed_server,
            &closed_session,
            "maa_submit_job",
            json!({
                "device_id": "emu-1",
                "tasks": [{"type": task_type, "params": {"filename": "x.json"}}],
                "idempotency_key": key
            }),
        );
        assert_eq!(blocked["result"]["isError"], true, "{task_type}");
        let body = text_content(&blocked);
        assert_eq!(body["code"], "INVALID_PARAMS");
    }
}
