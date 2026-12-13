//! OpenHands agent-server backend.
//!
//! This replaces Astrid's native agentic layer (roster, skills index, MCP
//! client, plugin tools, ladder loop) with an OpenHands agent server. The
//! server owns the reasoning loop, tools, AgentSkills, MCP servers and
//! plugins; Astrid only sends a message, polls the event log, and maps
//! OpenHands events onto the TUI's event taxonomy.
//!
//! Secrets come from environment variables named in the config, or from key
//! files (env wins). The session key is never stored in `config.toml`.

use astrid_core::{
    now_iso, redact_args, Error, Event, OpenHandsConfig, Receipt, ReceiptStatus, Result, Risk,
};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use reqwest::Method;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

/// How the session answers an OpenHands action confirmation from Astrid's
/// approval UI (TUI row, Android popup). The hook receives (tool, details)
/// and resolves to the approve/deny decision, which is then sent back to
/// the server. BoxFuture keeps the client free of a dependency on the
/// tools crate's ApprovalSink while staying async end to end.
pub type ConfirmationHook = std::sync::Arc<
    dyn Fn(&str, &str) -> futures_util::future::BoxFuture<'static, bool> + Send + Sync,
>;

/// One completed OpenHands turn.
#[derive(Debug, Default)]
pub struct OpenHandsTurn {
    /// Last assistant message text seen in the turn.
    pub answer: Option<String>,
    pub cancelled: bool,
    /// Conversation error, if the server reported one.
    pub error: Option<String>,
    /// Distinct `llm_response_id`s — a proxy for model calls.
    pub model_calls: usize,
    pub events_seen: usize,
    /// #7: the live text the StreamingDeltaEvents already delivered, so
    /// the complete MessageEvent that follows is deduped against it and a
    /// stream that dies mid-message appends only the missing suffix.
    pub streamed: String,
    /// #7: actions the server is holding for confirmation, waiting for
    /// one respond_to_confirmation round-trip (the payload covers the
    /// whole batch). Internal turn state — `flush_pending` owns it.
    pub(crate) pending: Vec<PendingAction>,
    /// #7: call-ids we already rendered tool.refused for — our own denial
    /// dedupes the server's UserRejectObservation.
    pub refused: HashSet<String>,
}

/// One action the server is holding for confirmation (#7).
#[derive(Debug, Clone)]
struct PendingAction {
    action_id: String,
    tool: String,
    details: String,
    call_id: String,
}

/// Read a secret from the named env var, else from a key file. Returns
/// `Ok(None)` when neither source is configured. A configured file that
/// cannot be read is an error: falling back silently would hide a typo.
pub fn resolve_secret(
    env_name: &str,
    file: Option<&Path>,
    what: &str,
) -> Result<Option<String>> {
    if !env_name.trim().is_empty() {
        if let Ok(value) = std::env::var(env_name) {
            let value = value.trim();
            if !value.is_empty() {
                return Ok(Some(value.to_string()));
            }
        }
    }
    let Some(path) = file else {
        return Ok(None);
    };
    let raw = std::fs::read_to_string(path).map_err(|e| {
        Error::Config(format!(
            "openhands: read {what} key file {}: {e}",
            path.display()
        ))
    })?;
    let value = raw.trim();
    if value.is_empty() {
        return Err(Error::Config(format!(
            "openhands: {what} key file {} is empty",
            path.display()
        )));
    }
    Ok(Some(value.to_string()))
}

pub struct OpenHandsClient {
    cfg: OpenHandsConfig,
    http: reqwest::Client,
    session_key: Option<String>,
    conversation_id: Option<String>,
    seen: HashSet<String>,
    responses: HashSet<String>,
}

