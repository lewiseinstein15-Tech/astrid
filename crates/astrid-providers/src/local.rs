//! The on-device rung: a tiny GGUF model served in-process, no network.
//!
//! The model is loaded on the first turn (a second or two for 270–490 MB) and
//! then kept resident. Generation is CPU-bound, so it runs on the blocking
//! pool behind a mutex — one reply at a time, like a real local model.

use crate::chat::{ChatRequest, ChatResponse, Provider, StreamItem, ToolSpec, Usage};
use crate::protocol::{RungProtocol, HERMES_TOOL_PROTOCOL_PROMPT, TEXT_TOOL_PROTOCOL_PROMPT};
use astrid_core::{Error, Result};
use astrid_local_llm::{
    chat_template, chatml_prompt, render_chat, GenOutput, LocalEngine, TextGen, TurnRole,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Rung id shown in receipts and the settings list.
pub const LOCAL_RUNG_ID: &str = "on-device";

/// Prompt characters kept from the transcript (~4 chars per token). Older
/// turns are dropped rather than truncated mid-message.
const PROMPT_CHAR_BUDGET: usize = 12_000;

type Engine = Arc<Mutex<Option<Box<dyn TextGen>>>>;
type Loader = Arc<dyn Fn() -> Result<Box<dyn TextGen>> + Send + Sync>;

/// One loaded engine per model file, shared process-wide. The settings
/// screen warms the model through a provider of its own; without this the
/// ladder's provider would still pay the load inside the first turn.
fn shared_engine(gguf: &Path) -> Engine {
    static ENGINES: std::sync::OnceLock<Mutex<std::collections::HashMap<PathBuf, Engine>>> =
        std::sync::OnceLock::new();
    let map = ENGINES.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(map.entry(gguf.to_path_buf()).or_default())
}

pub struct LocalProvider {
    gguf: PathBuf,
    tokenizer: PathBuf,
    max_tokens: usize,
    temperature: f32,
    protocol: RungProtocol,
    /// The model's own chat template, when the GGUF carries one. Rendering it
    /// is the difference between a tool call and a plausible-looking guess.
    template: Option<String>,
    engine: Engine,
    load: Loader,
}

impl LocalProvider {
    pub fn new(
        gguf: impl Into<PathBuf>,
        tokenizer: impl Into<PathBuf>,
        n_ctx: u32,
        max_tokens: u32,
        temperature: f32,
        protocol: RungProtocol,
    ) -> Self {
        let gguf = gguf.into();
        let tokenizer = tokenizer.into();
        let (load_gguf, load_tokenizer) = (gguf.clone(), tokenizer.clone());
        let engine = shared_engine(&gguf);
        let template = chat_template(&gguf).ok().flatten();
        Self {
            gguf,
            tokenizer,
            max_tokens: max_tokens.clamp(16, 2048) as usize,
            temperature,
            protocol,
            template,
            engine,
            load: Arc::new(move || {
                Ok(Box::new(LocalEngine::load(
                    &load_gguf,
                    &load_tokenizer,
                    n_ctx,
                )?) as Box<dyn TextGen>)
            }),
        }
    }

    /// Load the model now instead of on the first turn. Blocking, so callers
    /// run it on a worker thread; a warm engine turns the first real turn's
    /// first token from load-bound into prefill-bound.
    pub fn warm(&self) -> Result<()> {
        let mut guard = self
            .engine
            .lock()
            .map_err(|_| Error::Provider("on-device model lock poisoned".into()))?;
        if guard.is_none() {
            *guard = Some((self.load)()?);
        }
        Ok(())
    }

    /// Speak a different tool protocol (agent-tuned models use Hermes).
    pub fn with_protocol(mut self, protocol: RungProtocol) -> Self {
        self.protocol = protocol;
        self
    }

    /// Test seam: supply any [`TextGen`] instead of loading a GGUF.
    pub fn with_loader(
        label: &Path,
        max_tokens: u32,
        temperature: f32,
        load: impl Fn() -> Result<Box<dyn TextGen>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            gguf: label.to_path_buf(),
            tokenizer: PathBuf::new(),
            max_tokens: max_tokens.clamp(16, 2048) as usize,
            temperature,
            protocol: RungProtocol::Text,
            template: None,
            engine: Arc::new(Mutex::new(None)),
            load: Arc::new(load),
        }
    }
}

#[async_trait::async_trait]
impl Provider for LocalProvider {
    fn id(&self) -> &str {
        LOCAL_RUNG_ID
    }

    /// Chat-only models get the text protocol (one JSON block at the end of
    /// a reply); agent-tuned ones emit hermes `<tool_call>` blocks natively.
    fn protocol(&self) -> RungProtocol {
        self.protocol
    }

