//! On-device inference for tiny instruction-tuned GGUF models.
//!
//! Pure Rust on top of candle: no C++ toolchain, so the same code runs in the
//! TUI on a laptop and inside `libastrid_ffi.so` on an arm64 phone. The models
//! are 270–490 MB and need no network once installed.

use candle_core::quantized::gguf_file;
use candle_core::{DType, Device, Tensor};
use candle_transformers::generation::LogitsProcessor;
use candle_transformers::models::{quantized_llama, quantized_qwen2, quantized_qwen3};
use std::fs::File;
use std::path::Path;

/// A model the app can download and run. The catalog is the single source of
/// truth for both the FFI bridge and the Android UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    /// Chat only: it answers prose, and the TEXT protocol coaxes a JSON
    /// block out of it when it needs a tool.
    Chat,
    /// Trained for function calling: it emits its own tool-call format, so
    /// the rung speaks the hermes protocol and keeps the native tool specs.
    Agent,
}

#[derive(Debug, Clone, Copy)]
pub struct CatalogEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub bytes: u64,
    pub gguf_url: &'static str,
    pub tokenizer_url: &'static str,
    /// One line for the settings card.
    pub note: &'static str,
    pub kind: ModelKind,
}

/// Repetition control for tiny models: tokens seen in the last N steps are
/// pushed down by this factor before sampling. Without it a 360M model emits
/// the same paragraph until `max_tokens`.
const REPEAT_WINDOW: usize = 96;
const REPEAT_PENALTY: f32 = 1.15;

/// Prompt tokens per prefill forward pass. The attention matrix grows with the
/// square of this, so it is the knob that keeps a long prompt from costing
/// gigabytes of transient memory.
const PREFILL_CHUNK: usize = 64;

/// Tiny Apache-2.0 instruction models with open downloads (no account).
pub const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        id: "smollm2-360m",
        name: "SmolLM2 360M Instruct",
        bytes: 270_590_880,
        gguf_url: "https://huggingface.co/bartowski/SmolLM2-360M-Instruct-GGUF/resolve/main/SmolLM2-360M-Instruct-Q4_K_M.gguf",
        tokenizer_url: "https://huggingface.co/HuggingFaceTB/SmolLM2-360M-Instruct/resolve/main/tokenizer.json",
        note: "smallest — chat and short answers, ~600 MB RAM",
        kind: ModelKind::Chat,
    },
    CatalogEntry {
        id: "qwen2.5-0.5b",
        name: "Qwen2.5 0.5B Instruct",
        bytes: 491_400_032,
        gguf_url: "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/main/qwen2.5-0.5b-instruct-q4_k_m.gguf",
        tokenizer_url: "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct/resolve/main/tokenizer.json",
        note: "better reasoning — ~1 GB RAM",
        kind: ModelKind::Chat,
    },
    CatalogEntry {
        id: "hammer2.1-1.5b",
        name: "Hammer 2.1 1.5B",
        bytes: 985_701_056,
        gguf_url: "https://huggingface.co/QuentinGasparotto/Hammer2.1-1.5b-Q4_K_M-GGUF/resolve/main/hammer2.1-1.5b-q4_k_m.gguf",
        tokenizer_url: "https://huggingface.co/MadeAgents/Hammer2.1-1.5b/resolve/main/tokenizer.json",
        note: "agent — real tool calls, ~1.6 GB RAM · CC-BY-NC (personal use)",
        kind: ModelKind::Agent,
    },
    CatalogEntry {
        id: "qwen3-1.7b",
        name: "Qwen3 1.7B",
        bytes: 1_100_000_000,
        gguf_url: "https://huggingface.co/bartowski/Qwen_Qwen3-1.7B-GGUF/resolve/main/Qwen_Qwen3-1.7B-Q4_K_M.gguf",
        tokenizer_url: "https://huggingface.co/Qwen/Qwen3-1.7B/resolve/main/tokenizer.json",
        note: "agent — Apache 2.0, thinks before it answers, ~1.8 GB RAM",
        kind: ModelKind::Agent,
    },
];

pub fn catalog_entry(id: &str) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|e| e.id == id)
}

/// Who authored a prompt turn. Mirrors the provider `Role` without depending
/// on `astrid-providers` (that crate depends on this one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnRole {
    System,
    User,
    Assistant,
    Tool,
}