impl OpenHandsClient {
    pub fn new(cfg: OpenHandsConfig) -> Result<Self> {
        // Optional: an agent server started without OH_SESSION_API_KEYS_0
        // accepts unauthenticated calls, and the header must then be absent
        // (an empty value is not the same as no key).
        let session_key =
            resolve_secret(&cfg.session_api_key_env, cfg.session_api_key_file.as_deref(), "session")?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| Error::Provider(format!("openhands http client: {e}")))?;
        Ok(Self {
            cfg,
            http,
            session_key,
            conversation_id: None,
            seen: HashSet::new(),
            responses: HashSet::new(),
        })
    }

    /// `GET /server_info`: version + usable tools. Also proves the session
    /// key when the server requires one.
    pub async fn server_info(&self) -> Result<Value> {
        self.request(Method::GET, "/server_info", None).await
    }

    fn url(&self, path: &str) -> String {
        format!(
            "{}{}",
            self.cfg.base_url.trim_end_matches('/'),
            path
        )
    }

    async fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let mut req = self
            .http
            .request(method, self.url(path))
            .header("Accept", "application/json");
        if let Some(key) = &self.session_key {
            req = req.header("X-Session-API-Key", key);
        }
        if let Some(body) = body {
            req = req.json(&body);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| Error::Provider(format!("openhands request {path}: {e}")))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| Error::Provider(format!("openhands body {path}: {e}")))?;
        if !status.is_success() {
            let detail: String = text.chars().take(400).collect();
            return Err(Error::Provider(format!(
                "openhands {path} -> HTTP {status}: {detail}"
            )));
        }
        if text.trim().is_empty() {
            Ok(Value::Null)
        } else {
            serde_json::from_str(&text)
                .map_err(|e| Error::Provider(format!("openhands {path}: bad json: {e}")))
        }
    }

    /// Create the conversation on first use. The OpenHands agent owns tools,
    /// skills, MCP servers and plugins from this point on.
    async fn ensure_conversation(&mut self, workspace: &Path) -> Result<String> {
        if let Some(id) = &self.conversation_id {
            return Ok(id.clone());
        }
        let llm_key = resolve_secret(
            &self.cfg.llm_api_key_env,
            self.cfg.llm_api_key_file.as_deref(),
            "LLM",
        )?;
        let mut llm = json!({ "model": self.cfg.model });
        if let Some(key) = llm_key {
            llm["api_key"] = json!(key);
        }
        if let Some(base) = &self.cfg.llm_base_url {
            llm["base_url"] = json!(base);
        }

        let tools: Vec<Value> = self
            .cfg
            .tools
            .iter()
            .map(|name| json!({ "name": name, "params": {} }))
            .collect();
        let skills = load_skills(&self.cfg.skills)?;
        let plugins: Vec<Value> = self
            .cfg
            .plugins
            .iter()
            .map(|p| json!({ "source": p }))
            .collect();

        let agent = json!({
            "kind": "Agent",
            "llm": llm,
            "tools": tools,
            "mcp_config": self.cfg.mcp_servers,
            "agent_context": {
                "skills": skills,
                "load_user_skills": self.cfg.load_user_skills,
            },
        });
        let body = json!({
            "agent": agent,
            "workspace": {
                "kind": "LocalWorkspace",
                "working_dir": self.cfg.workspace.clone().unwrap_or_else(|| workspace.to_path_buf()),
            },
            "confirmation_policy": { "kind": self.cfg.confirmation_policy },
            "plugins": plugins,
            "max_iterations": self.cfg.max_iterations,
        });

        let resp = self
            .request(Method::POST, "/api/conversations", Some(body))
            .await?;
        let id = resp
            .get("id")
            .and_then(Value::as_str)
            .or_else(|| resp.get("conversation_id").and_then(Value::as_str))
            .ok_or_else(|| {
                Error::Provider("openhands: conversation response has no id".to_string())
            })?
            .to_string();
        tracing::info!(conversation = %id, "openhands conversation started");
        self.conversation_id = Some(id.clone());
        Ok(id)
    }

    async fn send_message(&self, id: &str, text: &str) -> Result<()> {
        self.request(
            Method::POST,
            &format!("/api/conversations/{id}/events"),
            Some(json!({
                "role": "user",
                "content": [{ "type": "text", "text": text }],
                "run": true,
            })),
        )
        .await
        .map(|_| ())
    }

    async fn status(&self, id: &str) -> Result<String> {
        let v = self
            .request(Method::GET, &format!("/api/conversations/{id}"), None)
            .await?;
        Ok(v.get("execution_status")
            .or_else(|| v.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string())
    }

    async fn new_events(&mut self, id: &str) -> Result<Vec<Value>> {
        let v = self
            .request(
                Method::GET,
                &format!("/api/conversations/{id}/events/search?limit=200"),
                None,
            )
            .await?;
        let mut items: Vec<Value> = v
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        items.sort_by(|a, b| {
            a.get("timestamp")
                .and_then(Value::as_str)
                .unwrap_or("")
                .cmp(b.get("timestamp").and_then(Value::as_str).unwrap_or(""))
        });
        let mut fresh = Vec::new();
        for item in items {
            let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
            if id.is_empty() || !self.seen.insert(id.to_string()) {
                continue;
            }
            fresh.push(item);
        }
        Ok(fresh)
    }

    /// Run one user message through OpenHands, streaming mapped events into
    /// `tx`. `approvals` answers the server's action confirmations from
    /// Astrid's approval UI and sends the decision back (#7). Returns the
    /// final answer and any conversation error.
    /// The turn pipeline's honest needs: message, ids, I/O. Splitting it
    /// into builder methods would hide what a turn actually passes.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_turn(
        &mut self,
        text: &str,
        turn_id: &str,
        workspace: &Path,
        tx: &mpsc::Sender<Event>,
        cancel: &AtomicBool,
        approvals: Option<ConfirmationHook>,
    ) -> Result<OpenHandsTurn> {
        let id = self.ensure_conversation(workspace).await?;
        self.send_message(&id, text).await?;

        let deadline = Instant::now() + Duration::from_secs(self.cfg.timeout_secs.max(1));
        let poll = Duration::from_millis(self.cfg.poll_interval_ms.max(50));
        let mut out = OpenHandsTurn::default();
        let mut terminal_polls = 0u8;

        // #7 streaming: subscribe to the WebSocket event stream first —
        // the official live path — for token-level liveness instead of
        // waiting for a poll tick. A missing or failed stream (older agent
        // server, wss-only deployment, stream dies mid-turn) falls back to
        // the events/search polling sweep, which alone still yields
        // per-event updates.
        if let Err(e) = self
            .stream_events(&id, turn_id, tx, cancel, &deadline, &mut out, &approvals)
            .await
        {
            tracing::debug!("openhands: event stream unavailable, polling only: {e}");
        }
        if cancel.load(Ordering::SeqCst) {
            let _ = self
                .request(
                    Method::POST,
                    &format!("/api/conversations/{id}/pause"),
                    None,
                )
                .await;
            out.cancelled = true;
            return Ok(out);
        }

        loop {
            if cancel.load(Ordering::SeqCst) {
                let _ = self
                    .request(
                        Method::POST,
                        &format!("/api/conversations/{id}/pause"),
                        None,
                    )
                    .await;
                out.cancelled = true;
                return Ok(out);
            }
            if Instant::now() >= deadline {
                out.error = Some(format!(
                    "openhands turn timed out after {}s",
                    self.cfg.timeout_secs
                ));
                return Ok(out);
            }

            for raw in self.new_events(&id).await? {
                self.absorb_event(&raw, turn_id, tx, &mut out).await?;
            }
            // The sweep found everything the server has so far: answer any
            // actions it is still holding for confirmation (#7), in one
            // respond_to_confirmation round-trip.
            self.flush_pending(&id, tx, &mut out, &approvals).await;
            out.model_calls = self.responses.len();

            let status = self.status(&id).await?;
            match status.as_str() {
                "idle" | "finished" | "stopped" => terminal_polls += 1,
                "error" => {
                    if out.error.is_none() {
                        out.error = Some("openhands conversation errored".to_string());
                    }
                    return Ok(out);
                }
                _ => terminal_polls = 0,
            }
            // Two terminal polls catch events written between the status read
            // and the final event fetch.
            if terminal_polls >= 2 {
                return Ok(out);
            }
            tokio::time::sleep(poll).await;
        }
    }

    /// One raw server event: count it, map it, forward it — and when it is
    /// an action awaiting confirmation, ask Astrid's approval UI and send
    /// the decision back to the server (#7).
    async fn absorb_event(
        &mut self,
        raw: &Value,
        turn_id: &str,
        tx: &mpsc::Sender<Event>,
        out: &mut OpenHandsTurn,
    ) -> Result<()> {
        out.events_seen += 1;
        if let Some(response_id) = raw
            .get("llm_response_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            self.responses.insert(response_id.to_string());
        }
        if raw.get("kind").and_then(Value::as_str) == Some("ConversationErrorEvent") {
            let code = raw.get("code").and_then(Value::as_str).unwrap_or("error");
            let detail = raw.get("detail").and_then(Value::as_str).unwrap_or("");
            out.error = Some(format!("{code}: {detail}"));
        }

        // #7 live token deltas: content streams to the UI the moment the
        // server emits it; reasoning_content streams as ThinkingDelta. The
        // deltas accumulate into `out.streamed` so the complete
        // MessageEvent that follows can be deduped against them.
        if raw.get("kind").and_then(Value::as_str) == Some("StreamingDeltaEvent") {
            out.events_seen += 1;
            if let Some(content) = raw.get("content").and_then(Value::as_str) {
                if !content.is_empty() {
                    out.streamed.push_str(content);
                    out.answer = Some(out.streamed.clone());
                    let _ = tx
                        .send(Event::MessageDelta {
                            turn_id: turn_id.to_string(),
                            text: content.to_string(),
                        })
                        .await;
                }
            }
            if let Some(reasoning) = raw.get("reasoning_content").and_then(Value::as_str) {
                if !reasoning.is_empty() {
                    let _ = tx
                        .send(Event::ThinkingDelta {
                            turn_id: turn_id.to_string(),
                            text: reasoning.to_string(),
                        })
                        .await;
                }
            }
            return Ok(());
        }

        // #7 approval bridge, phase 1: an ActionEvent the server is holding
        // surfaces later as approval.requested — answered in one
        // respond_to_confirmation round-trip by flush_pending(), whose
        // official payload covers the whole pending batch.
        if raw.get("kind").and_then(Value::as_str) == Some("ActionEvent")
            && raw.get("action_confirmation_status").and_then(Value::as_str)
                == Some("UNCONFIRMED")
        {
            let action_id = raw
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let tool = raw
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or("action")
                .to_string();
            let action = raw.get("action").cloned().unwrap_or(Value::Null);
            let details = serde_json::to_string(&redact_args(&action)).unwrap_or_default();
            let call_id = raw
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("openhands-call")
                .to_string();
            out.pending.push(PendingAction {
                action_id,
                tool,
                details,
                call_id,
            });
        }

        // #7 a rejection the server reports back: exactly one tool.refused.
        // Our own denial in flush_pending() already rendered the refusal, so
        // the UserRejectObservation the server then emits must not repeat it.
        if is_user_rejection(raw) {
            let call_id = raw
                .get("tool_call_id")
                .and_then(Value::as_str)
                .or_else(|| raw.get("id").and_then(Value::as_str))
                .unwrap_or("openhands-call")
                .to_string();
            if !out.refused.contains(&call_id) {
                out.refused.insert(call_id.clone());
                let tool = raw
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .unwrap_or("action")
                    .to_string();
                let _ = tx
                    .send(Event::ToolRefused {
                        call_id,
                        tool,
                        reason: "user rejected".to_string(),
                    })
                    .await;
            }
            return Ok(());
        }

        if let Some(ev) = map_event(raw, turn_id) {
            if let Event::MessageDelta { text, .. } = &ev {
                // #7: the complete message is NOT re-emitted when the
                // deltas already delivered its text; a stream that died
                // mid-message appends only the missing suffix.
                let streamed = out.streamed.as_str();
                if !streamed.is_empty() {
                    if streamed.starts_with(text.as_str()) {
                        return Ok(()); // deltas already delivered all of it
                    }
                    if let Some(suffix) = text.strip_prefix(streamed) {
                        let suffix = suffix.to_string();
                        if suffix.is_empty() {
                            return Ok(());
                        }
                        out.answer = Some(text.clone());
                        let _ = tx
                            .send(Event::MessageDelta {
                                turn_id: turn_id.to_string(),
                                text: suffix,
                            })
                            .await;
                        return Ok(());
                    }
                }
                out.answer = Some(text.clone());
            }
            let _ = tx.send(ev).await;
        }
        Ok(())
    }

    /// #7 phase 2 of the approval bridge: every held action surfaces as
    /// approval.requested through the same TUI row / Android popup that
    /// answers native tools; the batch decision goes back in ONE
    /// respond_to_confirmation round-trip with the official payload
    /// `{"accept": bool, "reason": str}`. A headless caller with no sink
    /// is DENIED rather than hanging.
    async fn flush_pending(
        &mut self,
        conversation_id: &str,
        tx: &mpsc::Sender<Event>,
        out: &mut OpenHandsTurn,
        approvals: &Option<ConfirmationHook>,
    ) {
        if out.pending.is_empty() {
            return;
        }
        let batch = std::mem::take(&mut out.pending);
        let mut accept = true;
        for action in &batch {
            let _ = tx
                .send(Event::ApprovalRequested {
                    approval_id: action.action_id.clone(),
                    tool: action.tool.clone(),
                    details: action.details.clone(),
                })
                .await;
            let approved = match approvals {
                Some(hook) => hook(&action.tool, &action.details).await,
                // Headless: deny rather than hang.
                None => false,
            };
            accept = accept && approved;
            let _ = tx
                .send(Event::ApprovalResolved {
                    approval_id: action.action_id.clone(),
                    approved,
                })
                .await;
            if !approved {
                out.refused.insert(action.call_id.clone());
                let _ = tx
                    .send(Event::ToolRefused {
                        call_id: action.call_id.clone(),
                        tool: action.tool.clone(),
                        reason: "confirmation rejected".to_string(),
                    })
                    .await;
            }
        }
        let body = json!({
            "accept": accept,
            "reason": if accept { "approved in Astrid" } else { "rejected in Astrid" },
        });
        let _ = self
            .request(
                Method::POST,
                &format!(
                    "/api/conversations/{conversation_id}/events/respond_to_confirmation"
                ),
                Some(body),
            )
            .await;
    }

    /// Subscribe to the conversation's WebSocket event stream — the
    /// official live path (#7): `GET /sockets/events/{id}`, the auth frame
    /// `{"type":"auth","session_api_key":...}` first when a key is
    /// configured, then one JSON event per text frame, absorbed exactly
    /// like a polled event with held actions answered after each frame.
    /// The server closing the stream (or any failure) simply returns: the
    /// events/search sweep in run_turn remains the floor, so older agent
    /// servers without a stream keep working. A stream that dies
    /// mid-message is healed by the sweep — the complete MessageEvent
    /// appends only the missing suffix. Plain TCP only (http base URLs):
    /// an https-only deployment answers through the polling sweep too.
    #[allow(clippy::too_many_arguments)]
    async fn stream_events(
        &mut self,
        conversation_id: &str,
        turn_id: &str,
        tx: &mpsc::Sender<Event>,
        cancel: &AtomicBool,
        deadline: &Instant,
        out: &mut OpenHandsTurn,
        approvals: &Option<ConfirmationHook>,
    ) -> Result<()> {
        let base = self.cfg.base_url.trim_end_matches('/');
        let stripped = base.strip_prefix("http://").ok_or_else(|| {
            Error::Provider(
                "openhands stream: wss (TLS) live stream not supported; polling only".to_string(),
            )
        })?;
        let host_port = stripped.split('/').next().unwrap_or(stripped);
        let (host, port) = match host_port.rsplit_once(':') {
            Some((h, p)) => {
                let port: u16 = p.parse().map_err(|_| {
                    Error::Provider(format!("openhands stream: bad port in {host_port}"))
                })?;
                (h.to_string(), port)
            }
            None => (host_port.to_string(), 80),
        };

        let mut sock = tokio::time::timeout(
            Duration::from_secs(5),
            TcpStream::connect((host.as_str(), port)),
        )
        .await
        .map_err(|_| Error::Provider("openhands stream: connect timed out".to_string()))?
        .map_err(|e| Error::Provider(format!("openhands stream: {e}")))?;

        // By-hand RFC 6455 handshake: a 16-byte nonce, base64; the server
        // proves itself with the SHA-1 accept token.
        let key = B64.encode(ws_nonce());
        let req = format!(
            "GET /sockets/events/{conversation_id} HTTP/1.1\r\n\
             Host: {host_port}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {key}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        sock.write_all(req.as_bytes())
            .await
            .map_err(|e| Error::Provider(format!("openhands stream: write handshake: {e}")))?;
        let mut head: Vec<u8> = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let n = tokio::time::timeout(Duration::from_secs(5), sock.read(&mut byte))
                .await
                .map_err(|_| {
                    Error::Provider("openhands stream: handshake timed out".to_string())
                })?
                .map_err(|e| {
                    Error::Provider(format!("openhands stream: read handshake: {e}"))
                })?;
            if n == 0 {
                return Err(Error::Provider(
                    "openhands stream: closed during handshake".to_string(),
                ));
            }
            head.push(byte[0]);
            if head.ends_with(b"\r\n\r\n") {
                break;
            }
            if head.len() > 8192 {
                return Err(Error::Provider(
                    "openhands stream: oversized handshake head".to_string(),
                ));
            }
        }
        let head = String::from_utf8_lossy(&head).to_string();
        if !head.starts_with("HTTP/1.1 101") && !head.starts_with("HTTP/1.0 101") {
            return Err(Error::Provider(format!(
                "openhands stream: not upgraded: {}",
                head.lines().next().unwrap_or("")
            )));
        }
        let accept = head
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("sec-websocket-accept")
                    .then(|| v.trim().to_string())
            })
            .ok_or_else(|| {
                Error::Provider("openhands stream: no accept token".to_string())
            })?;
        let mut hasher = Sha1::new();
        hasher.update(key.as_bytes());
        hasher.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
        let expected = B64.encode(hasher.finalize());
        if accept != expected {
            return Err(Error::Provider(
                "openhands stream: accept token mismatch".to_string(),
            ));
        }

        // The auth frame: client frames are always masked (RFC 6455 §5.3).
        if let Some(session_key) = &self.session_key {
            let auth = json!({"type": "auth", "session_api_key": session_key});
            let frame = ws_client_frame(0x1, auth.to_string().as_bytes());
            sock.write_all(&frame)
                .await
                .map_err(|e| Error::Provider(format!("openhands stream: auth frame: {e}")))?;
        }

        let mut msg_buf: Vec<u8> = Vec::new(); // accumulates a fragmented message
        loop {
            if cancel.load(Ordering::SeqCst) || Instant::now() >= *deadline {
                return Ok(());
            }
            let frame = match tokio::time::timeout(
                Duration::from_secs(5),
                ws_read_frame(&mut sock),
            )
            .await
            {
                // Five quiet seconds: re-check cancel/deadline, then keep
                // waiting — the stream is quiet, not dead.
                Err(_) => continue,
                Ok(Err(e)) => return Err(e),
                Ok(Ok(f)) => f,
            };
            match frame.opcode {
                // Server closed the stream: answer close, then let the
                // polling sweep take over.
                0x8 => {
                    let _ = sock.write_all(&ws_client_frame(0x8, &[])).await;
                    return Ok(());
                }
                0x9 => {
                    // Ping: answer with a pong, masked like every client frame.
                    let _ = sock.write_all(&ws_client_frame(0xA, &frame.payload)).await;
                    continue;
                }
                0xA => continue, // unsolicited pong: ignore
                0x0 => {
                    // Continuation of a fragmented message.
                    msg_buf.extend_from_slice(&frame.payload);
                    if !frame.fin {
                        continue;
                    }
                }
                _ => {
                    if !frame.fin {
                        msg_buf = frame.payload;
                        continue;
                    }
                    msg_buf = frame.payload;
                }
            }
            let payload = String::from_utf8_lossy(&msg_buf).to_string();
            match serde_json::from_str::<Value>(&payload) {
                Ok(raw) => {
                    let id = raw.get("id").and_then(Value::as_str).unwrap_or_default();
                    if !id.is_empty() && !self.seen.insert(id.to_string()) {
                        continue; // the REST sweep may already have delivered it
                    }
                    self.absorb_event(&raw, turn_id, tx, out).await?;
                    // Answer any actions the frames just held.
                    self.flush_pending(conversation_id, tx, out, approvals).await;
                }
                Err(_) => tracing::debug!("openhands stream: unparseable frame"),
            }
        }
    }
}

