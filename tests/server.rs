use maa_harness::server::{HarnessServer, ServerConfig, serve};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

fn read_http_body(stream: &mut TcpStream) -> Value {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk).unwrap();
        assert!(n > 0, "unexpected eof");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = String::from_utf8_lossy(&buf[..header_end]);
    let content_length = headers
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while buf.len() < header_end + content_length {
        let n = stream.read(&mut chunk).unwrap();
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    serde_json::from_slice(&buf[header_end..header_end + content_length]).unwrap()
}

fn spawn_mock_mcp() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let mut last_task = String::new();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let req = read_http_body(&mut stream);
            let method = req["method"].as_str().unwrap_or("");
            let id = req["id"].clone();
            let body = match method {
                "initialize" => {
                    json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-03-26"}})
                }
                "tools/call" => {
                    let name = req["params"]["name"].as_str().unwrap_or("");
                    let payload = match name {
                        "maa_start_game" => json!({"state":"already_running"}),
                        "maa_connect" => json!({"state":"ready"}),
                        "maa_submit_job" => {
                            last_task = req["params"]["arguments"]["tasks"][0]["type"]
                                .as_str()
                                .unwrap_or("")
                                .to_owned();
                            json!({"job_id":"job-1","state":"queued"})
                        }
                        "maa_get_job" => json!({"job_id":"job-1","state":"succeeded"}),
                        "maa_get_job_events" => {
                            let events = match last_task.as_str() {
                                "Depot" => json!([
                                    {
                                        "kind": "SubTaskExtraInfo",
                                        "payload": {
                                            "what": "DepotInfo",
                                            "details": {
                                                "done": true,
                                                "data": "{\"30011\":10,\"mod_unlock_token\":2}"
                                            }
                                        }
                                    }
                                ]),
                                "OperBox" => json!([
                                    {
                                        "kind": "SubTaskExtraInfo",
                                        "payload": {
                                            "what": "OperBoxInfo",
                                            "details": {
                                                "done": true,
                                                "all_opers": [
                                                    {"id":"char_285_medic2","name":"Lancet-2","own":true,"rarity":1}
                                                ],
                                                "own_opers": [
                                                    {"id":"char_285_medic2","name":"Lancet-2","own":true,"rarity":1,"elite":0,"level":30,"potential":3}
                                                ]
                                            }
                                        }
                                    }
                                ]),
                                _ => json!([
                                    {
                                        "kind": "SubTaskExtraInfo",
                                        "payload": {
                                            "what": "StageDrops",
                                            "details": {
                                                "stage": {"stageCode":"1-7","stageId":"main_01-07"},
                                                "stars": 3,
                                                "drops": [{"dropType":"NORMAL_DROP","itemId":"30012","itemName":"固源岩","quantity":3}],
                                                "stats": []
                                            }
                                        }
                                    }
                                ]),
                            };
                            json!({"events": events, "next_cursor": 1})
                        }
                        other => panic!("unexpected tool: {other}"),
                    };
                    json!({
                        "jsonrpc":"2.0",
                        "id":id,
                        "result":{"isError":false,"content":[{"type":"text","text":payload.to_string()}]}
                    })
                }
                other => panic!("unexpected method: {other}"),
            };
            let s = body.to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{s}",
                s.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
        }
    });
    format!("http://{addr}/mcp")
}

fn http_call(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let req =
        format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{auth}Connection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    (status, body.to_owned())
}