/// ChatML prompt (Qwen2.5 and SmolLM2 both use it). Ends with the assistant
/// header so the model continues the reply.
pub fn chatml_prompt(system: &str, turns: &[(TurnRole, String)]) -> String {
    let mut out = String::new();
    if !system.trim().is_empty() {
        out.push_str("<|im_start|>system\n");
        out.push_str(system.trim());
        out.push_str("<|im_end|>\n");
    }
    for (role, content) in turns {
        let (name, body) = match role {
            TurnRole::System => ("system", content.clone()),
            TurnRole::User => ("user", content.clone()),
            TurnRole::Assistant => ("assistant", content.clone()),
            TurnRole::Tool => ("user", format!("Tool output:\n{content}")),
        };
        out.push_str("<|im_start|>");
        out.push_str(name);
        out.push('\n');
        out.push_str(body.trim());
        out.push_str("<|im_end|>\n");
    }
    out.push_str("<|im_start|>assistant\n");
    out
}

/// The chat template the model was trained with, embedded in the GGUF
/// (`tokenizer.chat_template`). Rendering it beats a hand-written prompt:
/// tool syntax, thinking blocks and role markers are exactly what the model
/// expects, not an approximation of it.
pub fn chat_template(gguf: &Path) -> astrid_core::Result<Option<String>> {
    let mut file = File::open(gguf).map_err(|e| err(&format!("open {}", gguf.display()), e))?;
    let content = gguf_file::Content::read(&mut file).map_err(|e| err("read gguf", e))?;
    Ok(content
        .metadata
        .get("tokenizer.chat_template")
        .and_then(|v| v.to_string().ok().cloned()))
}

/// Render `turns` through the model's own template. `tools` uses the OpenAI
/// function shape; templates that ignore tools simply never read it.
pub fn render_chat(
    template: &str,
    turns: &[(TurnRole, String)],
    tools: &[serde_json::Value],
    thinking: bool,
) -> astrid_core::Result<String> {
    let mut env = minijinja::Environment::new();
    env.add_filter("tojson", |v: minijinja::Value| {
        serde_json::to_string(&v).unwrap_or_else(|_| "null".into())
    });
    env.add_function("raise_exception", |msg: String| -> Result<(), minijinja::Error> {
        Err(minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            msg,
        ))
    });
    env.add_template("chat", template)
        .map_err(|e| err("parse chat template", e))?;
    let tmpl = env.get_template("chat").map_err(|e| err("load chat template", e))?;
    let messages: Vec<serde_json::Value> = turns
        .iter()
        .map(|(role, content)| {
            serde_json::json!({
                "role": match role {
                    TurnRole::System => "system",
                    TurnRole::User => "user",
                    TurnRole::Assistant => "assistant",
                    TurnRole::Tool => "tool",
                },
                "content": content,
            })
        })
        .collect();
    let out = tmpl
        .render(minijinja::context! {
            messages => minijinja::Value::from_serialize(&messages),
            tools => if tools.is_empty() {
                minijinja::Value::from(())
            } else {
                minijinja::Value::from_serialize(tools)
            },
            add_generation_prompt => true,
            enable_thinking => thinking,
            bos_token => "",
            eos_token => "",
        })
        .map_err(|e| err("render chat template", e))?;
    Ok(out)
}

/// One generation result with honest token accounting.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GenOutput {
    pub text: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

/// Anything that can turn a prompt into text — the real engine, or a stub in
/// tests. The provider owns prompt building and error mapping.
pub trait TextGen: Send {
    fn generate(
        &mut self,
        prompt: &str,
        max_tokens: usize,
        temperature: f32,
        seed: u64,
    ) -> astrid_core::Result<GenOutput>;

    /// Same generation, but hands each decoded fragment to `on_delta` as soon
    /// as it exists — the ladder's first-token timeout and the phone's typing
    /// indicator both need the first fragment early, not the whole reply.
    fn generate_stream(
        &mut self,
        prompt: &str,
        max_tokens: usize,
        temperature: f32,
        seed: u64,
        on_delta: &mut dyn FnMut(&str),
    ) -> astrid_core::Result<GenOutput> {
        let out = self.generate(prompt, max_tokens, temperature, seed)?;
        on_delta(&out.text);
        Ok(out)
    }
}