/// The server's echo of a rejected action: a UserRejectObservation in any
/// of the shapes the agent server emits. It maps to tool.refused — unless
/// our own denial already rendered the refusal for that call (#7).
fn is_user_rejection(raw: &Value) -> bool {
    let kind = raw.get("kind").and_then(Value::as_str).unwrap_or("");
    if kind == "UserRejectObservation" {
        return true;
    }
    if kind == "ObservationEvent" {
        if let Some(obs) = raw.get("observation") {
            for key in ["type", "observation_type", "class", "kind"] {
                if obs.get(key).and_then(Value::as_str) == Some("UserRejectObservation") {
                    return true;
                }
            }
        }
        if raw.get("tool_name").and_then(Value::as_str) == Some("user_reject") {
            return true;
        }
    }
    false
}

/// A decoded server frame (server -> client, unmasked).
struct WsFrame {
    fin: bool,
    opcode: u8,
    payload: Vec<u8>,
}

/// Read one full WebSocket frame from the socket. A masked server frame
/// is tolerated (unmasked per spec, but we decode it anyway).
async fn ws_read_frame(sock: &mut TcpStream) -> Result<WsFrame> {
    macro_rules! rd {
        ($n:expr, $what:literal) => {{
            let mut buf = vec![0u8; $n];
            sock.read_exact(&mut buf).await.map_err(|e| {
                Error::Provider(format!("openhands stream: {}: {e}", $what))
            })?;
            buf
        }};
    }
    let header = rd!(2, "read frame header");
    let fin = header[0] & 0x80 != 0;
    let opcode = header[0] & 0x0F;
    let masked = header[1] & 0x80 != 0;
    let len7 = header[1] & 0x7F;
    let len: u64 = match len7 {
        126 => {
            let b = rd!(2, "read frame len16");
            u16::from_be_bytes([b[0], b[1]]) as u64
        }
        127 => {
            let b = rd!(8, "read frame len64");
            let mut a = [0u8; 8];
            a.copy_from_slice(&b);
            u64::from_be_bytes(a)
        }
        n => n as u64,
    };
    let mask = if masked {
        let b = rd!(4, "read frame mask");
        Some([b[0], b[1], b[2], b[3]])
    } else {
        None
    };
    let mut payload = rd!(len as usize, "read frame payload");
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    Ok(WsFrame { fin, opcode, payload })
}

