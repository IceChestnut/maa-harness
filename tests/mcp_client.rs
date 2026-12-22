use maa_harness::{
    copilot::Evidence,
    mcp_client::{
        CopilotCandidate, CopilotOptions, DailyOptions, McpClient, run_guarded_copilots,
        run_guarded_daily,
    },
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

fn read_http_body(stream: &mut std::net::TcpStream) -> Value {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut chunk).unwrap();
        if n == 0 {
            panic!("unexpected eof");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }
    let headers = String::from_utf8_lossy(&buf[..header_end]);
    let content_length = headers
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.eq_ignore_ascii_case("content-length") {
                v.trim().parse::<usize>().ok()
            } else {
                None
            }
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

fn write_json_response(stream: &mut std::net::TcpStream, session: Option<&str>, body: Value) {
    let payload = body.to_string();
    let sid_header = session
        .map(|s| format!("Mcp-Session-Id: {s}\r\n"))
        .unwrap_or_default();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{sid_header}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(response.as_bytes()).unwrap();
}

fn spawn_mock_mcp(stalled: bool) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_flag = Arc::clone(&cancelled);

    let handle = thread::spawn(move || {
        let mut events_served = false;
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let req = read_http_body(&mut stream);
            let method = req["method"].as_str().unwrap_or("");
            let id = req["id"].clone();
            match method {
                "initialize" => {
                    write_json_response(
                        &mut stream,
                        Some("sid-1"),
                        json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-03-26"}}),
                    );
                }
                "tools/call" => {
                    let name = req["params"]["name"].as_str().unwrap_or("");
                    let payload = match name {
                        "maa_start_game" => json!({"state":"already_running"}),
                        "maa_connect" => json!({"state":"ready"}),
                        "maa_submit_job" => json!({"job_id":"job-9","state":"queued"}),
                        "maa_get_job" => {
                            let state = if stalled { "running" } else { "succeeded" };
                            json!({"job_id":"job-9","state":state})
                        }
                        "maa_get_job_events" => {
                            if events_served {
                                json!({"events":[],"next_cursor":3})
                            } else {
                                events_served = true;
                                if stalled {
                                    json!({
                                        "events": [
                                            {"kind":"SubTaskCompleted","payload":{"details":{"task":"GameStart"}}},
                                            {"kind":"SubTaskCompleted","payload":{"details":{"task":"GameStart"}}},
                                            {"kind":"SubTaskCompleted","payload":{"details":{"task":"GameStart"}}}
                                        ],
                                        "next_cursor": 3
                                    })
                                } else {
                                    json!({
                                        "events": [
                                            {
                                                "kind": "SubTaskExtraInfo",
                                                "payload": {
                                                    "what": "StageDrops",
                                                    "details": {
                                                        "stage": {"stageCode":"1-7","stageId":"main_01-07"},
                                                        "stars": 3,
                                                        "drops": [{"dropType":"NORMAL_DROP","itemId":"30012","itemName":"固源岩","quantity":2}],
                                                        "stats": []
                                                    }
                                                }
                                            }
                                        ],
                                        "next_cursor": 1
                                    })
                                }
                            }
                        }
                        "maa_cancel_job" => {
                            cancelled_flag.store(true, Ordering::SeqCst);
                            json!({"job_id":"job-9","state":"cancelled"})
                        }
                        other => panic!("unexpected tool: {other}"),
                    };
                    write_json_response(
                        &mut stream,
                        None,
                        json!({
                            "jsonrpc":"2.0",
                            "id":id,
                            "result":{"isError":false,"content":[{"type":"text","text":payload.to_string()}]}
                        }),
                    );
                }
                other => panic!("unexpected method: {other}"),
            }
            if (!stalled && events_served) || cancelled_flag.load(Ordering::SeqCst) {
                break;
            }
        }
    });

    (format!("http://{addr}/mcp"), cancelled, handle)
}

#[test]
fn rejects_non_loopback_plain_http() {
    assert!(McpClient::new("http://example.com/mcp", None).is_err());
    assert!(McpClient::new("https://example.com/mcp", None).is_ok());
    assert!(McpClient::new("http://127.0.0.1:8765/mcp", None).is_ok());
}

#[test]
fn guarded_daily_completes_and_totals_stagedrops() {
    let (url, cancelled, handle) = spawn_mock_mcp(false);
    let mut client = McpClient::new(url, None).unwrap();
    let opts = DailyOptions {
        poll_interval: Duration::ZERO,
        max_stall_repeats: 3,
        ..Default::default()
    };
    let report = run_guarded_daily(&mut client, &opts).unwrap();
    handle.join().unwrap();
    assert_eq!(report.outcome, "completed");
    assert!(!report.cancelled_on_stall);
    assert!(!cancelled.load(Ordering::SeqCst));
    assert_eq!(report.stagedrops_totals.get("30012"), Some(&2));
}

