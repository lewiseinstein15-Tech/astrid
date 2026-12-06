//! The on-device rung: a tiny GGUF model served in-process, no network.
//!
//! The model is loaded on the first turn (a second or two for 270–490 MB) and
//! then kept resident. Generation is CPU-bound, so it runs on the blocking
//! pool behind a mutex — one reply at a time, like a real local model.

use crate::chat::{ChatRequest, ChatResponse, Provider, Usage};
use crate::protocol::RungProtocol;
use astrid_core::{Error, Result};
use astrid_local_llm::{chatml_prompt, GenOutput, LocalEngine, TextGen, TurnRole};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Rung id shown in receipts and the settings list.
pub const LOCAL_RUNG_ID: &str = "on-device";

/// Prompt characters kept from the transcript (~4 chars per token). Older
/// turns are dropped rather than truncated mid-message.
const PROMPT_CHAR_BUDGET: usize = 12_000;

type Engine = Arc<Mutex<Option<Box<dyn TextGen>>>>;
type Loader = Arc<dyn Fn() -> Result<Box<dyn TextGen>> + Send + Sync>;

pub struct LocalProvider {
    gguf: PathBuf,
    tokenizer: PathBuf,
    max_tokens: usize,
    temperature: f32,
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
    ) -> Self {
        let gguf = gguf.into();
        let tokenizer = tokenizer.into();
        let (load_gguf, load_tokenizer) = (gguf.clone(), tokenizer.clone());
        Self {
            gguf,
            tokenizer,
            max_tokens: max_tokens.clamp(16, 2048) as usize,
            temperature,
            engine: Arc::new(Mutex::new(None)),
            load: Arc::new(move || {
                Ok(Box::new(LocalEngine::load(
                    &load_gguf,
                    &load_tokenizer,
                    n_ctx,
                )?) as Box<dyn TextGen>)
            }),
        }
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

    /// A 360M–0.5B model cannot emit OpenAI `tool_calls`; the text protocol
    /// (one JSON block at the end of a reply) is the only thing that works.
    fn protocol(&self) -> RungProtocol {
        RungProtocol::Text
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

    async fn chat(&self, req: &ChatRequest) -> Result<ChatResponse> {
        let prompt = prompt_for(req);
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
fn prompt_for(req: &ChatRequest) -> String {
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
    chatml_prompt(&req.system, &turns[keep_from..])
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
        let prompt = prompt_for(&req);
        assert!(prompt.len() <= PROMPT_CHAR_BUDGET + 200);
        assert!(!prompt.contains("oldest"));
        assert!(prompt.contains("Tool output:\nCargo.toml"));
        assert!(prompt.contains("[called shell_run"));
        assert_eq!(req.messages[0].role, Role::User);
    }
}