/// Build a masked client frame (RFC 6455 §5.3: every client frame is
/// masked). The nonce is process-unique, not a security token.
fn ws_client_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let raw = ws_nonce();
    let mask = [raw[0], raw[1], raw[2], raw[3]];
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | opcode); // FIN + opcode
    if payload.len() < 126 {
        out.push(0x80 | payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        out.push(0x80 | 126);
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out
}

/// 16 handshake-nonce bytes: time and a process-unique counter. Only ever
/// used inside the Sec-WebSocket-Key.
fn ws_nonce() -> [u8; 16] {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let c = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&t.to_be_bytes());
    out[8..].copy_from_slice(&(c ^ t.rotate_left(17)).to_be_bytes());
    out
}

/// Map one OpenHands event to Astrid's event taxonomy. Unknown kinds are
/// ignored (the conversation state log carries many bookkeeping events).
fn map_event(raw: &Value, turn_id: &str) -> Option<Event> {
    match raw.get("kind").and_then(Value::as_str)? {
        "MessageEvent" => {
            let role = raw
                .pointer("/llm_message/role")
                .and_then(Value::as_str)
                .unwrap_or("");
            if role != "assistant" {
                return None;
            }
            let text = message_text(raw);
            if text.is_empty() {
                return None;
            }
            Some(Event::MessageDelta {
                turn_id: turn_id.to_string(),
                text,
            })
        }
        "ActionEvent" => {
            let tool = raw
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or("action")
                .to_string();
            let call_id = raw
                .get("tool_call_id")
                .and_then(Value::as_str)
                .or_else(|| raw.get("id").and_then(Value::as_str))
                .unwrap_or("openhands-call")
                .to_string();
            let args = raw.get("action").cloned().unwrap_or(Value::Null);
            // #7: the receipt carries the server's own risk grade
            // (LOW -> safe, MEDIUM -> medium, HIGH/absent/unknown -> high).
            let risk = match raw.get("security_risk").and_then(Value::as_str) {
                Some("LOW") => Risk::Safe,
                Some("MEDIUM") => Risk::Medium,
                _ => Risk::High,
            };
            Some(Event::ToolStarted {
                receipt: Receipt {
                    call_id,
                    tool,
                    risk,
                    args_json: redact_args(&args).to_string(),
                    started_at: raw
                        .get("timestamp")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(now_iso),
                    duration_ms: 0,
                    status: ReceiptStatus::Started,
                },
            })
        }
        "ObservationEvent" => {
            let tool = raw
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or("action")
                .to_string();
            let call_id = raw
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("openhands-call")
                .to_string();
            let preview = observation_text(raw);
            let failed = raw
                .pointer("/observation/is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if failed {
                Some(Event::ToolFailed {
                    call_id,
                    tool,
                    error: preview,
                    duration_ms: 0,
                })
            } else {
                Some(Event::ToolCompleted {
                    call_id,
                    tool,
                    result_preview: preview,
                    duration_ms: 0,
                })
            }
        }
        "AgentErrorEvent" => Some(Event::ToolFailed {
            call_id: raw
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("openhands-call")
                .to_string(),
            tool: raw
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or("agent")
                .to_string(),
            error: raw
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("agent error")
                .to_string(),
            duration_ms: 0,
        }),
        _ => None,
    }
}

