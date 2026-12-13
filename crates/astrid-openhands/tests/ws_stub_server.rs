//! #7 hermetic integration tests: a raw-TCP stub agent server exercising
//! the real REST surface *and* a by-hand RFC 6455 WebSocket handshake
//! (SHA-1 accept token, masked auth frame swallowed, live frames pushed,
//! then close). Everything binds 127.0.0.1:0 — no network egress beyond
//! loopback.

use astrid_core::{Event, OpenHandsConfig};
use astrid_openhands::{ConfirmationHook, OpenHandsClient};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

// ----------------------------------------------------------------- the stub

#[derive(Clone)]
struct Script {
    ws_frames: Vec<Value>,
    search_items: Vec<Value>,
    statuses: Vec<String>,
    fail_create_with_500: bool,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            ws_frames: Vec::new(),
            search_items: Vec::new(),
            statuses: vec!["idle".to_string()],
            fail_create_with_500: false,
        }
    }
}

#[derive(Clone)]
struct Recorded {
    method: String,
    path: String,
    body: Option<Value>,
}

#[derive(Clone)]
struct Stub {
    port: u16,
    recorded: Arc<Mutex<Vec<Recorded>>>,
    auth_frame: Arc<Mutex<Option<Value>>>,
}

impl Stub {
    fn bodies_for(&self, method: &str, path_suffix: &str) -> Vec<Value> {
        self.recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.method == method && r.path.ends_with(path_suffix))
            .filter_map(|r| r.body.clone())
            .collect()
    }
}

async fn spawn_stub(script: Script) -> Stub {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let recorded: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
    let auth_frame: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let status_calls = Arc::new(AtomicUsize::new(0));
    let rec = recorded.clone();
    let auth = auth_frame.clone();
    let sc = status_calls.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let script = script.clone();
            let rec = rec.clone();
            let auth = auth.clone();
            let sc = sc.clone();
            tokio::spawn(async move {
                serve_conn(&mut sock, script, rec, auth, sc).await;
            });
        }
    });
    Stub {
        port,
        recorded,
        auth_frame,
    }
}

async fn serve_conn(
    sock: &mut TcpStream,
    script: Script,
    rec: Arc<Mutex<Vec<Recorded>>>,
    auth_frame: Arc<Mutex<Option<Value>>>,
    status_calls: Arc<AtomicUsize>,
) {
    let Some((method, path, headers, body)) = read_http(sock).await else {
        return;
    };
    rec.lock().unwrap().push(Recorded {
        method: method.clone(),
        path: path.clone(),
        body: body.clone(),
    });

    if path.starts_with("/sockets/events/") {
        // By-hand RFC 6455 server handshake: SHA-1 accept token.
        let key = headers
            .iter()
            .find_map(|(k, v)| {
                k.eq_ignore_ascii_case("sec-websocket-key")
                    .then(|| v.clone())
            })
            .unwrap_or_default();
        let mut h = Sha1::new();
        h.update(key.as_bytes());
        h.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
        use base64::Engine;
        let accept = base64::engine::general_purpose::STANDARD.encode(h.finalize());
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        if sock.write_all(resp.as_bytes()).await.is_err() {
            return;
        }
        // Swallow the client's masked auth frame (client frames are masked).
        if let Ok(Ok((opcode, payload))) =
            tokio::time::timeout(std::time::Duration::from_secs(5), read_client_frame(sock))
                .await
        {
            if opcode == 0x1 {
                if let Ok(v) = serde_json::from_slice::<Value>(&payload) {
                    *auth_frame.lock().unwrap() = Some(v);
                }
            }
        }
        // Push every scripted live frame, unmasked server text frames.
        for ev in &script.ws_frames {
            let bytes = ev.to_string().into_bytes();
            let mut frame = vec![0x81u8]; // FIN + text
            push_len(&mut frame, bytes.len());
            frame.extend_from_slice(&bytes);
            if sock.write_all(&frame).await.is_err() {
                break;
            }
        }
        // Then close the stream; the polling sweep is the floor.
        let _ = sock.write_all(&[0x88, 0x00]).await;
        return;
    }

    let (code, body_out) = match (method.as_str(), path.as_str()) {
        ("POST", "/api/conversations") if script.fail_create_with_500 => {
            (500u16, "Internal Server Error".to_string())
        }
        ("POST", "/api/conversations") => (200, json!({"id": "conv-1"}).to_string()),
        ("POST", p) if p.ends_with("/events/respond_to_confirmation") => {
            (200, json!({"ok": true}).to_string())
        }
        ("POST", p) if p.starts_with("/api/conversations/") && p.ends_with("/events") => {
            (200, json!({"ok": true}).to_string())
        }
        ("GET", p) if p.contains("/events/search") => {
            (200, json!({"items": script.search_items}).to_string())
        }
        ("GET", p) if p.starts_with("/api/conversations/") => {
            let i = status_calls.fetch_add(1, Ordering::SeqCst);
            let status = script
                .statuses
                .get(i)
                .or_else(|| script.statuses.last())
                .cloned()
                .unwrap_or_else(|| "idle".to_string());
            (200, json!({"execution_status": status}).to_string())
        }
        _ => (404, json!({"detail": "not found"}).to_string()),
    };
    let reason = match code {
        200 => "OK",
        500 => "Internal Server Error",
        _ => "Not Found",
    };
    let resp = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body_out}",
        body_out.len()
    );
    let _ = sock.write_all(resp.as_bytes()).await;
}

