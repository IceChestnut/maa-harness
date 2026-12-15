use maa_harness::{agent::Session, llm::ChatClient};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

// Exercise HTTP framing and tool-call/result history without service credentials.
#[test]
fn chat_completions_tool_call_and_guard_feedback() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", server.local_addr().unwrap());
    let worker = thread::spawn(move || {
        for i in 0..2 {
            let (mut stream, _) = server.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut input = BufReader::new(&stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(input.read_line(&mut headers).unwrap() > 0);
            }
            assert!(headers.starts_with("POST /v1/chat/completions "));
            let len: usize = headers
                .to_ascii_lowercase()
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut buf = vec![0; len];
            input.read_exact(&mut buf).unwrap();
            let body: Value = serde_json::from_slice(&buf).unwrap();
            assert_eq!(body["tools"].as_array().unwrap().len(), 5);
            if i == 1 {
                let messages = body["messages"].as_array().unwrap();
                let last = messages.last().unwrap();
                assert_eq!(last["role"], "tool");
                assert_eq!(last["tool_call_id"], "call_0");
                assert!(last["content"].as_str().unwrap().contains("forbidden"));
            }
            let (name, args) = if i == 0 {
                (
                    "run_maa_copilot",
                    json!({"stage_code":"EV-1","copilot_id":"10001","use_stone":true}),
                )
            } else {
                ("detect_active_event", json!({}))
            };
            let reply=json!({"choices":[{"message":{"tool_calls":[{"id":format!("call_{i}"),"type":"function",
                "function":{"name":name,"arguments":args.to_string()}}]}}],"usage":{"prompt_tokens":12,"completion_tokens":3}}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",reply.len(),reply).unwrap();
        }
    });
    let mut client = ChatClient::new(&base, "mock".into(), None).unwrap();
    let mut session = Session::default();
    session.advance(&mut client).unwrap();
    session.advance(&mut client).unwrap();
    worker.join().unwrap();
    assert!(!session.events[0].guardrail_passed);
    assert!(session.game.detected);
    assert_eq!(session.events[1].tokens["prompt_tokens"], 12);
}

#[test]
fn disallows_sending_keys_over_plain_http() {
    assert!(ChatClient::new("http://example.org/v1", "mock".into(), Some("test".into())).is_err());
}