fn message_text(raw: &Value) -> String {
    let content = raw
        .pointer("/llm_message/content")
        .or_else(|| raw.get("content"));
    let mut out = String::new();
    if let Some(items) = content.and_then(Value::as_array) {
        for item in items {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                out.push_str(text);
            }
        }
    } else if let Some(text) = content.and_then(Value::as_str) {
        out.push_str(text);
    }
    out
}

fn observation_text(raw: &Value) -> String {
    if let Some(items) = raw
        .pointer("/observation/content")
        .and_then(Value::as_array)
    {
        let mut out = String::new();
        for item in items {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                out.push_str(text);
            }
        }
        if !out.is_empty() {
            return out.chars().take(400).collect();
        }
    }
    let body = raw
        .get("observation")
        .cloned()
        .unwrap_or(Value::Null)
        .to_string();
    body.chars().take(400).collect()
}

/// Read AgentSkills from `SKILL.md` files or directories holding one.
fn load_skills(paths: &[PathBuf]) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for path in paths {
        let file = if path.is_dir() {
            path.join("SKILL.md")
        } else {
            path.clone()
        };
        let raw = std::fs::read_to_string(&file)
            .map_err(|e| Error::Provider(format!("openhands: skill {}: {e}", file.display())))?;
        let (frontmatter_name, body) = split_frontmatter(&raw);
        let name = frontmatter_name.unwrap_or_else(|| {
            if file.file_name().and_then(|n| n.to_str()) == Some("SKILL.md") {
                file.parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
            } else {
                file.file_stem().map(|n| n.to_string_lossy().to_string())
            }
            .unwrap_or_else(|| "skill".to_string())
        });
        out.push(json!({
            "name": name,
            "content": body,
            "source": file.display().to_string(),
            "is_agentskills_format": true,
            "trigger": Value::Null,
        }));
    }
    Ok(out)
}