/// Read one HTTP request: (method, path, headers, json body).
async fn read_http(sock: &mut TcpStream) -> Option<(String, String, Vec<(String, String)>, Option<Value>)> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        let n = tokio::time::timeout(std::time::Duration::from_secs(10), sock.read(&mut chunk))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 65536 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.lines();
    let request_line = lines.next()?.to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect();
    let content_length: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body_bytes = buf[head_end + 4..].to_vec();
    while body_bytes.len() < content_length {
        let n = tokio::time::timeout(std::time::Duration::from_secs(10), sock.read(&mut chunk))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            break;
        }
        body_bytes.extend_from_slice(&chunk[..n]);
    }
    let body = if body_bytes.is_empty() {
        None
    } else {
        serde_json::from_slice::<Value>(&body_bytes).ok()
    };
    Some((method, path, headers, body))
}

/// Read one (masked) client frame: (opcode, unmasked payload).
async fn read_client_frame(sock: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut header = [0u8; 2];
    sock.read_exact(&mut header).await?;
    let opcode = header[0] & 0x0F;
    let masked = header[1] & 0x80 != 0;
    let len7 = header[1] & 0x7F;
    let len: usize = match len7 {
        126 => {
            let mut b = [0u8; 2];
            sock.read_exact(&mut b).await?;
            u16::from_be_bytes(b) as usize
        }
        127 => {
            let mut b = [0u8; 8];
            sock.read_exact(&mut b).await?;
            u64::from_be_bytes(b) as usize
        }
        n => n as usize,
    };
    let mask = if masked {
        let mut m = [0u8; 4];
        sock.read_exact(&mut m).await?;
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0u8; len];
    sock.read_exact(&mut payload).await?;
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    Ok((opcode, payload))
}

