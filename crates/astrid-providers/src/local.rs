//! The on-device rung: a tiny GGUF model served in-process, no network.
//!
//! The model is loaded on the first turn (a second or two for 270 MB–1.1 GB)
//! and then kept resident while the app needs it. Generation is CPU-bound,
//! so it runs on the blocking pool behind a mutex — one reply at a time, like
//! a real local model. When the UI hides or the system says memory is tight,
//! [`unload_all_engines`] takes the weights back: a cached process holding
//! a phone model is the first thing lmkd kills (issue #11), and giving the
//! RAM up on our terms beats dying to the killer. Since 0.6.4.2 the unload
//! also refuses to queue behind a generation nobody is watching — the abort
//! flag goes up first, and the turn steps out at its next token.

use crate::chat::{ChatRequest, ChatResponse, Provider, StreamItem, Usage};
use crate::protocol::{RungProtocol, HERMES_TOOL_PROTOCOL_PROMPT, TEXT_TOOL_PROTOCOL_PROMPT};
use astrid_core::{Error, Result};
use astrid_local_llm::{
    chat_template, chatml_prompt, render_chat, GenOutput, LocalEngine, TextGen, TurnRole,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Rung id shown in receipts and the settings list.
pub const LOCAL_RUNG_ID: &str = "on-device";

/// Prompt characters kept from the transcript (~4 chars per token). Older
/// turns are dropped rather than truncated mid-message.
const PROMPT_CHAR_BUDGET: usize = 12_000;

/// Chars per token assumed when sizing a prompt to a context window.
const CHARS_PER_TOKEN: usize = 3;

/// Ceiling for the derived budget: past this the prefill on a phone costs
/// minutes, so a bigger context buys nothing a chat turn can use.
const MAX_PROMPT_CHARS: usize = 24_000;

/// A turn shorter than this is not worth sending; tools give way to it.
const MIN_TURN_CHARS: usize = 400;

type Engine = Arc<EngineSlot>;
type Loader = Arc<dyn Fn() -> Result<Box<dyn TextGen>> + Send + Sync>;

/// A resident engine plus the flag that reaches into a live generation and
/// asks it to stop. 0.6.4.1 unloaded by waiting for each engine's mutex, and
/// the 0.6.4.1 device run watched that wait outlast the process: the UI hid
/// mid-prefill, a zombie turn nobody was watching held the slot, lmkd
/// circled, and the weights stayed resident until the killer took the whole
/// app. The 0.6.4.2 contract: the abort flag goes up first, the generation
/// polls its sink at every prefill-chunk boundary and every decoded token,
/// and it steps out at the next one (issue #11).
#[derive(Default)]
struct EngineSlot {
    /// The loaded engine; the weights are resident while this is `Some`.
    weights: Mutex<Option<Box<dyn TextGen>>>,
    abort: AtomicBool,
}

/// One loaded engine per model file, shared process-wide. The settings
/// screen warms the model through a provider of its own; without this the
/// ladder's provider would still pay the load inside the first turn.
fn engines() -> &'static Mutex<std::collections::HashMap<PathBuf, Engine>> {
    static ENGINES: std::sync::OnceLock<Mutex<std::collections::HashMap<PathBuf, Engine>>> =
        std::sync::OnceLock::new();
    ENGINES.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn shared_engine(gguf: &Path) -> Engine {
    let mut map = engines().lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(map.entry(gguf.to_path_buf()).or_default())
}

/// Drop every resident engine in the process, whatever GGUF path it was
/// loaded under. Unloading only the configured path is not enough once a
/// model has been switched: the replaced rung's weights stay behind in the
/// shared map for the life of the process, and a backgrounded app holding
/// two models' RAM is the first thing the low-memory killer takes (issue
/// #11's field report: 4 of 5 exits were kills under memory pressure).
///
/// The abort flag goes up before the wait: 0.6.4.1 queued behind each
/// engine's lock so a live turn would finish untouched, and the 0.6.4.1
/// device run proved the contract wrong — a generation nobody was watching
/// held the slot while the killer circled. A live generation polls its
/// sink at every prefill-chunk boundary and every decoded token; the abort
/// makes it step out at the next one, and the weights go back promptly.
/// Returns how many engines were actually holding weights.
pub fn unload_all_engines() -> usize {
    let map = engines().lock().unwrap_or_else(|e| e.into_inner());
    let mut held = 0;
    for slot in map.values() {
        slot.abort.store(true, Ordering::SeqCst);
        let mut guard = slot.weights.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            *guard = None;
            held += 1;
        }
        slot.abort.store(false, Ordering::SeqCst);
    }
    held
}