/// Split `---` YAML frontmatter; returns the `name:` scalar and the body.
fn split_frontmatter(raw: &str) -> (Option<String>, String) {
    let rest = raw
        .strip_prefix("---")
        .and_then(|r| r.strip_prefix("\r\n").or_else(|| r.strip_prefix('\n')));
    let Some(rest) = rest else {
        return (None, raw.to_string());
    };
    let Some(end) = rest.find("\n---") else {
        return (None, raw.to_string());
    };
    let header = &rest[..end];
    let body = rest[end + 4..]
        .trim_start_matches(['\n', '\r'])
        .to_string();
    let name = header.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "name").then(|| {
            value
                .trim()
                .trim_matches(['"', '\''])
                .to_string()
        })
    });
    (name, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_builds_without_a_session_key() {
        // A default agent server has auth off; no key must not be an error.
        let cfg = OpenHandsConfig {
            session_api_key_env: "ASTRID_TEST_SESSION_KEY_UNSET".to_string(),
            session_api_key_file: None,
            ..OpenHandsConfig::default()
        };
        std::env::remove_var("ASTRID_TEST_SESSION_KEY_UNSET");
        let client = OpenHandsClient::new(cfg).expect("no session key is legal");
        assert!(client.session_key.is_none());
    }

    #[test]
    fn maps_assistant_message_to_delta() {
        let raw = json!({
            "id": "e1",
            "kind": "MessageEvent",
            "source": "agent",
            "llm_message": {
                "role": "assistant",
                "content": [{"type": "text", "text": "hello"}]
            }
        });
        match map_event(&raw, "turn-1") {
            Some(Event::MessageDelta { text, turn_id }) => {
                assert_eq!(text, "hello");
                assert_eq!(turn_id, "turn-1");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn maps_tool_call_and_observation() {
        let action = json!({
            "id": "a1", "kind": "ActionEvent", "source": "agent",
            "tool_name": "terminal", "tool_call_id": "c1",
            "action": {"command": "ls"}
        });
        match map_event(&action, "t") {
            Some(Event::ToolStarted { receipt }) => {
                assert_eq!(receipt.tool, "terminal");
                assert_eq!(receipt.call_id, "c1");
                assert!(receipt.args_json.contains("ls"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        let obs = json!({
            "id": "o1", "kind": "ObservationEvent", "source": "environment",
            "tool_name": "terminal", "tool_call_id": "c1",
            "observation": {"content": [{"type": "text", "text": "file.txt"}]}
        });
        match map_event(&obs, "t") {
            Some(Event::ToolCompleted {
                result_preview,
                call_id,
                ..
            }) => {
                assert_eq!(result_preview, "file.txt");
                assert_eq!(call_id, "c1");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn ignores_system_prompt_and_unknown_events() {
        let sys = json!({
            "id": "s1", "kind": "MessageEvent", "source": "agent",
            "llm_message": {"role": "system", "content": [{"type": "text", "text": "prompt"}]}
        });
        assert!(map_event(&sys, "t").is_none());
        assert!(map_event(&json!({"id": "x", "kind": "ConversationStateUpdateEvent"}), "t").is_none());
    }

    #[test]
    fn loads_skill_from_directory() {
        let dir = std::env::temp_dir().join(format!("astrid-oh-skill-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "# Demo\nbody").unwrap();
        let skills = load_skills(std::slice::from_ref(&dir)).unwrap();
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0]["content"], "# Demo\nbody");
        assert_eq!(skills[0]["is_agentskills_format"], true);
        assert_eq!(
            skills[0]["source"],
            dir.join("SKILL.md").display().to_string()
        );
        assert!(skills[0]["name"].as_str().unwrap().starts_with("astrid-oh-skill-"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn splits_frontmatter_and_names_skill() {
        let dir = std::env::temp_dir().join(format!("astrid-oh-fm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            "---\nname: demo-skill\ndescription: test\n---\n# Body\n",
        )
        .unwrap();
        let skills = load_skills(std::slice::from_ref(&dir)).unwrap();
        assert_eq!(skills[0]["name"], "demo-skill");
        assert_eq!(skills[0]["content"], "# Body\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_skill_is_an_error() {
        let missing = std::env::temp_dir().join("astrid-oh-no-such-skill");
        assert!(load_skills(&[missing]).is_err());
    }

    fn key_file(name: &str, body: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("astrid-oh-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("key");
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn secret_from_file_is_trimmed() {
        std::env::remove_var("ASTRID_TEST_UNSET_KEY");
        let path = key_file("trim", "  sk-file-secret\n");
        let got = resolve_secret("ASTRID_TEST_UNSET_KEY", Some(&path), "session").unwrap();
        assert_eq!(got.as_deref(), Some("sk-file-secret"));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn empty_or_missing_key_file_is_an_error() {
        std::env::remove_var("ASTRID_TEST_UNSET_KEY");
        let empty = key_file("empty", " \n");
        assert!(resolve_secret("ASTRID_TEST_UNSET_KEY", Some(&empty), "session").is_err());
        std::fs::remove_dir_all(empty.parent().unwrap()).unwrap();

        let missing = std::env::temp_dir().join("astrid-oh-no-such-key");
        assert!(resolve_secret("ASTRID_TEST_UNSET_KEY", Some(&missing), "session").is_err());
    }

    #[test]
    fn no_secret_source_returns_none() {
        std::env::remove_var("ASTRID_TEST_UNSET_KEY");
        assert!(resolve_secret("ASTRID_TEST_UNSET_KEY", None, "session")
            .unwrap()
            .is_none());
    }
}
