//! End-to-end test against a tiny mock of the OpenHands agent-server API.
//! No LLM is involved: the mock serves the same event shapes the real server
//! writes, so the client's create → send → poll → map path is exercised.

use astrid_core::{Event, OpenHandsConfig};
use astrid_openhands::OpenHandsClient;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn spawn_mock() -> (u16, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let create_body = Arc::new(Mutex::new(String::new()));
    let body_for_thread = create_body.clone();
    let event_polls = Arc::new(AtomicUsize::new(0));

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(s) => s,
                Err(_) => continue,
            };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break None;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break Some(pos + 4);
                }
            };
            let Some(header_end) = header_end else { continue };
            let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
            let mut lines = head.lines();
            let request_line = lines.next().unwrap_or("").to_string();
            let content_len = lines
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while buf.len() < header_end + content_len {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let body = String::from_utf8_lossy(&buf[header_end..]).to_string();
            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let path = parts.next().unwrap_or("");

            let (status, payload) = if method == "POST" && path == "/api/conversations" {
                *body_for_thread.lock().unwrap() = body.clone();
                (
                    "200 OK",
                    r#"{"id":"conv-1","execution_status":"running"}"#.to_string(),
                )
            } else if method == "POST" && path == "/api/conversations/conv-1/events" {
                ("200 OK", r#"{"ok":true}"#.to_string())
            } else if method == "GET" && path == "/api/conversations/conv-1" {
                (
                    "200 OK",
                    r#"{"id":"conv-1","execution_status":"idle"}"#.to_string(),
                )
            } else if method == "GET" && path.starts_with("/api/conversations/conv-1/events/search") {
                if event_polls.fetch_add(1, Ordering::SeqCst) == 0 {
                    (
                        "200 OK",
                        r#"{"items":[
                          {"id":"e1","kind":"ActionEvent","source":"agent","timestamp":"2026-01-01T00:00:00Z",
                           "tool_name":"terminal","tool_call_id":"c1","action":{"command":"ls"}},
                          {"id":"e2","kind":"ObservationEvent","source":"environment","timestamp":"2026-01-01T00:00:01Z",
                           "tool_name":"terminal","tool_call_id":"c1",
                           "observation":{"content":[{"type":"text","text":"file.txt"}]}},
                          {"id":"e3","kind":"MessageEvent","source":"agent","timestamp":"2026-01-01T00:00:02Z",
                           "llm_message":{"role":"assistant","content":[{"type":"text","text":"OPENHANDS-OK"}]},"llm_response_id":"resp-1"}
                        ]}"#
                            .to_string(),
                    )
                } else {
                    ("200 OK", r#"{"items":[]}"#.to_string())
                }
            } else {
                ("404 Not Found", r#"{"detail":"not found"}"#.to_string())
            };

            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    (port, create_body)
}

#[tokio::test]
async fn run_turn_creates_conversation_and_maps_events() {
    std::env::set_var("ASTRID_OH_TEST_KEY", "test-session-key");
    let skill_dir = std::env::temp_dir().join(format!("astrid-oh-skill-{}", std::process::id()));
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: demo-skill\ndescription: test\n---\n# Body\n",
    )
    .unwrap();
    let (port, create_body) = spawn_mock();
    let cfg = OpenHandsConfig {
        base_url: format!("http://127.0.0.1:{port}"),
        session_api_key_env: "ASTRID_OH_TEST_KEY".to_string(),
        model: "test-model".to_string(),
        workspace: Some("/tmp/astrid-oh-test".into()),
        skills: vec![skill_dir.clone()],
        plugins: vec!["local-plugin".to_string()],
        ..Default::default()
    };
    let mut client = OpenHandsClient::new(cfg).unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(32);
    let cancel = AtomicBool::new(false);

    let turn = client
        .run_turn("hi", "turn-1", Path::new("/tmp"), &tx, &cancel, None)
        .await
        .unwrap();
    drop(tx);

    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }

    assert_eq!(turn.answer.as_deref(), Some("OPENHANDS-OK"));
    assert_eq!(turn.model_calls, 1);
    assert!(turn.error.is_none());
    assert!(events
        .iter()
        .any(|e| matches!(e, Event::ToolStarted { receipt } if receipt.tool == "terminal")));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ToolCompleted { tool, result_preview, .. }
            if tool == "terminal" && result_preview == "file.txt"
    )));
    assert!(events.iter().any(
        |e| matches!(e, Event::MessageDelta { text, .. } if text == "OPENHANDS-OK")
    ));

    let body = create_body.lock().unwrap().clone();
    assert!(body.contains("\"model\":\"test-model\""), "{body}");
    assert!(body.contains("\"kind\":\"LocalWorkspace\""), "{body}");
    assert!(body.contains("/tmp/astrid-oh-test"), "{body}");
    assert!(
        body.contains(r#""tools":[{"name":"TerminalTool","params":{}}"#),
        "{body}"
    );
    assert!(body.contains(r#""name":"demo-skill""#), "{body}");
    assert!(body.contains(r#""is_agentskills_format":true"#), "{body}");
    assert!(
        body.contains(r#""plugins":[{"source":"local-plugin"}]"#),
        "{body}"
    );
    let _ = std::fs::remove_dir_all(&skill_dir);
}