enum Weights {
    Llama(quantized_llama::ModelWeights),
    Qwen2(quantized_qwen2::ModelWeights),
    Qwen3(quantized_qwen3::ModelWeights),
}

impl Weights {
    fn forward(&mut self, x: &Tensor, pos: usize) -> candle_core::Result<Tensor> {
        match self {
            Self::Llama(m) => m.forward(x, pos),
            Self::Qwen2(m) => m.forward(x, pos),
            Self::Qwen3(m) => m.forward(x, pos),
        }
    }

    fn clear_kv_cache(&mut self) {
        match self {
            Self::Llama(m) => m.clear_kv_cache(),
            Self::Qwen2(m) => m.clear_kv_cache(),
            Self::Qwen3(m) => m.clear_kv_cache(),
        }
    }
}

/// Text up to the first chat-template stop marker.
fn cut_at_stop(text: &str) -> &str {
    let mut end = text.len();
    for stop in ["<|im_end|>", "<|endoftext|>", "<|eot_id|>"] {
        if let Some(i) = text.find(stop) {
            end = end.min(i);
        }
    }
    &text[..end]
}

/// Push down every token in `recent` before sampling. Applied to a copy of the
/// logits so the model's own state is untouched.
fn penalised(
    logits: &Tensor,
    recent: &std::collections::VecDeque<u32>,
) -> astrid_core::Result<Tensor> {
    let mut values = logits
        .to_dtype(DType::F32)
        .and_then(|t| t.to_vec1::<f32>())
        .map_err(|e| err("logits to f32", e))?;
    for &token in recent {
        if let Some(v) = values.get_mut(token as usize) {
            *v = if *v > 0.0 { *v / REPEAT_PENALTY } else { *v * REPEAT_PENALTY };
        }
    }
    Tensor::from_vec(values, logits.dims(), &Device::Cpu).map_err(|e| err("penalised logits", e))
}

fn err(context: &str, e: impl std::fmt::Display) -> astrid_core::Error {
    astrid_core::Error::Provider(format!("{context}: {e}"))
}

/// A loaded GGUF model plus its tokenizer. Loading reads the weights into
/// memory (~270–490 MB); generation is CPU-bound and single-threaded per call.
pub struct LocalEngine {
    weights: Weights,
    tokenizer: tokenizers::Tokenizer,
    n_ctx: usize,
    stop_ids: Vec<u32>,
}

impl LocalEngine {
    pub fn load(gguf: &Path, tokenizer: &Path, n_ctx: u32) -> astrid_core::Result<Self> {
        let mut file = File::open(gguf).map_err(|e| err(&format!("open {}", gguf.display()), e))?;
        let content =
            gguf_file::Content::read(&mut file).map_err(|e| err("read gguf", e))?;
        let arch = content
            .metadata
            .get("general.architecture")
            .and_then(|v| v.to_string().ok().cloned())
            .unwrap_or_default();
        let device = Device::Cpu;
        let weights = match arch.as_str() {
            "qwen2" => {
                Weights::Qwen2(
                    quantized_qwen2::ModelWeights::from_gguf(content, &mut file, &device)
                        .map_err(|e| err("load qwen2 weights", e))?,
                )
            }
            "qwen3" => {
                Weights::Qwen3(
                    quantized_qwen3::ModelWeights::from_gguf(content, &mut file, &device)
                        .map_err(|e| err("load qwen3 weights", e))?,
                )
            }
            _ => Weights::Llama(
                quantized_llama::ModelWeights::from_gguf(content, &mut file, &device)
                    .map_err(|e| err("load llama weights", e))?,
            ),
        };
        let tokenizer = tokenizers::Tokenizer::from_file(tokenizer)
            .map_err(|e| err("load tokenizer", e))?;
        let mut stop_ids = Vec::new();
        for stop in ["<|im_end|>", "<|endoftext|>", "<|eot_id|>", "<|end|>"] {
            if let Some(id) = tokenizer.token_to_id(stop) {
                stop_ids.push(id);
            }
        }
        Ok(Self {
            weights,
            tokenizer,
            n_ctx: n_ctx.clamp(512, 8192) as usize,
            stop_ids,
        })
    }