    fn describe(&self) -> String {
        let name = self
            .gguf
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "local model".into());
        format!("on-device {name} (offline)")
    }

    fn is_local(&self) -> bool {
        true
    }

    fn is_on_device(&self) -> bool {
        true
    }

    /// Generation runs on a blocking thread and every decoded fragment is
    /// forwarded as a `Delta` — the ladder commits on the FIRST item, so the
    /// local rung must not stay silent for the whole reply.
    async fn chat_stream(
        &self,
        req: &ChatRequest,
    ) -> Result<tokio::sync::mpsc::Receiver<StreamItem>> {
        let prompt = prompt_for(req, self.template.as_deref(), self.protocol);
        let engine = Arc::clone(&self.engine);
        let load = Arc::clone(&self.load);
        let max_tokens = self.max_tokens;
        let temperature = self.temperature;
        let seed = seed();
        let (tx, rx) = tokio::sync::mpsc::channel::<StreamItem>(32);

        tokio::task::spawn_blocking(move || {
            let mut guard = match engine.lock() {
                Ok(g) => g,
                Err(_) => {
                    let _ = tx.blocking_send(StreamItem::Failed(
                        "on-device model lock poisoned".into(),
                    ));
                    return;
                }
            };
            if guard.is_none() {
                match load() {
                    Ok(g) => *guard = Some(g),
                    Err(e) => {
                        let _ = tx.blocking_send(StreamItem::Failed(e.to_string()));
                        return;
                    }
                }
            }
            let generator = guard.as_mut().expect("engine just loaded");
            let generated = {
                let mut sink = |delta: &str| {
                    if !delta.is_empty() {
                        let _ = tx.blocking_send(StreamItem::Delta(delta.to_string()));
                    }
                };
                generator.generate_stream(&prompt, max_tokens, temperature, seed, &mut sink)
            };
            match generated {
                Ok(out) => {
                    let _ = tx.blocking_send(StreamItem::Final(ChatResponse {
                        content: Some(out.text),
                        tool_calls: Vec::new(),
                        finish_reason: "stop".into(),
                        provider: LOCAL_RUNG_ID.into(),
                        usage: Some(Usage {
                            prompt_tokens: out.prompt_tokens,
                            completion_tokens: out.completion_tokens,
                            total_tokens: out.prompt_tokens + out.completion_tokens,
                        }),
                    }));
                }
                Err(e) => {
                    let _ = tx.blocking_send(StreamItem::Failed(e.to_string()));
                }
            }
        });

        Ok(rx)
    }

    async fn chat(&self, req: &ChatRequest) -> Result<ChatResponse> {
        let prompt = prompt_for(req, self.template.as_deref(), self.protocol);
        let engine = Arc::clone(&self.engine);
        let load = Arc::clone(&self.load);
        let max_tokens = self.max_tokens;
        let temperature = self.temperature;
        let seed = seed();

        let out: GenOutput = tokio::task::spawn_blocking(move || -> Result<GenOutput> {
            let mut guard = engine
                .lock()
                .map_err(|_| Error::Provider("on-device model lock poisoned".into()))?;
            if guard.is_none() {
                *guard = Some(load()?);
            }
            let generator = guard.as_mut().expect("engine just loaded");
            generator.generate(&prompt, max_tokens, temperature, seed)
        })
        .await
        .map_err(|e| Error::Provider(format!("on-device task failed: {e}")))??;

        Ok(ChatResponse {
            content: Some(out.text),
            tool_calls: Vec::new(),
            finish_reason: "stop".into(),
            provider: LOCAL_RUNG_ID.into(),
            usage: Some(Usage {
                prompt_tokens: out.prompt_tokens,
                completion_tokens: out.completion_tokens,
                total_tokens: out.prompt_tokens + out.completion_tokens,
            }),
        })
    }
}

fn seed() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(7)
}