#[test]
fn server_syncs_persists_tracks_pending_drops_and_streams_sse() {
    let mcp_url = spawn_mock_mcp();
    let dir = tempfile::tempdir().unwrap();
    let cfg = ServerConfig {
        data_dir: dir.path().to_path_buf(),
        mcp_url: mcp_url.clone(),
        device_id: "playcover".into(),
        ..Default::default()
    };
    let server = HarnessServer::open(cfg).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let _ = serve(listener, server);
    });

    // Healthz and UI load.
    let (status, _) = http_call(addr, "GET", "/healthz", None);
    assert_eq!(status, 200);
    let (status, ui) = http_call(addr, "GET", "/", None);
    assert_eq!(status, 200);
    assert!(ui.contains("Game Harness"));

    // Connect SSE listener.
    let mut sse = TcpStream::connect(addr).unwrap();
    sse.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    sse.write_all(b"GET /events HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        .unwrap();
    let mut buf = [0u8; 4096];
    let n = sse.read(&mut buf).unwrap();
    let mut sse_log = String::from_utf8_lossy(&buf[..n]).to_string();
    for _ in 0..4 {
        if sse_log.contains("event: connected") {
            break;
        }
        let n = sse.read(&mut buf).unwrap();
        sse_log.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    assert!(sse_log.contains("event: connected"));

    // Sync depot & operbox.
    let (status, body) = http_call(addr, "POST", "/api/accounts/default/sync/depot", None);
    assert_eq!(status, 200);
    let depot: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(depot["material_count"], 1);

    let (status, body) = http_call(addr, "POST", "/api/accounts/default/sync/operbox", None);
    assert_eq!(status, 200);
    let oper: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(oper["has_unmaxed_1star"], true);

    // Run daily -> records StageDrops into pending_drops.
    let (status, body) = http_call(addr, "POST", "/api/accounts/default/runs/daily", None);
    assert_eq!(status, 200);
    let run: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(run["outcome"], "completed");

    let (status, body) = http_call(addr, "GET", "/api/accounts/default/depot", None);
    assert_eq!(status, 200);
    let depot_state: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(depot_state["pending_drops"]["30012"], 3);

    // SSE receives account.synced and run.updated.
    for _ in 0..6 {
        if sse_log.contains("event: account.synced") && sse_log.contains("event: run.updated") {
            break;
        }
        let n = sse.read(&mut buf).unwrap();
        sse_log.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    assert!(sse_log.contains("event: account.synced"));
    assert!(sse_log.contains("event: run.updated"));
    drop(sse);

    // Syncing depot clears pending_drops.
    let (status, _) = http_call(addr, "POST", "/api/accounts/default/sync/depot", None);
    assert_eq!(status, 200);
    let (_, body) = http_call(addr, "GET", "/api/accounts/default/depot", None);
    let depot_after: Value = serde_json::from_str(&body).unwrap();
    assert!(depot_after["pending_drops"].as_object().unwrap().is_empty());

    // State persisted on disk in harness_state.json.
    assert!(dir.path().join("harness_state.json").exists());
}

fn http_call_json(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    payload: &Value,
) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body = payload.to_string();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    (status, resp_body.to_owned())
}

#[test]
fn farm_plan_and_penguin_rank_use_cached_matrix_and_pending_drops() {
    let mcp_url = spawn_mock_mcp();
    let dir = tempfile::tempdir().unwrap();
    let cfg = ServerConfig {
        data_dir: dir.path().to_path_buf(),
        mcp_url,
        device_id: "playcover".into(),
        ..Default::default()
    };
    let server = HarnessServer::open(cfg).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let _ = serve(listener, server);
    });

    // Without penguin cache, farm plan still works and returns null synced timestamp.
    let (status, body) = http_call(addr, "GET", "/api/accounts/default/plans/farm", None);
    assert_eq!(status, 200);
    let plan: Value = serde_json::from_str(&body).unwrap();
    assert!(plan["penguin_synced_at_ms"].is_null());
    assert_eq!(plan["top_rock_stages"].as_array().unwrap().len(), 0);
    assert_eq!(plan["rock_stock_30012"], 0);

    // Sync depot + run daily so pending_drops adds 3x 30012.
    let (status, _) = http_call(addr, "POST", "/api/accounts/default/sync/depot", None);
    assert_eq!(status, 200);
    let (status, _) = http_call(addr, "POST", "/api/accounts/default/runs/daily", None);
    assert_eq!(status, 200);

    // Seed cached penguin_matrix.json with two stages for 30012 (1-7 is much better than 2-4).
    let cache = json!({
        "synced_at_ms": 1_700_000_000_000u64,
        "matrix": [
            {"stageId": "main_02-04", "itemId": "30012", "quantity": 500, "times": 1000},
            {"stageId": "main_01-07", "itemId": "30012", "quantity": 1245, "times": 1000},
            {"stageId": "main_04-06", "itemId": "30012", "quantity": 200, "times": 200}
        ]
    });
    std::fs::write(
        dir.path().join("penguin_matrix.json"),
        serde_json::to_vec(&cache).unwrap(),
    )
    .unwrap();

    // Check /api/penguin/rank filters by min_samples and sorts by sanity_per_item.
    let (status, body) = http_call(
        addr,
        "GET",
        "/api/penguin/rank?item=30012&min_samples=500",
        None,
    );
    assert_eq!(status, 200);
    let rank: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(rank["synced_at_ms"], 1_700_000_000_000u64);
    let stages = rank["stages"].as_array().unwrap();
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[0]["stage_id"], "main_01-07");
    assert_eq!(stages[1]["stage_id"], "main_02-04");

    // Check farm plan picks up pending_drops rock stock and cached stages.
    let (status, body) = http_call(addr, "GET", "/api/accounts/default/plans/farm", None);
    assert_eq!(status, 200);
    let plan: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(plan["rock_stock_30012"], 3);
    assert_eq!(plan["penguin_synced_at_ms"], 1_700_000_000_000u64);
    assert_eq!(plan["top_rock_stages"][0]["stage_id"], "main_01-07");

    // Event stage in playbook takes precedence.
    let (_, pb_body) = http_call(addr, "GET", "/api/accounts/default/playbook", None);
    let pb_val: Value = serde_json::from_str(&pb_body).unwrap();
    let mut pb = pb_val["playbook"].clone();
    pb["farming"]["event_stage"] = json!("HS-9");
    let (status, _) = http_call_json(addr, "PUT", "/api/accounts/default/playbook", &pb);
    assert_eq!(status, 200);
    let (status, body) = http_call(addr, "GET", "/api/accounts/default/plans/farm", None);
    assert_eq!(status, 200);
    let plan: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(plan["recommended_stage"], "HS-9");
    assert_eq!(plan["reason"], "event_stage");
}