    fn encode(&self, prompt: &str) -> astrid_core::Result<Vec<u32>> {
        let enc = self
            .tokenizer
            .encode(prompt, true)
            .map_err(|e| err("tokenize", e))?;
        Ok(enc.get_ids().to_vec())
    }

    fn decode(&self, ids: &[u32]) -> astrid_core::Result<String> {
        self.tokenizer.decode(ids, true).map_err(|e| err("detokenize", e))
    }
}

impl TextGen for LocalEngine {
    fn generate(
        &mut self,
        prompt: &str,
        max_tokens: usize,
        temperature: f32,
        seed: u64,
    ) -> astrid_core::Result<GenOutput> {
        self.generate_stream(prompt, max_tokens, temperature, seed, &mut |_| {})
    }

    fn generate_stream(
        &mut self,
        prompt: &str,
        max_tokens: usize,
        temperature: f32,
        seed: u64,
        on_delta: &mut dyn FnMut(&str),
    ) -> astrid_core::Result<GenOutput> {
        let mut ids = self.encode(prompt)?;
        let max_new = max_tokens.clamp(1, 1024);
        let budget = self.n_ctx.saturating_sub(max_new).max(64);
        if ids.len() > budget {
            let drop = ids.len() - budget;
            ids.drain(..drop);
        }
        let prompt_tokens = ids.len() as u64;

        self.weights.clear_kv_cache();
        // Prefill in slices. Candle builds the full attention matrix for the
        // positions it is handed — [heads, seq, kv_seq] in f32, twice over
        // (scores, then softmax) — so one pass over a 3k-token prompt asks for
        // ~1.5 GB of transient on a 12-head model. On a phone that is a
        // low-memory kill in the middle of the first turn, not an error. The
        // KV cache carries the state across slices, so the logits are the
        // same; only the peak drops.
        let logits = {
            let mut pos = 0usize;
            let mut last: Option<Tensor> = None;
            for chunk in ids.chunks(PREFILL_CHUNK) {
                let input = Tensor::new(chunk, &Device::Cpu)
                    .and_then(|t| t.unsqueeze(0))
                    .map_err(|e| err("input tensor", e))?;
                // `forward` keeps only the last position's logits, so each
                // slice hands back [1, 1, vocab] and the previous one is freed.
                last = Some(
                    self.weights
                        .forward(&input, pos)
                        .map_err(|e| err("forward", e))?,
                );
                pos += chunk.len();
            }
            last.ok_or_else(|| err("forward", candle_core::Error::Msg("empty prompt".into())))?
                .squeeze(0)
                .and_then(|t| t.squeeze(0))
                .map_err(|e| err("forward", e))?
        };

        let temp = (temperature > 0.0).then_some(temperature as f64);
        let mut sampler = LogitsProcessor::new(seed, temp, Some(0.9));
        let mut out_ids: Vec<u32> = Vec::new();
        let mut emitted = String::new();
        let mut pos = ids.len();
        let mut logits = logits;
        // A 360M model repeats a phrase forever without a penalty. The
        // window holds only generated tokens: seeding it with the prompt
        // suppresses the very identifiers a tool call must copy out of it
        // (a prompt-seeded window made Hammer answer `[{"name": "", ""}]`).
        let mut recent: std::collections::VecDeque<u32> = std::collections::VecDeque::new();
        for _ in 0..max_new {
            let token = sampler
                .sample(&penalised(&logits, &recent)?)
                .map_err(|e| err("sample", e))?;
            if self.stop_ids.contains(&token) {
                break;
            }
            recent.push_back(token);
            if recent.len() > REPEAT_WINDOW {
                recent.pop_front();
            }
            out_ids.push(token);
            // Stream the stable prefix. A trailing replacement char means the
            // last token split a multi-byte character; it is held back until
            // the next token completes it, so `emitted` stays a true prefix.
            let decoded = self.decode(&out_ids)?;
            let stable = cut_at_stop(&decoded).trim_end_matches('\u{FFFD}');
            if stable.len() > emitted.len() && stable.starts_with(&emitted) {
                let delta = stable[emitted.len()..].to_string();
                emitted.push_str(&delta);
                on_delta(&delta);
            }
            if pos + 1 >= self.n_ctx {
                break;
            }
            let input = Tensor::new(&[token], &Device::Cpu)
                .and_then(|t| t.unsqueeze(0))
                .map_err(|e| err("step tensor", e))?;
            logits = self
                .weights
                .forward(&input, pos)
                .and_then(|t| t.squeeze(0))
                .and_then(|t| t.squeeze(0))
                .map_err(|e| err("step forward", e))?;
            pos += 1;
        }

        Ok(GenOutput {
            text: cut_at_stop(&self.decode(&out_ids)?).trim().to_string(),
            prompt_tokens,
            completion_tokens: out_ids.len() as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chatml_prompt_frames_every_turn() {
        let p = chatml_prompt(
            "be brief",
            &[
                (TurnRole::User, "hi".into()),
                (TurnRole::Assistant, "hello".into()),
                (TurnRole::Tool, "42".into()),
            ],
        );
        assert!(p.starts_with("<|im_start|>system\nbe brief<|im_end|>\n"));
        assert!(p.contains("<|im_start|>user\nhi<|im_end|>\n"));
        assert!(p.contains("<|im_start|>assistant\nhello<|im_end|>\n"));
        assert!(p.contains("Tool output:\n42"));
        assert!(p.ends_with("<|im_start|>assistant\n"));
    }

    #[test]
    fn chatml_prompt_omits_an_empty_system() {
        let p = chatml_prompt("  ", &[(TurnRole::User, "hi".into())]);
        assert!(!p.contains("system"));
    }

    #[test]
    fn catalog_ids_are_unique_and_reachable() {
        let mut ids: Vec<_> = CATALOG.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), CATALOG.len());
        for entry in CATALOG {
            assert!(entry.gguf_url.starts_with("https://huggingface.co/"));
            assert!(entry.tokenizer_url.starts_with("https://huggingface.co/"));
            assert!(entry.bytes > 100_000_000);
            assert_eq!(catalog_entry(entry.id).map(|e| e.name), Some(entry.name));
        }
    }

    /// Real end-to-end check, opt-in: set `ASTRID_LOCAL_GGUF` and
    /// `ASTRID_LOCAL_TOKENIZER` to a downloaded model to run it.
    #[test]
    fn generates_from_a_real_model_when_asked() {
        let (Ok(gguf), Ok(tok)) = (
            std::env::var("ASTRID_LOCAL_GGUF"),
            std::env::var("ASTRID_LOCAL_TOKENIZER"),
        ) else {
            return;
        };
        let mut engine = LocalEngine::load(Path::new(&gguf), Path::new(&tok), 2048).unwrap();
        let mut streamed = String::new();
        let out = engine
            .generate_stream(
                &chatml_prompt("Answer in one short sentence.", &[(TurnRole::User, "Say hello.".into())]),
                24,
                0.0,
                7,
                &mut |delta| streamed.push_str(delta),
            )
            .unwrap();
        assert!(out.prompt_tokens > 0);
        assert!(!out.text.is_empty(), "model produced no text");
        assert_eq!(streamed.trim(), out.text, "deltas must assemble into the reply");
    }
}

#[cfg(test)]
mod template_tests {
    use super::*;

    #[test]
    fn renders_tools_as_json_not_a_python_repr() {
        // Hammer's template prints `tools|string`; a repr would teach the
        // model a format no parser accepts.
        let template = "<tools>\n{{ tools|string }}\n</tools>{{ add_generation_prompt }}";
        let tools = vec![serde_json::json!({"type": "function", "function": {"name": "shell_run"}})];
        let out = render_chat(
            template,
            &[(TurnRole::User, "list files".to_string())],
            &tools,
            false,
        )
        .expect("renders");
        let inner = out
            .split("<tools>")
            .nth(1)
            .and_then(|r| r.split("</tools>").next())
            .expect("tools block");
        let parsed: serde_json::Value =
            serde_json::from_str(inner.trim()).expect("the tools block must be valid JSON");
        assert_eq!(parsed[0]["function"]["name"], "shell_run");
    }

    #[test]
    fn no_tools_is_none_not_an_empty_list() {
        let template = "{%- if tools is not none %}HAS-TOOLS{%- endif %}";
        let out = render_chat(template, &[(TurnRole::User, "hi".to_string())], &[], false)
            .expect("renders");
        assert!(!out.contains("HAS-TOOLS"), "an empty list must read as none: {out}");
    }
}