fn push_len(frame: &mut Vec<u8>, len: usize) {
    if len < 126 {
        frame.push(len as u8);
    } else if len <= u16::MAX as usize {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
}

// ------------------------------------------------------------------ helpers

fn stub_cfg(port: u16) -> OpenHandsConfig {
    OpenHandsConfig {
        base_url: format!("http://127.0.0.1:{port}"),
        session_api_key_env: "ASTRID_TEST_OH_WS_KEY".to_string(),
        session_api_key_file: None,
        timeout_secs: 20,
        poll_interval_ms: 50,
        ..OpenHandsConfig::default()
    }
}

fn allow_hook() -> ConfirmationHook {
    Arc::new(|_tool: &str, _details: &str| Box::pin(async { true }))
}

fn deny_hook() -> ConfirmationHook {
    Arc::new(|_tool: &str, _details: &str| Box::pin(async { false }))
}

// -------------------------------------------------------------------- tests

/// The streamed turn: deltas arrive live over the WebSocket, the complete
/// MessageEvent that follows is deduped, the auth frame carried the session
/// key, and the create payload still carries agent/workspace/skills/plugins.
#[tokio::test]
async fn streamed_turn_deltas_live_and_complete_message_deduped() {
    std::env::set_var("ASTRID_TEST_OH_WS_KEY", "stub-key");
    let script = Script {
        ws_frames: vec![
            json!({"id": "d1", "kind": "StreamingDeltaEvent", "content": "Hel"}),
            json!({"id": "d2", "kind": "StreamingDeltaEvent", "content": "lo world"}),
            json!({
                "id": "m1", "kind": "MessageEvent", "source": "agent",
                "llm_message": {"role": "assistant",
                                "content": [{"type": "text", "text": "Hello world"}]}
            }),
        ],
        search_items: vec![json!({
            "id": "m1", "kind": "MessageEvent", "source": "agent",
            "llm_message": {"role": "assistant",
                            "content": [{"type": "text", "text": "Hello world"}]}
        })],
        ..Default::default()
    };
    let stub = spawn_stub(script).await;
    let mut client = OpenHandsClient::new(stub_cfg(stub.port)).expect("client");
    let (tx, mut rx) = mpsc::channel(1024);
    let cancel = AtomicBool::new(false);
    let turn = client
        .run_turn(
            "hi",
            "turn-1",
            Path::new("/tmp/astrid-ws-stub"),
            &tx,
            &cancel,
            None,
        )
        .await
        .expect("turn completes");
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    let deltas: Vec<&String> = events
        .iter()
        .filter_map(|e| match e {
            Event::MessageDelta { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        deltas,
        vec!["Hel", "lo world"],
        "live deltas only; the complete message must be deduped: {deltas:?}"
    );
    assert_eq!(turn.answer.as_deref(), Some("Hello world"));
    // The auth frame carried the session key.
    let auth = stub
        .auth_frame
        .lock()
        .unwrap()
        .clone()
        .expect("the client must send the auth frame first");
    assert_eq!(auth["type"], "auth");
    assert_eq!(auth["session_api_key"], "stub-key");
    // The create payload still carries agent/workspace/skills/plugins.
    let created = stub
        .bodies_for("POST", "/api/conversations")
        .into_iter()
        .next()
        .expect("create recorded");
    assert_eq!(created["agent"]["kind"], "Agent");
    assert_eq!(created["workspace"]["kind"], "LocalWorkspace");
    assert!(created["agent"]["agent_context"]["skills"].is_array());
    assert!(created["plugins"].is_array());
}

/// A held action the user approves: the decision reaches the server with
/// the official payload, and the observation completes the tool.
#[tokio::test]
async fn bridged_approval_reaches_server_and_observation_completes() {
    std::env::set_var("ASTRID_TEST_OH_WS_KEY", "stub-key");
    let held = json!({
        "id": "a1", "kind": "ActionEvent", "source": "agent",
        "tool_name": "terminal", "tool_call_id": "c1",
        "action": {"command": "rm -rf /tmp/old"},
        "action_confirmation_status": "UNCONFIRMED",
        "security_risk": "HIGH"
    });
    let script = Script {
        ws_frames: vec![
            held,
            json!({
                "id": "o1", "kind": "ObservationEvent", "source": "environment",
                "tool_name": "terminal", "tool_call_id": "c1",
                "observation": {"content": [{"type": "text", "text": "removed"}]}
            }),
            json!({
                "id": "m2", "kind": "MessageEvent", "source": "agent",
                "llm_message": {"role": "assistant",
                                "content": [{"type": "text", "text": "Removed it."}]}
            }),
        ],
        ..Default::default()
    };
    let stub = spawn_stub(script).await;
    let mut client = OpenHandsClient::new(stub_cfg(stub.port)).expect("client");
    let (tx, mut rx) = mpsc::channel(1024);
    let cancel = AtomicBool::new(false);
    let turn = client
        .run_turn(
            "clean up",
            "turn-1",
            Path::new("/tmp/astrid-ws-stub"),
            &tx,
            &cancel,
            Some(allow_hook()),
        )
        .await
        .expect("turn completes");
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ApprovalRequested { tool, .. } if tool == "terminal"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ApprovalResolved { approved: true, .. }
    )));
    let confirms = stub.bodies_for("POST", "/events/respond_to_confirmation");
    assert_eq!(confirms.len(), 1, "one round-trip covers the batch");
    assert_eq!(confirms[0]["accept"], true, "official payload: {confirms:?}");
    assert!(confirms[0]["reason"].is_string());
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ToolCompleted { call_id, .. } if call_id == "c1"
    )));
    assert_eq!(turn.answer.as_deref(), Some("Removed it."));
}