/// Build the ChatML prompt, keeping the newest turns that fit the budget.
fn prompt_for(req: &ChatRequest, template: Option<&str>, protocol: RungProtocol) -> String {
    let turns: Vec<(TurnRole, String)> = req
        .messages
        .iter()
        .map(|m| {
            let role = match m.role {
                crate::chat::Role::System => TurnRole::System,
                crate::chat::Role::User => TurnRole::User,
                crate::chat::Role::Assistant => TurnRole::Assistant,
                crate::chat::Role::Tool => TurnRole::Tool,
            };
            let body = if m.tool_calls.is_empty() {
                m.content.clone()
            } else {
                let calls: Vec<String> = m
                    .tool_calls
                    .iter()
                    .map(|c| format!("{} {}", c.name, c.arguments_json))
                    .collect();
                format!("{}\n[called {}]", m.content, calls.join("; "))
            };
            (role, body)
        })
        .collect();

    let mut budget = PROMPT_CHAR_BUDGET.saturating_sub(req.system.len());
    let mut keep_from = turns.len();
    while keep_from > 0 {
        // ChatML wrappers (<|im_start|>role\n … <|im_end|>\n) cost ~30 chars.
        let len = turns[keep_from - 1].1.len() + 40;
        if len > budget {
            break;
        }
        budget -= len;
        keep_from -= 1;
    }
    let turns = &turns[keep_from..];

    // The rung owns the prompt, so it also owns the tool teaching: no ladder
    // transform reaches an on-device provider.
    let mut system = req.system.clone();
    let tools = match protocol {
        RungProtocol::Text if !req.tools.is_empty() => {
            system.push_str(TEXT_TOOL_PROTOCOL_PROMPT);
            Vec::new()
        }
        RungProtocol::Hermes if !req.tools.is_empty() && template.is_some() => template_tools(req),
        RungProtocol::Hermes if !req.tools.is_empty() => {
            system.push_str(&HERMES_TOOL_PROTOCOL_PROMPT.replace("{tools}", &tools_block(&req.tools)));
            Vec::new()
        }
        _ => Vec::new(),
    };

    if let Some(source) = template {
        let mut all = Vec::with_capacity(turns.len() + 1);
        if !system.trim().is_empty() {
            all.push((TurnRole::System, system.clone()));
        }
        all.extend(turns.iter().cloned());
        match render_chat(source, &all, &tools, protocol == RungProtocol::Hermes) {
            Ok(prompt) => return prompt,
            // A broken template must not cost the turn: fall through to the
            // hand-written prompt, which every model at least understands.
            Err(e) => tracing::warn!("chat template unusable, falling back: {e}"),
        }
    }
    chatml_prompt(&system, turns)
}

/// The tool specs as the model should see them: bare function objects. The
/// OpenAI `{"type": "function", "function": {…}}` wrapper is an API detail
/// the models were not trained on, and copying it is a common failure.
fn template_tools(req: &ChatRequest) -> Vec<serde_json::Value> {
    req.tools
        .iter()
        .map(|t| {
            serde_json::json!({
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters_json_schema,
            })
        })
        .collect()
}