#[test]
fn training_plan_checks_materials_pending_drops_and_ui_filters() {
    let mcp_url = spawn_mock_mcp();
    let dir = tempfile::tempdir().unwrap();
    let cfg = ServerConfig {
        data_dir: dir.path().to_path_buf(),
        mcp_url,
        device_id: "playcover".into(),
        ..Default::default()
    };
    let server = HarnessServer::open(cfg).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let _ = serve(listener, server);
    });

    // Verify UI has clickable rarity pills, no dropdown, official 2★/3★ colors, and training section.
    let (status, ui) = http_call(addr, "GET", "/", None);
    assert_eq!(status, 200);
    assert!(!ui.contains("id=\"opRarity\""));
    assert!(ui.contains(".r3 { color:#4ea1ff; }"));
    assert!(ui.contains(".r2 { color:#2ecc71; }"));
    assert!(ui.contains("培养计划"));

    // Sync depot (30011=10), operbox (Lancet-2 owned E0 Lv30), and run daily (pending_drops 30012=+3).
    assert_eq!(
        http_call(addr, "POST", "/api/accounts/default/sync/depot", None).0,
        200
    );
    assert_eq!(
        http_call(addr, "POST", "/api/accounts/default/sync/operbox", None).0,
        200
    );
    assert_eq!(
        http_call(addr, "POST", "/api/accounts/default/runs/daily", None).0,
        200
    );

    // Save custom training targets covering ready (uses pending_drops), missing_materials, and unowned.
    let targets = json!([
        {
            "name": "Lancet-2",
            "target_elite": 1,
            "target_level": 1,
            "source": "copilot",
            "materials": [
                {"item_id": "30011", "required": 10},
                {"item_id": "30012", "required": 3}
            ]
        },
        {
            "name": "不存在干员",
            "target_elite": 2,
            "target_level": 1,
            "source": "manual",
            "materials": []
        }
    ]);
    let (status, body) = http_call_json(
        addr,
        "PUT",
        "/api/accounts/default/plans/training",
        &targets,
    );
    assert_eq!(status, 200);
    let plan: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(plan["mode"], "custom");
    assert_eq!(plan["summary"]["ready_count"], 1);
    assert_eq!(plan["summary"]["unowned_count"], 1);
    assert_eq!(plan["targets"][0]["name"], "Lancet-2");
    assert_eq!(plan["targets"][0]["status"], "ready");
    assert_eq!(plan["targets"][0]["ready"], true);
    assert_eq!(plan["targets"][0]["materials"][1]["have"], 3);

    // Increase requirement to verify missing_materials shortage.
    let targets_short = json!([
        {
            "name": "Lancet-2",
            "target_elite": 1,
            "target_level": 1,
            "materials": [{"item_id": "30012", "required": 5}]
        }
    ]);
    let (status, body) = http_call_json(
        addr,
        "PUT",
        "/api/accounts/default/plans/training",
        &targets_short,
    );
    assert_eq!(status, 200);
    let plan: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(plan["summary"]["missing_count"], 1);
    assert_eq!(plan["targets"][0]["status"], "missing_materials");
    assert_eq!(plan["targets"][0]["materials"][0]["shortage"], 2);

    // Resetting reverts to box_candidates mode.
    let (status, body) = http_call(addr, "DELETE", "/api/accounts/default/plans/training", None);
    assert_eq!(status, 200);
    let plan: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(plan["mode"], "box_candidates");
}