pub struct LocalProvider {
    gguf: PathBuf,
    max_tokens: usize,
    temperature: f32,
    /// Prompt characters the turn may use, derived from the model's context.
    /// The whole prompt — system, tool menu, transcript — has to fit here or
    /// the engine trims tokens off the front and the model loses its
    /// instructions halfway through the JSON of a tool schema.
    budget_chars: usize,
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
        let load_tokenizer = tokenizer.into();
        let load_gguf = gguf.clone();
        let engine = shared_engine(&gguf);
        let template = chat_template(&gguf).ok().flatten();
        let max_tokens = max_tokens.clamp(16, 2048) as usize;
        Self {
            gguf,
            max_tokens,
            temperature,
            budget_chars: prompt_budget(n_ctx, max_tokens),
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
            .weights
            .lock()
            .map_err(|_| Error::Provider("on-device model lock poisoned".into()))?;
        if guard.is_none() {
            *guard = Some((self.load)()?);
        }
        Ok(())
    }

    /// Drop the loaded weights. The next turn reloads them, which costs the
    /// load but gives the RAM back — the difference between surviving another
    /// app opening and being killed for memory while idle.
    pub fn unload(&self) -> bool {
        let mut guard = match self.engine.weights.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        let had = guard.is_some();
        *guard = None;
        had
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
            max_tokens: max_tokens.clamp(16, 2048) as usize,
            temperature,
            budget_chars: PROMPT_CHAR_BUDGET,
            protocol: RungProtocol::Text,
            template: None,
            engine: Arc::new(EngineSlot::default()),
            load: Arc::new(load),
        }
    }

    /// Test seam: like [`LocalProvider::with_loader`], but the engine lives
    /// in the shared per-path map exactly like a provider built from a real
    /// GGUF — the switch/unload tests must see what the process sees,
    /// stranded rungs included.
    pub fn with_shared_loader(
        label: &Path,
        max_tokens: u32,
        temperature: f32,
        load: impl Fn() -> Result<Box<dyn TextGen>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            gguf: label.to_path_buf(),
            max_tokens: max_tokens.clamp(16, 2048) as usize,
            temperature,
            budget_chars: PROMPT_CHAR_BUDGET,
            protocol: RungProtocol::Text,
            template: None,
            engine: shared_engine(label),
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
    /// a reply); agent-tuned ones emit hermes `` blocks natively.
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
        let prompt = prompt_for(
            req,
            self.template.as_deref(),
            self.protocol,
            self.budget_chars,
        );
        let engine = Arc::clone(&self.engine);
        let load = Arc::clone(&self.load);
        let max_tokens = self.max_tokens;
        let temperature = self.temperature;
        let seed = seed();
        let (tx, rx) = tokio::sync::mpsc::channel::<StreamItem>(32);

        tokio::task::spawn_blocking(move || {
            let mut guard = match engine.weights.lock() {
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
                // The sink is the only wire into a live generation: every
                // 64-token prefill chunk and every decoded token passes
                // through here, so this is where the 0.6.4.2 contract bites
                // (issue #11). False means stop — either the abort flag an
                // unload raised, or a receiver that is gone (the ladder's
                // first-token timeout drops it and slides on) — and the
                // turn steps out at this boundary instead of holding the
                // slot hostage to the end of a reply nobody wants.
                let mut sink = |delta: &str| -> bool {
                    if engine.abort.load(Ordering::SeqCst) {
                        return false;
                    }
                    if delta.is_empty() {
                        return true;
                    }
                    tx.blocking_send(StreamItem::Delta(delta.to_string())).is_ok()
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
        let prompt = prompt_for(
            req,
            self.template.as_deref(),
            self.protocol,
            self.budget_chars,
        );
        let engine = Arc::clone(&self.engine);
        let load = Arc::clone(&self.load);
        let max_tokens = self.max_tokens;
        let temperature = self.temperature;
        let seed = seed();

        let out: GenOutput = tokio::task::spawn_blocking(move || -> Result<GenOutput> {
            let mut guard = engine
                .weights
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

/// Characters of prompt a context of `n_ctx` can hold, minus the reply.
/// Three characters per token is deliberately pessimistic: the tool menu is
/// JSON, which tokenises worse than prose, and a prompt that overflows is
/// trimmed from the front — which throws away the system prompt first.
fn prompt_budget(n_ctx: u32, max_tokens: usize) -> usize {
    let room = (n_ctx as usize).saturating_sub(max_tokens).max(256);
    (room * CHARS_PER_TOKEN).min(MAX_PROMPT_CHARS)
}

/// Build the ChatML prompt, keeping the newest turns that fit the budget.
fn prompt_for(
    req: &ChatRequest,
    template: Option<&str>,
    protocol: RungProtocol,
    budget: usize,
) -> String {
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

    // The rung owns the prompt, so it also owns the tool teaching: no ladder
    // transform reaches an on-device provider.
    //
    // Fixed costs are paid first, and the tool menu is the one that gives way:
    // 28 builtins serialise to ~10k characters (~2.5k tokens), which is most
    // of a 4k context before a single turn is in it. A menu the model has no
    // room to read is worse than no menu — the user's question is the point.
    let mut system = req.system.clone();
    let mut tools: Vec<serde_json::Value> = Vec::new();
    let mut tool_chars = 0usize;
    if !req.tools.is_empty() {
        match protocol {
            RungProtocol::Text => {
                // One fixed paragraph teaching `shell_run`; nothing to trim.
                if system.len() + TEXT_TOOL_PROTOCOL_PROMPT.len() + MIN_TURN_CHARS <= budget {
                    system.push_str(TEXT_TOOL_PROTOCOL_PROMPT);
                }
            }
            RungProtocol::Hermes => {
                let room = (budget * 3) / 4;
                let mut kept = template_tools(req);
                while !kept.is_empty() {
                    let json = serde_json::to_string(&kept).map(|j| j.len()).unwrap_or(usize::MAX);
                    let teaching = if template.is_some() {
                        0
                    } else {
                        HERMES_TOOL_PROTOCOL_PROMPT.len() + json
                    };
                    if system.len() + json + teaching <= room {
                        break;
                    }
                    kept.pop();
                }
                if !kept.is_empty() {
                    if template.is_none() {
                        let block = kept
                            .iter()
                            .map(|t| t.to_string())
                            .collect::<Vec<_>>()
                            .join("\n");
                        system.push_str(&HERMES_TOOL_PROTOCOL_PROMPT.replace("{tools}", &block));
                    }
                    tool_chars = serde_json::to_string(&kept).map(|j| j.len()).unwrap_or(0);
                    tools = kept;
                }
            }
            RungProtocol::Native => {}
        }
    }

    // A template renders the menu beside the messages, so its size counts
    // against the turn budget; the hand-written prompt already put it inside
    // `system`.
    let fixed = system.len() + if template.is_some() { tool_chars } else { 0 };
    let mut budget = budget.saturating_sub(fixed);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{ChatMessage, Role, ToolCall, ToolSpec};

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

    #[test]
    fn unload_drops_the_weights_and_the_next_turn_reloads() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let loads = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&loads);
        let provider = LocalProvider::with_loader(Path::new("stub.gguf"), 64, 0.0, move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Stub {
                reply: "hi",
                seen: Arc::new(Mutex::new(String::new())),
            }) as Box<dyn TextGen>)
        });
        assert!(!provider.unload(), "nothing was loaded yet");
        provider.warm().unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        provider.warm().unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 1, "warm reloaded a resident model");
        assert!(provider.unload());
        assert!(!provider.unload());
        provider.warm().unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 2, "the weights were not dropped");
    }

    #[test]
    fn switching_models_strands_the_old_rung_until_unload_all_takes_it_back() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        fn counting_shared(
            label: &str,
            loads: Arc<AtomicUsize>,
        ) -> LocalProvider {
            LocalProvider::with_shared_loader(Path::new(label), 64, 0.0, move || {
                loads.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(Stub {
                    reply: "hi",
                    seen: Arc::new(Mutex::new(String::new())),
                }) as Box<dyn TextGen>)
            })
        }
        let a_loads = Arc::new(AtomicUsize::new(0));
        let b_loads = Arc::new(AtomicUsize::new(0));
        let a = counting_shared("switch-strand-test-a.gguf", Arc::clone(&a_loads));
        let b = counting_shared("switch-strand-test-b.gguf", Arc::clone(&b_loads));

        a.warm().unwrap();
        b.warm().unwrap();
        // The premise of the fix: after a switch BOTH rungs are resident —
        // a warm() on the old rung is a no-op because its weights never
        // left the shared map. That is the stranded memory lmkd takes the
        // process for (issue #11).
        a.warm().unwrap();
        assert_eq!(a_loads.load(Ordering::SeqCst), 1, "the old rung never left RAM");
        assert_eq!(b_loads.load(Ordering::SeqCst), 1);

        // The fix: one call takes back EVERY rung, not just the configured
        // path. The map is process-wide and tests run in parallel, so the
        // exact count is not ours to assert — the PROOF is in the reload
        // counters below: both rungs re-load from scratch afterwards.
        assert!(
            unload_all_engines() >= 2,
            "both engines of this test were resident"
        );

        // The next turn on each rung reloads from scratch — the weights
        // were taken, not just promised taken.
        a.warm().unwrap();
        b.warm().unwrap();
        assert_eq!(a_loads.load(Ordering::SeqCst), 2, "the old rung did not reload");
        assert_eq!(b_loads.load(Ordering::SeqCst), 2, "the new rung did not reload");

        // Leave the process-wide map as this test found it: empty-handed.
        unload_all_engines();
    }

    /// The 0.6.4.1 device run (evidence/EVIDENCE-0.6.4.1-DEVICE-RUN.md)
    /// proved the old contract wrong: a generation nobody was watching held
    /// the engine lock until lmkd killed the cached process with the
    /// weights still resident. The 0.6.4.2 contract: unload raises the
    /// cell's abort flag, a generation that polls its sink steps out at
    /// its next token, and the weights go back — promptly, not whenever
    /// the turn would have finished by itself.
    #[tokio::test]
    async fn unload_aborts_a_live_generation_and_takes_the_weights_back() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        /// Emits one delta per tick and stops the moment the sink says
        /// false — exactly what the real candle engine does per token.
        struct PollingStub {
            tokens: usize,
            tick: Duration,
            stopped_at: Arc<AtomicUsize>,
        }
        impl TextGen for PollingStub {
            fn generate(
                &mut self,
                _prompt: &str,
                _max_tokens: usize,
                _temperature: f32,
                _seed: u64,
            ) -> Result<GenOutput> {
                unreachable!("the abort test always streams")
            }

            fn generate_stream(
                &mut self,
                _prompt: &str,
                _max_tokens: usize,
                _temperature: f32,
                _seed: u64,
                on_delta: &mut dyn FnMut(&str) -> bool,
            ) -> Result<GenOutput> {
                let mut emitted = 0usize;
                for i in 0..self.tokens {
                    if !on_delta("x") {
                        self.stopped_at.store(i, Ordering::SeqCst);
                        break;
                    }
                    emitted += 1;
                    std::thread::sleep(self.tick);
                }
                Ok(GenOutput {
                    text: "x".repeat(emitted),
                    prompt_tokens: 2,
                    completion_tokens: emitted as u64,
                })
            }
        }

        let loads = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&loads);
        let stopped_at = Arc::new(AtomicUsize::new(usize::MAX));
        let stopped = Arc::clone(&stopped_at);
        let provider = LocalProvider::with_shared_loader(
            Path::new("unload-abort-test.gguf"),
            64,
            0.0,
            move || {
                counter.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(PollingStub {
                    tokens: 600,
                    tick: Duration::from_millis(5),
                    stopped_at: Arc::clone(&stopped),
                }) as Box<dyn TextGen>)
            },
        );

        let req = ChatRequest {
            system: String::new(),
            messages: vec![ChatMessage::user("slow please")],
            ..ChatRequest::default()
        };
        let mut rx = provider.chat_stream(&req).await.unwrap();

        // The generation is running and holds the slot lock — a delta proves it.
        let first = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("no first delta")
            .expect("stream ended before any delta");
        assert!(matches!(first, StreamItem::Delta(_)));

        // Fire the unload from another thread, exactly like MainActivity's
        // onStop daemon thread does.
        let (result_tx, result_rx) = std::sync::mpsc::channel::<usize>();
        std::thread::spawn(move || {
            let _ = result_tx.send(unload_all_engines());
        });

        // The generation polls its sink every token; the abort flag must
        // stop it within a few tokens, not after the full 600 (3 s at
        // 5 ms/token — the 0.6.4.1 device run watched this wait outlast
        // the process itself).
        // The count is not ours to assert: the engine map is
        // process-wide, and a parallel test's cleanup unload can take
        // this slot first. What the contract pins is that the unload
        // RETURNED (0.6.4.1 queued behind the turn until the process
        // died), the generation aborted early, and the next warm
        // reloads from scratch.
        result_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("unload never returned — the generation never let go of the slot");
        assert_ne!(
            stopped_at.load(Ordering::SeqCst),
            usize::MAX,
            "the generation ran to its end — the abort never reached it"
        );
        assert!(
            stopped_at.load(Ordering::SeqCst) < 600,
            "the generation was aborted, not completed"
        );
        assert_eq!(loads.load(Ordering::SeqCst), 1, "the engine loaded once");
        // And the proof it was THIS engine: the next warm reloads it.
        provider.warm().unwrap();
        assert_eq!(
            loads.load(Ordering::SeqCst),
            2,
            "the weights were not actually dropped"
        );
        // Leave the process-wide map as this test found it.
        unload_all_engines();
    }

    /// The other half of the 0.6.4.2 contract: the ladder's first-token
    /// timeout drops the receiver and slides on to the next rung. The
    /// abandoned generation must notice the closed channel BY ITSELF and
    /// step out — nobody calls unload on it — so the slot lock is free the
    /// moment the UI hides and the weights can go back at once.
    #[tokio::test]
    async fn an_abandoned_receiver_stops_the_generation_on_its_own() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        struct PollingStub {
            tokens: usize,
            tick: Duration,
            stopped_at: Arc<AtomicUsize>,
        }
        impl TextGen for PollingStub {
            fn generate(
                &mut self,
                _prompt: &str,
                _max_tokens: usize,
                _temperature: f32,
                _seed: u64,
            ) -> Result<GenOutput> {
                unreachable!("the abandonment test always streams")
            }

            fn generate_stream(
                &mut self,
                _prompt: &str,
                _max_tokens: usize,
                _temperature: f32,
                _seed: u64,
                on_delta: &mut dyn FnMut(&str) -> bool,
            ) -> Result<GenOutput> {
                let mut emitted = 0usize;
                for i in 0..self.tokens {
                    if !on_delta("y") {
                        self.stopped_at.store(i, Ordering::SeqCst);
                        break;
                    }
                    emitted += 1;
                    std::thread::sleep(self.tick);
                }
                Ok(GenOutput {
                    text: "y".repeat(emitted),
                    prompt_tokens: 2,
                    completion_tokens: emitted as u64,
                })
            }
        }

        let loads = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&loads);
        let stopped_at = Arc::new(AtomicUsize::new(usize::MAX));
        let stopped = Arc::clone(&stopped_at);
        let provider = LocalProvider::with_shared_loader(
            Path::new("abandoned-rung-test.gguf"),
            64,
            0.0,
            move || {
                counter.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(PollingStub {
                    tokens: 600,
                    tick: Duration::from_millis(5),
                    stopped_at: Arc::clone(&stopped),
                }) as Box<dyn TextGen>)
            },
        );

        let req = ChatRequest {
            system: String::new(),
            messages: vec![ChatMessage::user("abandon me")],
            ..ChatRequest::default()
        };
        let mut rx = provider.chat_stream(&req).await.unwrap();
        let first = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("no first delta")
            .expect("stream ended before any delta");
        assert!(matches!(first, StreamItem::Delta(_)));

        // The ladder's first-token timeout, in one line: the receiver is
        // dropped and the turn moves on without this rung.
        drop(rx);

        // Nobody unloads — the closed channel alone must stop the engine.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while stopped_at.load(Ordering::SeqCst) == usize::MAX
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_ne!(
            stopped_at.load(Ordering::SeqCst),
            usize::MAX,
            "the abandoned generation never noticed the closed channel"
        );
        assert!(
            stopped_at.load(Ordering::SeqCst) < 600,
            "the abandoned generation ran to its end"
        );

        // The slot is free now: the onStop unload takes the weights at
        // once instead of queueing behind a zombie turn. The engine map
        // is process-wide and parallel tests also clear it, so the
        // resident count is not ours to assert (the switching-models
        // test learned the same) — a hang here is still the 0.6.4.1
        // regression, and the reload counter below is the proof that
        // the weights really went back.
        unload_all_engines();
        provider.warm().unwrap();
        assert_eq!(
            loads.load(Ordering::SeqCst),
            2,
            "the weights were not actually dropped by the unload"
        );
        // Leave the process-wide map as this test found it.
        unload_all_engines();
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
            on_delta: &mut dyn FnMut(&str) -> bool,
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
        let prompt = prompt_for(&req, None, RungProtocol::Text, PROMPT_CHAR_BUDGET);
        assert!(prompt.len() <= PROMPT_CHAR_BUDGET + 200);
        assert!(!prompt.contains("oldest"));
        assert!(prompt.contains("Tool output:\nCargo.toml"));
        assert!(prompt.contains("[called shell_run"));
        assert_eq!(req.messages[0].role, Role::User);
    }

    /// The 28 builtins serialise to ~10k characters. On a 4k context that is
    /// most of the prompt before a single turn is in it, and the engine used
    /// to trim the front of the tokens — which is the system prompt and half a
    /// JSON schema — to make room. The question is what must survive.
    fn menu_of(n: usize) -> Vec<ToolSpec> {
        (0..n)
            .map(|i| ToolSpec {
                name: format!("tool_{i}"),
                description: "does a thing with the file system".into(),
                parameters_json_schema: serde_json::json!({
                    "type": "object",
                    "properties": {"path": {"type": "string", "description": "a path"}},
                    "required": ["path"],
                }),
            })
            .collect()
    }

    #[test]
    fn a_full_tool_menu_gives_way_to_the_question() {
        let mut req = ChatRequest {
            system: "s".repeat(600),
            messages: vec![ChatMessage::user("what is a mutex?")],
            ..ChatRequest::default()
        };
        req.tools = menu_of(28);
        let budget = prompt_budget(4096, 512);
        assert_eq!(budget, 10_752);
        let prompt = prompt_for(&req, None, RungProtocol::Hermes, budget);
        assert!(prompt.contains("what is a mutex?"), "the turn was cut");
        assert!(prompt.len() <= budget + 200, "{} chars > {budget}", prompt.len());
        assert!(!prompt.contains("tool_27"), "kept a menu that does not fit");
        assert!(prompt.contains("tool_0"), "dropped the first tools, not the last");
    }

    #[test]
    fn a_context_too_small_for_tools_sends_the_turn_alone() {
        let mut req = ChatRequest {
            system: "s".repeat(600),
            messages: vec![ChatMessage::user("what is a mutex?")],
            ..ChatRequest::default()
        };
        req.tools = menu_of(28);
        // 512-token context, 128 for the reply: ~1.1k characters of prompt.
        let prompt = prompt_for(&req, None, RungProtocol::Hermes, prompt_budget(512, 128));
        assert!(prompt.contains("what is a mutex?"));
        assert!(!prompt.contains("tool_0"), "a menu the model cannot read");
        assert!(!prompt.contains("<tools>"), "taught a protocol with no tools");
    }

    #[test]
    fn a_template_rung_keeps_the_menu_inside_the_budget() {
        let template = "{{ messages[0].content }}<tools>{{ tools|string }}</tools>{{ messages[1].content }}";
        let mut req = ChatRequest {
            system: "sys".into(),
            messages: vec![ChatMessage::user("list files")],
            ..ChatRequest::default()
        };
        req.tools = menu_of(28);
        let budget = prompt_budget(2048, 256);
        let prompt = prompt_for(&req, Some(template), RungProtocol::Hermes, budget);
        assert!(prompt.contains("list files"));
        assert!(prompt.len() <= budget + 200, "{} chars > {budget}", prompt.len());
    }

    #[test]
    fn the_budget_follows_the_context_and_has_a_ceiling() {
        assert_eq!(prompt_budget(4096, 512), 10_752);
        assert_eq!(prompt_budget(2048, 512), 4_608);
        // A huge context must not buy a prompt that takes minutes to prefill.
        assert_eq!(prompt_budget(131_072, 512), MAX_PROMPT_CHARS);
        // A tiny context still leaves room for one exchange.
        assert_eq!(prompt_budget(64, 1024), 256 * CHARS_PER_TOKEN);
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
        let prompt = prompt_for(&req, Some(template), RungProtocol::Hermes, PROMPT_CHAR_BUDGET);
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
        let prompt = prompt_for(&req, Some(template), RungProtocol::Text, PROMPT_CHAR_BUDGET);
        assert!(!prompt.contains("TOOLS"), "a chat model is not offered tools: {prompt}");
    }
}