fn tools_block(tools: &[ToolSpec]) -> String {
    tools
        .iter()
        .map(|t| {
            serde_json::json!({
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters_json_schema,
            })
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{ChatMessage, Role, ToolCall};

    struct Stub {
        reply: &'static str,
        seen: Arc<Mutex<String>>,
    }

    impl TextGen for Stub {
        fn generate(
            &mut self,
            prompt: &str,
            max_tokens: usize,
            _temperature: f32,
            _seed: u64,
        ) -> Result<GenOutput> {
            *self.seen.lock().unwrap() = prompt.to_string();
            Ok(GenOutput {
                text: self.reply.to_string(),
                prompt_tokens: 12,
                completion_tokens: 3.min(max_tokens) as u64,
            })
        }
    }

    #[tokio::test]
    async fn local_rung_returns_text_and_usage() {
        let seen = Arc::new(Mutex::new(String::new()));
        let seen_in = Arc::clone(&seen);
        let provider = LocalProvider::with_loader(Path::new("stub.gguf"), 128, 0.0, move || {
            Ok(Box::new(Stub {
                reply: "hello from the phone",
                seen: Arc::clone(&seen_in),
            }) as Box<dyn TextGen>)
        });
        assert_eq!(provider.id(), LOCAL_RUNG_ID);
        assert!(provider.is_local());
        assert_eq!(provider.protocol(), RungProtocol::Text);

        let req = ChatRequest {
            system: "be brief".into(),
            messages: vec![ChatMessage::user("hi")],
            ..ChatRequest::default()
        };
        let resp = provider.chat(&req).await.unwrap();
        assert_eq!(resp.content.as_deref(), Some("hello from the phone"));
        assert_eq!(resp.provider, LOCAL_RUNG_ID);
        assert!(resp.tool_calls.is_empty());
        let usage = resp.usage.unwrap();
        assert_eq!(usage.prompt_tokens, 12);
        assert_eq!(usage.total_tokens, 15);

        let prompt = seen.lock().unwrap().clone();
        assert!(prompt.contains("<|im_start|>system\nbe brief<|im_end|>"));
        assert!(prompt.contains("<|im_start|>user\nhi<|im_end|>"));
        assert!(prompt.ends_with("<|im_start|>assistant\n"));
    }

    struct StreamingStub;

    impl TextGen for StreamingStub {
        fn generate(
            &mut self,
            _prompt: &str,
            _max_tokens: usize,
            _temperature: f32,
            _seed: u64,
        ) -> Result<GenOutput> {
            unreachable!("the provider must stream")
        }

        fn generate_stream(
            &mut self,
            _prompt: &str,
            _max_tokens: usize,
            _temperature: f32,
            _seed: u64,
            on_delta: &mut dyn FnMut(&str),
        ) -> Result<GenOutput> {
            on_delta("Hel");
            on_delta("lo");
            Ok(GenOutput {
                text: "Hello".into(),
                prompt_tokens: 4,
                completion_tokens: 2,
            })
        }
    }

    #[tokio::test]
    async fn local_rung_streams_deltas_then_the_final_reply() {
        let provider = LocalProvider::with_loader(Path::new("stub.gguf"), 64, 0.0, || {
            Ok(Box::new(StreamingStub) as Box<dyn TextGen>)
        });
        let req = ChatRequest {
            system: String::new(),
            messages: vec![ChatMessage::user("hi")],
            ..ChatRequest::default()
        };
        let mut rx = provider.chat_stream(&req).await.unwrap();
        let mut text = String::new();
        let mut final_resp = None;
        while let Some(item) = rx.recv().await {
            match item {
                StreamItem::Delta(d) => text.push_str(&d),
                StreamItem::Final(r) => {
                    final_resp = Some(r);
                    break;
                }
                other => panic!("unexpected item: {other:?}"),
            }
        }
        assert_eq!(text, "Hello", "deltas arrive before the final item");
        let resp = final_resp.expect("stream ends with the assembled response");
        assert_eq!(resp.content.as_deref(), Some("Hello"));
        assert_eq!(resp.usage.unwrap().total_tokens, 6);
    }

    #[tokio::test]
    async fn prompt_keeps_newest_turns_and_folds_tool_calls() {
        let mut messages = vec![ChatMessage::user("oldest")];
        for i in 0..40 {
            messages.push(ChatMessage::user(format!("turn {i} {}", "x".repeat(400))));
        }
        let mut assistant = ChatMessage::assistant("");
        assistant.tool_calls.push(ToolCall {
            id: "call_1".into(),
            name: "shell_run".into(),
            arguments_json: "{\"command\":\"ls\"}".into(),
        });
        messages.push(assistant);
        messages.push(ChatMessage::tool_result("call_1", "Cargo.toml"));
        let req = ChatRequest {
            system: "sys".into(),
            messages,
            ..ChatRequest::default()
        };
        let prompt = prompt_for(&req, None, RungProtocol::Text);
        assert!(prompt.len() <= PROMPT_CHAR_BUDGET + 200);
        assert!(!prompt.contains("oldest"));
        assert!(prompt.contains("Tool output:\nCargo.toml"));
        assert!(prompt.contains("[called shell_run"));
        assert_eq!(req.messages[0].role, Role::User);
    }

    #[test]
    fn a_template_rung_gets_the_tools_as_bare_functions() {
        let template = "{{ messages[0].content }}|<tools>{{ tools|string }}</tools>|{{ messages[1].content }}";
        let mut req = ChatRequest {
            system: "sys".into(),
            messages: vec![ChatMessage::user("list files")],
            ..ChatRequest::default()
        };
        req.tools.push(ToolSpec {
            name: "shell_run".into(),
            description: "Run a shell command".into(),
            parameters_json_schema: serde_json::json!({"type": "object"}),
        });
        let prompt = prompt_for(&req, Some(template), RungProtocol::Hermes);
        assert!(prompt.starts_with("sys|<tools>[{"), "the system turn leads: {prompt}");
        let tools = prompt
            .split("<tools>")
            .nth(1)
            .and_then(|r| r.split("</tools>").next())
            .expect("tools block");
        assert!(tools.contains("\"name\":\"shell_run\"") || tools.contains("\"name\": \"shell_run\""),
            "bare function objects, no OpenAI wrapper: {tools}");
        assert!(!tools.contains("\"type\": \"function\""), "no wrapper: {tools}");
        assert!(prompt.contains("list files"), "the user turn survives");
    }

    #[test]
    fn a_chat_rung_gets_no_tools_in_its_template() {
        let template = "{% if tools is not none %}TOOLS{% endif %}{{ messages[1].content }}";
        let mut req = ChatRequest {
            system: "sys".into(),
            messages: vec![ChatMessage::user("hello")],
            ..ChatRequest::default()
        };
        req.tools.push(ToolSpec {
            name: "shell_run".into(),
            description: "Run a shell command".into(),
            parameters_json_schema: serde_json::json!({"type": "object"}),
        });
        let prompt = prompt_for(&req, Some(template), RungProtocol::Text);
        assert!(!prompt.contains("TOOLS"), "a chat model is not offered tools: {prompt}");
    }
}
