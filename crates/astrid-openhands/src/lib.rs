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
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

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
    /// `tx`. Returns the final answer and any conversation error.
    pub async fn run_turn(
        &mut self,
        text: &str,
        turn_id: &str,
        workspace: &Path,
        tx: &mpsc::Sender<Event>,
        cancel: &AtomicBool,
    ) -> Result<OpenHandsTurn> {
        let id = self.ensure_conversation(workspace).await?;
        self.send_message(&id, text).await?;

        let deadline = Instant::now() + Duration::from_secs(self.cfg.timeout_secs.max(1));
        let poll = Duration::from_millis(self.cfg.poll_interval_ms.max(50));
        let mut out = OpenHandsTurn::default();
        let mut terminal_polls = 0u8;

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
                if let Some(ev) = map_event(&raw, turn_id) {
                    if let Event::MessageDelta { text, .. } = &ev {
                        out.answer = Some(text.clone());
                    }
                    let _ = tx.send(ev).await;
                }
            }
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
            Some(Event::ToolStarted {
                receipt: Receipt {
                    call_id,
                    tool,
                    risk: Risk::High,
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
        let skills = load_skills(&[dir.clone()]).unwrap();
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
        let skills = load_skills(&[dir.clone()]).unwrap();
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