#[test]
fn guarded_daily_cancels_job_on_gamestart_silent_loop() {
    let (url, cancelled, handle) = spawn_mock_mcp(true);
    let mut client = McpClient::new(url, None).unwrap();
    let opts = DailyOptions {
        poll_interval: Duration::ZERO,
        max_stall_repeats: 3,
        ..Default::default()
    };
    let report = run_guarded_daily(&mut client, &opts).unwrap();
    handle.join().unwrap();
    assert_eq!(report.outcome, "stalled");
    assert!(report.cancelled_on_stall);
    assert!(cancelled.load(Ordering::SeqCst));
    assert_eq!(
        report.stall.unwrap().repeated_task.as_deref(),
        Some("GameStart")
    );
}

#[test]
fn guarded_copilots_reject_succeeded_without_stars_and_retry_with_stone_zero() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let saw_stone_zero = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let saw_flag = Arc::clone(&saw_stone_zero);

    let handle = thread::spawn(move || {
        let mut attempt = 0usize;
        let mut events_sent = false;
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let req = read_http_body(&mut stream);
            let method = req["method"].as_str().unwrap_or("");
            let id = req["id"].clone();
            match method {
                "initialize" => {
                    write_json_response(
                        &mut stream,
                        Some("sid-c"),
                        json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-03-26"}}),
                    );
                }
                "tools/call" => {
                    let name = req["params"]["name"].as_str().unwrap_or("");
                    let payload = match name {
                        "maa_connect" => json!({"state":"ready"}),
                        "maa_submit_job" => {
                            let params = &req["params"]["arguments"]["tasks"][0]["params"];
                            assert_eq!(params["stone"], 0);
                            assert_eq!(params["use_sanity_potion"], false);
                            saw_flag.fetch_add(1, Ordering::SeqCst);
                            attempt += 1;
                            events_sent = false;
                            json!({"job_id": format!("job-{attempt}"), "state": "queued"})
                        }
                        "maa_get_job" => {
                            json!({"job_id": format!("job-{attempt}"), "state": "succeeded"})
                        }
                        "maa_get_job_events" => {
                            events_sent = true;
                            if attempt == 1 {
                                // Missing StageDrops-Stars-3 despite daemon reporting succeeded.
                                json!({
                                    "events": [
                                        {"kind":"TaskChainStart","payload":{"taskid":1,"taskchain":"Copilot"}},
                                        {"kind":"SubTaskExtraInfo","payload":{"taskid":1,"taskchain":"Copilot","what":"CopilotListLoadTaskFileSuccess","details":{"stage_name":"1-7","file_name":"bad.json"}}},
                                        {"kind":"TaskChainCompleted","payload":{"taskid":1,"taskchain":"Copilot"}}
                                    ],
                                    "next_cursor": 3
                                })
                            } else {
                                json!({
                                    "events": [
                                        {"kind":"TaskChainStart","payload":{"taskid":2,"taskchain":"Copilot"}},
                                        {"kind":"SubTaskExtraInfo","payload":{"taskid":2,"taskchain":"Copilot","what":"CopilotListLoadTaskFileSuccess","details":{"stage_name":"1-7","file_name":"good.json"}}},
                                        {"kind":"SubTaskCompleted","payload":{"taskid":2,"taskchain":"Copilot","subtask":"ProcessTask","details":{"task":"StageDrops-Stars-3"}}},
                                        {"kind":"TaskChainCompleted","payload":{"taskid":2,"taskchain":"Copilot"}},
                                        {"kind":"AllTasksCompleted","payload":{"taskid":2,"taskchain":"Copilot"}}
                                    ],
                                    "next_cursor": 5
                                })
                            }
                        }
                        other => panic!("unexpected tool: {other}"),
                    };
                    write_json_response(
                        &mut stream,
                        None,
                        json!({
                            "jsonrpc":"2.0",
                            "id":id,
                            "result":{"isError":false,"content":[{"type":"text","text":payload.to_string()}]}
                        }),
                    );
                }
                other => panic!("unexpected method: {other}"),
            }
            if attempt == 2 && events_sent {
                break;
            }
        }
    });

    let mut client = McpClient::new(format!("http://{addr}/mcp"), None).unwrap();
    let opts = CopilotOptions {
        device_id: "playcover".into(),
        stage_name: "1-7".into(),
        start_game: false,
        poll_interval: Duration::ZERO,
        ..Default::default()
    };
    let candidates = vec![
        CopilotCandidate {
            id: 101,
            filename: "bad.json".into(),
            is_raid: false,
        },
        CopilotCandidate {
            id: 202,
            filename: "good.json".into(),
            is_raid: false,
        },
    ];
    let report = run_guarded_copilots(&mut client, &opts, &candidates).unwrap();
    handle.join().unwrap();

    assert_eq!(saw_stone_zero.load(Ordering::SeqCst), 2);
    assert_eq!(report.outcome, "candidate_3star");
    assert_eq!(report.accepted_copilot_id, Some(202));
    assert_eq!(report.attempts.len(), 2);
    assert_eq!(report.attempts[0].evidence, Evidence::Unconfirmed);
    assert_eq!(report.attempts[1].evidence, Evidence::Candidate);
}