/// A denied confirmation: exactly ONE tool.refused (our own denial dedupes
/// the server's UserRejectObservation) and an honest DENIED answer.
#[tokio::test]
async fn denied_confirmation_renders_one_refusal_and_honest_answer() {
    std::env::set_var("ASTRID_TEST_OH_WS_KEY", "stub-key");
    let held = json!({
        "id": "a1", "kind": "ActionEvent", "source": "agent",
        "tool_name": "terminal", "tool_call_id": "c1",
        "action": {"command": "rm -rf /"},
        "action_confirmation_status": "UNCONFIRMED",
        "security_risk": "HIGH"
    });
    let script = Script {
        ws_frames: vec![
            held,
            json!({
                "id": "r1", "kind": "ObservationEvent", "source": "environment",
                "tool_name": "terminal", "tool_call_id": "c1",
                "observation": {
                    "observation_type": "UserRejectObservation",
                    "content": [{"type": "text", "text": "user rejected"}]
                }
            }),
            json!({
                "id": "m3", "kind": "MessageEvent", "source": "agent",
                "llm_message": {"role": "assistant",
                                "content": [{"type": "text", "text": "DENIED: the request was rejected."}]}
            }),
        ],
        ..Default::default()
    };
    let stub = spawn_stub(script).await;
    let mut client = OpenHandsClient::new(stub_cfg(stub.port)).expect("client");
    let (tx, mut rx) = mpsc::channel(1024);
    let cancel = AtomicBool::new(false);
    let turn = client
        .run_turn(
            "clean up",
            "turn-1",
            Path::new("/tmp/astrid-ws-stub"),
            &tx,
            &cancel,
            Some(deny_hook()),
        )
        .await
        .expect("turn completes");
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    let refusals: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            Event::ToolRefused { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        refusals,
        vec!["c1"],
        "exactly one refusal: ours dedupes the server's UserRejectObservation"
    );
    assert!(!events.iter().any(|e| matches!(
        e,
        Event::ToolCompleted { call_id, .. } if call_id == "c1"
    )));
    let confirms = stub.bodies_for("POST", "/events/respond_to_confirmation");
    assert_eq!(confirms.len(), 1);
    assert_eq!(confirms[0]["accept"], false);
    assert!(
        turn.answer.as_deref().unwrap_or("").contains("DENIED"),
        "honest answer: {:?}",
        turn.answer
    );
}

/// A dead server fails honestly, naming openhands.
#[tokio::test]
async fn dead_server_fails_honestly_naming_openhands() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener); // nothing is listening there now
    let mut cfg = stub_cfg(port);
    cfg.timeout_secs = 5;
    let mut client = OpenHandsClient::new(cfg).expect("client");
    let (tx, _rx) = mpsc::channel(1024);
    let cancel = AtomicBool::new(false);
    let err = client
        .run_turn(
            "hi",
            "turn-1",
            Path::new("/tmp/astrid-ws-stub"),
            &tx,
            &cancel,
            None,
        )
        .await
        .expect_err("a dead server must fail the turn");
    assert!(
        err.to_string().contains("openhands"),
        "the error must name openhands: {err}"
    );
}

/// A 500-ing server: the failure text carries the HTTP status.
#[tokio::test]
async fn internal_error_carries_the_http_status() {
    std::env::set_var("ASTRID_TEST_OH_WS_KEY", "stub-key");
    let stub = spawn_stub(Script {
        fail_create_with_500: true,
        ..Default::default()
    })
    .await;
    let mut client = OpenHandsClient::new(stub_cfg(stub.port)).expect("client");
    let (tx, _rx) = mpsc::channel(1024);
    let cancel = AtomicBool::new(false);
    let err = client
        .run_turn(
            "hi",
            "turn-1",
            Path::new("/tmp/astrid-ws-stub"),
            &tx,
            &cancel,
            None,
        )
        .await
        .expect_err("a 500-ing server must fail the turn");
    assert!(
        err.to_string().contains("HTTP 500"),
        "the error must carry the HTTP status: {err}"
    );
}

/// A headless caller (no approval hook) is DENIED rather than hanging.
#[tokio::test]
async fn headless_caller_denies_a_held_action_instead_of_hanging() {
    std::env::set_var("ASTRID_TEST_OH_WS_KEY", "stub-key");
    let held = json!({
        "id": "a1", "kind": "ActionEvent", "source": "agent",
        "tool_name": "terminal", "tool_call_id": "c1",
        "action": {"command": "rm -rf /tmp/old"},
        "action_confirmation_status": "UNCONFIRMED",
        "security_risk": "HIGH"
    });
    let script = Script {
        ws_frames: vec![held],
        ..Default::default()
    };
    let stub = spawn_stub(script).await;
    let mut client = OpenHandsClient::new(stub_cfg(stub.port)).expect("client");
    let (tx, mut rx) = mpsc::channel(1024);
    let cancel = AtomicBool::new(false);
    let turn = client
        .run_turn(
            "clean up",
            "turn-1",
            Path::new("/tmp/astrid-ws-stub"),
            &tx,
            &cancel,
            None, // headless: no approval hook
        )
        .await
        .expect("must complete, not hang");
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    let confirms = stub.bodies_for("POST", "/events/respond_to_confirmation");
    assert_eq!(confirms.len(), 1);
    assert_eq!(confirms[0]["accept"], false, "headless denies: {confirms:?}");
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ToolRefused { call_id, .. } if call_id == "c1"
    )));
    assert!(!turn.cancelled);
}
