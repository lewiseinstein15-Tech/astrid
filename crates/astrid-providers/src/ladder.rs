//! The provider ladder (docs/PROTOCOLS.md §5): rungs walk in config order,
//! unconfigured rungs are honestly skipped, failures arm cooldowns, and the
//! offline agent always sits at the bottom so an answer is never a crash.
//! `ladder_slid` reports how many rungs were skipped before the winner — a
//! silent slide is a measurement bug, not a feature.

use crate::chat::{ChatRequest, Provider, StreamItem};
use crate::offline::OfflineProvider;
use crate::openai::OpenAICompatProvider;
use astrid_core::{Error, ProvidersConfig, Result};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Mutex};

/// Consecutive failures before a rung is sent to cooldown.
const COOLDOWN_AFTER_FAILURES: u32 = 3;
/// Default cooldown length when the provider sent no usable Retry-After.
const COOLDOWN_SECS: u64 = 30;
/// Never let a hostile/buggy `Retry-After` cool a rung for longer than this.
const MAX_COOLDOWN_SECS: u64 = 300;

#[derive(Debug, Clone)]
pub struct AttemptRecord {
    pub provider: String,
    pub skipped_reason: Option<String>,
    pub error: Option<String>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone)]
pub struct LadderResult {
    pub response: crate::chat::ChatResponse,
    pub provider_id: String,
    /// Rungs passed over before the winner — skipped (unconfigured /
    /// local-only / cooling down) or attempted-and-failed. A slide is always
    /// visible in the turn receipt; it is never silent.
    pub ladder_slid: usize,
    pub attempts: Vec<AttemptRecord>,
    pub model_calls: usize,
    /// Build 2: usage telemetry reported by the winning rung (radar §26),
    /// when it reports any — None keeps the receipt honest.
    pub usage: Option<crate::chat::Usage>,
}

/// Streaming variant of [`LadderResult`]: the receiver carries deltas and
/// exactly one terminal item. The ladder commits to a rung only after the
/// stream proves itself (first item is not `Failed`); a pre-commit failure
/// slides to the next rung exactly like a failed `chat`.
pub struct LadderStream {
    pub rx: mpsc::Receiver<StreamItem>,
    pub provider_id: String,
    pub ladder_slid: usize,
    pub attempts: Vec<AttemptRecord>,
    pub model_calls: usize,
    /// 0.1.6.2: the tool protocol the WINNING rung speaks. The session
    /// parses text-protocol tool blocks only for Text rungs, and narrates
    /// the pick so the user sees which path served.
    pub protocol: crate::protocol::RungProtocol,
    /// Build 2 (decisions A.20 gap): time-to-first-token of the WINNING
    /// call, measured by the ladder — rung start through the PROVEN first
    /// item. The session's fold starts after the proof, so only the ladder
    /// can measure this honestly.
    pub ttft_ms: u64,
}

/// Per-rung rolling health: consecutive failures and the armed cooldown.
#[derive(Debug, Default)]
struct RungHealth {
    cooldown_until: Option<Instant>,
    consecutive_failures: u32,
    /// Build 2: the last error this rung produced — the snapshot surfaces
    /// it so a cooling rung says WHY it is cooling.
    last_error: Option<String>,
}

/// Build 2: one rung's health at read time (see `health_snapshot`).
#[derive(Debug, Clone)]
pub struct RungHealthSnapshot {
    pub id: String,
    pub consecutive_failures: u32,
    /// Remaining cooldown in seconds; 0 = not cooling.
    pub cooldown_secs: u64,
    pub last_error: Option<String>,
}

struct Rung {
    id: String,
    /// `None` = unconfigured placeholder that is skipped without an attempt.
    provider: Option<Arc<dyn Provider>>,
    /// Why this rung is skipped without an attempt (unconfigured /
    /// local-only-blocked). Absent = the rung will actually serve.
    skip_reason: Option<String>,
}

pub struct ProviderLadder {
    rungs: Vec<Rung>,
    health: Mutex<HashMap<String, RungHealth>>,
    /// 0.1.6.2: bound on how long a rung may take to produce its FIRST
    /// stream item before the ladder narrates a failure and slides.
    first_token_timeout: Duration,
    /// Same bound for on-device rungs, which pay CPU load and prefill first.
    local_first_token_timeout: Duration,
}

/// The tool protocol an on-device model speaks: agent-tuned entries emit
/// hermes `<tool_call>` blocks, everything else gets the text protocol.
#[cfg(feature = "local-llm")]
fn local_protocol(cfg: &astrid_core::config::ProvidersConfig) -> crate::protocol::RungProtocol {
    use astrid_local_llm::ModelKind;
    match cfg
        .local
        .model_id
        .as_deref()
        .and_then(astrid_local_llm::catalog_entry)
        .map(|e| e.kind)
    {
        Some(ModelKind::Agent) => crate::protocol::RungProtocol::Hermes,
        _ => crate::protocol::RungProtocol::Text,
    }
}

/// key_ref → env var value. An unset or EMPTY env var yields no key, which is
/// valid: keyless lanes are first-class (PROTOCOLS.md §5).
fn resolve_key(key_ref: &Option<String>) -> Option<String> {
    match key_ref {
        Some(name) if !name.trim().is_empty() => std::env::var(name).ok().filter(|v| !v.is_empty()),
        _ => None,
    }
}

/// The OpenAI client surfaces `Retry-After` as `(retry-after Ns)` in the error
/// text; read it back here to arm an exactly-sized cooldown.
fn parse_retry_after(error: &str) -> Option<Duration> {
    let idx = error.find("retry-after ")?;
    let digits: String = error[idx + "retry-after ".len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits
        .parse::<u64>()
        .ok()
        .map(|s| Duration::from_secs(s.min(MAX_COOLDOWN_SECS)))
}

impl ProviderLadder {
    /// Build rungs in config order; a rung is configured iff the providers map
    /// holds the id with BOTH base_url and model set. Built-in rungs
    /// (kilo-auto/free, pollinations, llm7, ovhcloud) are always configured —
    /// a config entry for their id overrides the built-in endpoint.
    /// Unconfigured rungs stay as skipped placeholders so the ladder's shape
    /// is visible in receipts. The offline provider is appended last, always.
    pub fn from_config(cfg: &ProvidersConfig) -> Self {
        let mut rungs: Vec<Rung> = Vec::new();
        // The on-device model, when installed, is tried first: free, private
        // and network-free. A half-finished download is ignored outright so
        // it cannot shadow the rungs that work.
        #[cfg(feature = "local-llm")]
        if cfg.local.is_ready() {
            if let (Some(gguf), Some(tokenizer)) =
                (cfg.local.model_path.as_ref(), cfg.local.tokenizer_path.as_ref())
            {
                rungs.push(Rung {
                    id: crate::local::LOCAL_RUNG_ID.to_string(),
                    provider: Some(Arc::new(
                        crate::local::LocalProvider::new(
                            gguf.clone(),
                            tokenizer.clone(),
                            cfg.local.n_ctx,
                            cfg.local.max_tokens,
                            cfg.local.temperature,
                            local_protocol(cfg),
                        ),
                    )),
                    skip_reason: None,
                });
            }
        }
        for id in &cfg.ladder {
            // The on-device rung is already prepended above (or absent when
            // no model is installed) — never duplicate it as a placeholder.
            #[cfg(feature = "local-llm")]
            if id == crate::local::LOCAL_RUNG_ID {
                continue;
            }
            // Built-in rungs serve without any config entry; a config entry
            // with a base_url overrides the built-in endpoint entirely.
            if let Some(b) = crate::builtin::builtin_rung(id) {
                let overridden = cfg
                    .providers
                    .get(id)
                    .is_some_and(|p| p.base_url.is_some() && p.model.is_some());
                if !overridden {
                    let skip_reason = if cfg.local_only {
                        Some(format!(
                            "local_only=true excludes built-in endpoint {}",
                            b.base_url
                        ))
                    } else {
                        None
                    };
                    rungs.push(Rung {
                        id: id.clone(),
                        provider: Some(Arc::new(crate::builtin::builtin_provider(
                            id,
                        )
                        .expect("builtin_rung matched so the provider exists"))),
                        skip_reason,
                    });
                    continue;
                }
            }
            let pc = cfg.providers.get(id);
            let configured = pc.is_some_and(|p| p.base_url.is_some() && p.model.is_some());
            if !configured {
                let missing = match pc {
                    None => "no [providers] entry".to_string(),
                    Some(p) => match (&p.base_url, &p.model) {
                        (None, None) => "missing base_url and model".to_string(),
                        (None, Some(_)) => "missing base_url".to_string(),
                        (Some(_), None) => "missing model".to_string(),
                        _ => "unconfigured".to_string(),
                    },
                };
                rungs.push(Rung {
                    id: id.clone(),
                    provider: None,
                    skip_reason: Some(format!("unconfigured ({missing})")),
                });
                continue;
            }
            let p = pc.expect("checked above");
            let base_url = p.base_url.clone().expect("checked above");
            let model = p.model.clone().expect("checked above");
            let key = p
                .key
                .clone()
                .filter(|k| !k.is_empty())
                .or_else(|| resolve_key(&p.key_ref));
            let protocol = p
                .protocol
                .as_deref()
                .map(crate::protocol::RungProtocol::from_config_value)
                .unwrap_or(crate::protocol::RungProtocol::Native);
            let provider: Arc<dyn Provider> = Arc::new(
                OpenAICompatProvider::new(id, &base_url, &model, key).with_protocol(protocol),
            );
            let skip_reason = if cfg.local_only && !provider.is_local() {
                Some(format!(
                    "local_only=true excludes non-loopback endpoint {base_url}"
                ))
            } else {
                None
            };
            rungs.push(Rung {
                id: id.clone(),
                provider: Some(provider),
                skip_reason,
            });
        }
        rungs.push(Rung {
            id: "offline".to_string(),
            provider: Some(Arc::new(OfflineProvider)),
            skip_reason: None,
        });
        Self {
            rungs,
            health: Mutex::new(HashMap::new()),
            first_token_timeout: Duration::from_secs(cfg.first_token_timeout_secs.max(1)),
            local_first_token_timeout: Duration::from_secs(cfg.local_first_token_secs.max(1)),
        }
    }

    /// How long a rung gets to prove itself. An on-device rung loads the
    /// model and prefills on the CPU before its first token; judging it by
    /// the network budget is what made every local turn slide to a remote
    /// rung on the phone.
    fn first_token_budget(&self, provider: &dyn Provider) -> Duration {
        if provider.is_on_device() {
            self.local_first_token_timeout
        } else {
            self.first_token_timeout
        }
    }

    /// Build 2 (decisions A.20 gap): snapshot the per-rung rolling health —
    /// consecutive failures, remaining cooldown and the last error — so the
    /// Settings screen can show WHY a rung would be skipped. Every rung is
    /// reported; a healthy rung reads zeros with no error.
    pub async fn health_snapshot(&self) -> Vec<RungHealthSnapshot> {
        let health = self.health.lock().await;
        self.rungs
            .iter()
            .map(|rung| {
                let entry = health.get(&rung.id);
                RungHealthSnapshot {
                    id: rung.id.clone(),
                    consecutive_failures: entry.map(|h| h.consecutive_failures).unwrap_or(0),
                    cooldown_secs: entry
                        .and_then(|h| h.cooldown_until)
                        .and_then(|until| until.checked_duration_since(Instant::now()))
                        .map(|d| d.as_secs() + 1)
                        .unwrap_or(0),
                    last_error: entry.and_then(|h| h.last_error.clone()),
                }
            })
            .collect()
    }

    pub async fn chat(&self, req: &ChatRequest) -> Result<LadderResult> {
        let mut attempts: Vec<AttemptRecord> = Vec::new();
        let mut model_calls: usize = 0;
        let mut slid: usize = 0;
        let mut last_error: Option<String> = None;

        for rung in &self.rungs {
            let Some(provider) = &rung.provider else {
                attempts.push(AttemptRecord {
                    provider: rung.id.clone(),
                    skipped_reason: Some(
                        rung.skip_reason
                            .clone()
                            .unwrap_or_else(|| "unconfigured".into()),
                    ),
                    error: None,
                    latency_ms: 0,
                });
                slid += 1;
                continue;
            };
            if let Some(reason) = &rung.skip_reason {
                attempts.push(AttemptRecord {
                    provider: rung.id.clone(),
                    skipped_reason: Some(reason.clone()),
                    error: None,
                    latency_ms: 0,
                });
                slid += 1;
                continue;
            }

            // Cooldown check (guard scoped so it never spans an await).
            {
                let mut health = self.health.lock().await;
                let entry = health.entry(rung.id.clone()).or_default();
                if let Some(until) = entry.cooldown_until {
                    if Instant::now() < until {
                        let remaining = until
                            .checked_duration_since(Instant::now())
                            .map(|d| d.as_secs() + 1)
                            .unwrap_or(1);
                        let reason = format!(
                            "cooldown until +{remaining}s (armed after {} consecutive failures)",
                            entry.consecutive_failures
                        );
                        attempts.push(AttemptRecord {
                            provider: rung.id.clone(),
                            skipped_reason: Some(reason),
                            error: None,
                            latency_ms: 0,
                        });
                        slid += 1;
                        continue;
                    }
                }
            }

            // Real attempt — this rung serves or records an error.
            let started = Instant::now();
            model_calls += 1;
            match provider.chat(req).await {
                Ok(response) => {
                    let latency_ms = started.elapsed().as_millis() as u64;
                    attempts.push(AttemptRecord {
                        provider: rung.id.clone(),
                        skipped_reason: None,
                        error: None,
                        latency_ms,
                    });
                    let mut health = self.health.lock().await;
                    *health.entry(rung.id.clone()).or_default() = RungHealth::default();
                    return Ok(LadderResult {
                        usage: response.usage.clone(),
                        response,
                        provider_id: rung.id.clone(),
                        ladder_slid: slid,
                        attempts,
                        model_calls,
                    });
                }
                Err(e) => {
                    let latency_ms = started.elapsed().as_millis() as u64;
                    let error = e.to_string();
                    attempts.push(AttemptRecord {
                        provider: rung.id.clone(),
                        skipped_reason: None,
                        error: Some(error.clone()),
                        latency_ms,
                    });
                    slid += 1; // a failed rung also passed the request down
                    tracing::warn!(provider = %rung.id, error = %error, "ladder rung failed; sliding");
                    let mut health = self.health.lock().await;
                    let entry = health.entry(rung.id.clone()).or_default();
                    entry.consecutive_failures += 1;
                    // Build 2: remember WHY — the health snapshot surfaces it.
                    entry.last_error = Some(error.clone());
                    if entry.consecutive_failures >= COOLDOWN_AFTER_FAILURES {
                        let secs = parse_retry_after(&error)
                            .map(|d| d.as_secs())
                            .filter(|s| *s > 0)
                            .unwrap_or(COOLDOWN_SECS);
                        entry.cooldown_until = Some(Instant::now() + Duration::from_secs(secs));
                        tracing::warn!(provider = %rung.id, secs, "rung sent to cooldown");
                    }
                    last_error = Some(error);
                }
            }
        }

        // The offline rung cannot fail; reaching here means every rung failed.
        Err(Error::Provider(last_error.unwrap_or_else(|| {
            "all ladder rungs failed (including offline)".to_string()
        })))
    }

    /// One line per rung for `astrid doctor`:
    /// `id: configured | unconfigured | local-only-blocked`.
    pub fn rung_summary(&self) -> Vec<String> {
        self.rungs
            .iter()
            .map(|r| {
                let state = if r.provider.is_none() {
                    "unconfigured"
                } else if r.skip_reason.is_some() {
                    "local-only-blocked"
                } else {
                    "configured"
                };
                format!("{}: {}", r.id, state)
            })
            .collect()
    }

    /// True when any rung besides the offline floor is configured and able to
    /// serve. The small-talk lane uses this to decide between a budgeted
    /// model reply and the deterministic pool: when only offline can serve,
    /// "hi" must never cost a model call.
    pub fn has_serving_rung(&self) -> bool {
        self.rungs
            .iter()
            .any(|r| r.provider.is_some() && r.skip_reason.is_none() && r.id != "offline")
    }

    /// Streaming walk: same rung order, skips and cooldowns as [`Self::chat`],
    /// but the winning rung is decided by its stream's first item. A rung
    /// whose stream fails before proving itself slides to the next rung.
    pub async fn chat_stream(&self, req: &ChatRequest) -> Result<LadderStream> {
        let mut attempts: Vec<AttemptRecord> = Vec::new();
        let mut model_calls: usize = 0;
        let mut slid: usize = 0;
        let mut last_error: Option<String> = None;

        for rung in &self.rungs {
            let Some(provider) = &rung.provider else {
                attempts.push(AttemptRecord {
                    provider: rung.id.clone(),
                    skipped_reason: Some(
                        rung.skip_reason
                            .clone()
                            .unwrap_or_else(|| "unconfigured".into()),
                    ),
                    error: None,
                    latency_ms: 0,
                });
                slid += 1;
                continue;
            };
            if let Some(reason) = &rung.skip_reason {
                attempts.push(AttemptRecord {
                    provider: rung.id.clone(),
                    skipped_reason: Some(reason.clone()),
                    error: None,
                    latency_ms: 0,
                });
                slid += 1;
                continue;
            }

            // Cooldown check (guard scoped so it never spans an await).
            {
                let mut health = self.health.lock().await;
                let entry = health.entry(rung.id.clone()).or_default();
                if let Some(until) = entry.cooldown_until {
                    if Instant::now() < until {
                        let remaining = until
                            .checked_duration_since(Instant::now())
                            .map(|d| d.as_secs() + 1)
                            .unwrap_or(1);
                        let reason = format!(
                            "cooldown until +{remaining}s (armed after {} consecutive failures)",
                            entry.consecutive_failures
                        );
                        attempts.push(AttemptRecord {
                            provider: rung.id.clone(),
                            skipped_reason: Some(reason),
                            error: None,
                            latency_ms: 0,
                        });
                        slid += 1;
                        continue;
                    }
                }
            }

            // 0.1.6.2: the rung's tool protocol decides the WIRE request.
            // Text rungs lose the native tools and get the JSON-block
            // teaching prompt instead; Native rungs pass through untouched.
            let rung_protocol = provider.protocol();
            // On-device rungs build their own prompt from the model's chat
            // template, so hand them the request untouched — a transform here
            // would bury the tools in the system message where the template
            // never looks.
            let effective_req = if provider.is_on_device() {
                req.clone()
            } else {
                match rung_protocol {
                    crate::protocol::RungProtocol::Text => {
                        crate::protocol::text_protocol_request(req)
                    }
                    crate::protocol::RungProtocol::Hermes => {
                        crate::protocol::hermes_protocol_request(req)
                    }
                    crate::protocol::RungProtocol::Native => req.clone(),
                }
            };
            let started = Instant::now();
            model_calls += 1;
            let mut rx = match provider.chat_stream(&effective_req).await {
                Ok(rx) => rx,
                Err(e) => {
                    self.note_failure(&rung.id, &e.to_string()).await;
                    attempts.push(AttemptRecord {
                        provider: rung.id.clone(),
                        skipped_reason: None,
                        error: Some(e.to_string()),
                        latency_ms: started.elapsed().as_millis() as u64,
                    });
                    slid += 1;
                    last_error = Some(e.to_string());
                    continue;
                }
            };

            // The stream must prove itself before the ladder commits —
            // bounded by the FIRST-TOKEN timeout (0.1.6.2): a rung that
            // connects but never produces its first item must not hold the
            // turn hostage (the 0.1.6.x phone stuck on `thinking` for up to
            // the 300 s request timeout per rung). On-device rungs get their
            // own, longer bound: loading and prefilling a GGUF is CPU work
            // that no network budget can cover.
            let budget = self.first_token_budget(provider.as_ref());
            let proven = tokio::time::timeout(budget, rx.recv()).await;
            match proven {
                Err(_elapsed) => {
                    let e = format!(
                        "did not answer within {} s (first-token timeout)",
                        budget.as_secs()
                    );
                    self.note_failure(&rung.id, &e).await;
                    attempts.push(AttemptRecord {
                        provider: rung.id.clone(),
                        skipped_reason: None,
                        error: Some(e.clone()),
                        latency_ms: started.elapsed().as_millis() as u64,
                    });
                    slid += 1;
                    tracing::warn!(provider = %rung.id, error = %e, "first-token timeout; sliding");
                    last_error = Some(e);
                    continue;
                }
                Ok(Some(StreamItem::Failed(e))) => {
                    self.note_failure(&rung.id, &e).await;
                    attempts.push(AttemptRecord {
                        provider: rung.id.clone(),
                        skipped_reason: None,
                        error: Some(e.clone()),
                        latency_ms: started.elapsed().as_millis() as u64,
                    });
                    slid += 1;
                    tracing::warn!(provider = %rung.id, error = %e, "stream failed before commit; sliding");
                    last_error = Some(e);
                    continue;
                }
                Ok(Some(item)) => {
                    // Build 2 (A.20): the honest ttft — rung start through
                    // the proven first item; the session cannot measure it
                    // (its fold begins after the proof).
                    let ttft_ms = started.elapsed().as_millis() as u64;
                    attempts.push(AttemptRecord {
                        provider: rung.id.clone(),
                        skipped_reason: None,
                        error: None,
                        latency_ms: started.elapsed().as_millis() as u64,
                    });
                    let mut health = self.health.lock().await;
                    *health.entry(rung.id.clone()).or_default() = RungHealth::default();
                    drop(health);
                    // Forward the proven item plus the rest of the stream.
                    let (tx, out_rx) = mpsc::channel::<StreamItem>(256);
                    tokio::spawn(async move {
                        let _ = tx.send(item).await;
                        while let Some(x) = rx.recv().await {
                            if tx.send(x).await.is_err() {
                                return;
                            }
                        }
                    });
                    return Ok(LadderStream {
                        rx: out_rx,
                        provider_id: rung.id.clone(),
                        ladder_slid: slid,
                        attempts,
                        model_calls,
                        protocol: rung_protocol,
                        ttft_ms,
                    });
                }
                Ok(None) => {
                    let e = "stream closed without items".to_string();
                    self.note_failure(&rung.id, &e).await;
                    attempts.push(AttemptRecord {
                        provider: rung.id.clone(),
                        skipped_reason: None,
                        error: Some(e.clone()),
                        latency_ms: started.elapsed().as_millis() as u64,
                    });
                    slid += 1;
                    last_error = Some(e);
                }
            }
        }

        Err(Error::Provider(last_error.unwrap_or_else(|| {
            "all ladder rungs failed (including offline)".to_string()
        })))
    }

    /// Shared failure bookkeeping: consecutive-failure count and cooldown arming.
    async fn note_failure(&self, id: &str, error: &str) {
        let mut health = self.health.lock().await;
        let entry = health.entry(id.to_string()).or_default();
        entry.consecutive_failures += 1;
        // Build 2: remember WHY — the health snapshot surfaces it.
        entry.last_error = Some(error.to_string());
        if entry.consecutive_failures >= COOLDOWN_AFTER_FAILURES {
            let secs = parse_retry_after(error)
                .map(|d| d.as_secs())
                .filter(|s| *s > 0)
                .unwrap_or(COOLDOWN_SECS);
            entry.cooldown_until = Some(Instant::now() + Duration::from_secs(secs));
            tracing::warn!(provider = %id, secs, "rung sent to cooldown");
        }
    }
}

#[cfg(test)]
mod tests {
    // Tests build configs as "default, then set the few fields this case
    // cares about" — clearer to read than a 20-field struct literal.
    #![allow(clippy::field_reassign_with_default)]
    use super::*;
    use crate::chat::{ChatMessage, ToolSpec};

    /// A phone spends tens of seconds loading a GGUF and prefilling before
    /// its first token. Judging that by the 30 s network budget is what made
    /// every local turn slide to a remote rung.
    #[cfg(feature = "local-llm")]
    #[test]
    fn on_device_rungs_get_a_longer_first_token_budget() {
        let mut cfg = astrid_core::config::ProvidersConfig::default();
        cfg.first_token_timeout_secs = 30;
        cfg.local_first_token_secs = 180;
        let ladder = ProviderLadder::from_config(&cfg);
        let local = crate::local::LocalProvider::with_loader(
            std::path::Path::new("test.gguf"),
            64,
            0.7,
            || Err(astrid_core::Error::Provider("not loaded in this test".into())),
        );
        assert_eq!(
            ladder.first_token_budget(&local),
            Duration::from_secs(180),
            "the on-device rung must not be judged by the network budget"
        );
        assert_eq!(
            ladder.first_token_budget(&OfflineProvider),
            Duration::from_secs(30)
        );
    }

    fn req() -> ChatRequest {
        ChatRequest {
            system: String::new(),
            messages: vec![ChatMessage::user("hi")],
            tools: Vec::<ToolSpec>::new(),
            temperature: 0.0,
            max_tokens: None,
        }
    }

    fn provider_cfg(base_url: &str) -> astrid_core::ProviderConfig {
        astrid_core::ProviderConfig {
            base_url: Some(base_url.to_string()),
            model: Some("test-model".to_string()),
            key_ref: None,
            key: None,
            protocol: None,
        }
    }

    /// Explicitly empty ladder — tests that mean "no rungs configured".
    /// (ProvidersConfig::default() now carries the built-in rungs.)
    fn empty_cfg() -> ProvidersConfig {
        ProvidersConfig {
            ladder: vec![],
            local_only: false,
            providers: std::collections::BTreeMap::new(),
            first_token_timeout_secs: 30,
            local_first_token_secs: 180,
            local: astrid_core::config::LocalModelConfig::default(),
        }
    }

    #[tokio::test]
    async fn empty_config_offline_serves_with_zero_slide() {
        let ladder = ProviderLadder::from_config(&empty_cfg());
        let out = ladder.chat(&req()).await.unwrap();
        assert_eq!(out.provider_id, "offline");
        assert_eq!(out.response.provider, "offline");
        assert_eq!(out.ladder_slid, 0);
        assert_eq!(out.model_calls, 1);
        assert_eq!(out.attempts.len(), 1);
        assert!(out.attempts[0].skipped_reason.is_none());
    }

    #[tokio::test]
    async fn local_only_excludes_non_loopback_endpoints() {
        let mut cfg = ProvidersConfig::default();
        cfg.local_only = true;
        cfg.ladder = vec!["remote".into()];
        cfg.providers
            .insert("remote".into(), provider_cfg("https://example.com/v1"));
        let ladder = ProviderLadder::from_config(&cfg);
        let out = ladder.chat(&req()).await.unwrap();
        // Offline serves; the remote rung was skipped without a model call.
        assert_eq!(out.provider_id, "offline");
        assert_eq!(out.ladder_slid, 1);
        assert_eq!(out.model_calls, 1);
        let skipped = &out.attempts[0];
        assert_eq!(skipped.provider, "remote");
        assert!(skipped
            .skipped_reason
            .as_deref()
            .unwrap()
            .contains("local_only"));
    }

    #[tokio::test]
    async fn local_only_keeps_loopback_rung() {
        // A loopback endpoint is local, so local_only must NOT exclude it; the
        // rung is attempted (and fails against the dead port) before sliding.
        let mut cfg = ProvidersConfig::default();
        cfg.local_only = true;
        cfg.ladder = vec!["ollama".into()];
        cfg.providers
            .insert("ollama".into(), provider_cfg("http://127.0.0.1:9/v1"));
        let ladder = ProviderLadder::from_config(&cfg);
        let out = ladder.chat(&req()).await.unwrap();
        assert_eq!(out.provider_id, "offline");
        assert_eq!(out.ladder_slid, 1);
        assert!(out.attempts[0].error.is_some());
        assert_eq!(out.model_calls, 2);
    }

    #[tokio::test]
    async fn unconfigured_rung_is_skipped_and_not_counted() {
        let mut cfg = ProvidersConfig::default();
        cfg.ladder = vec!["ghost".into()];
        // No entry in providers map at all.
        let ladder = ProviderLadder::from_config(&cfg);
        let out = ladder.chat(&req()).await.unwrap();
        assert_eq!(out.provider_id, "offline");
        assert_eq!(out.ladder_slid, 1);
        assert_eq!(out.model_calls, 1);
        assert!(out.attempts[0]
            .skipped_reason
            .as_deref()
            .unwrap()
            .contains("unconfigured"));

        // Partially configured (model set, base_url missing) also skips.
        let mut cfg = ProvidersConfig::default();
        cfg.ladder = vec!["half".into()];
        cfg.providers.insert(
            "half".into(),
            astrid_core::ProviderConfig {
                base_url: None,
                model: Some("m".into()),
                key_ref: None,
                key: None,
                protocol: None,
            },
        );
        let ladder = ProviderLadder::from_config(&cfg);
        let out = ladder.chat(&req()).await.unwrap();
        assert!(out.attempts[0]
            .skipped_reason
            .as_deref()
            .unwrap()
            .contains("base_url"));
    }

    #[tokio::test]
    async fn http_500_falls_through_to_offline() {
        let base = crate::test_support::spawn_mock(crate::test_support::ERR_500_BODY).await;
        let mut cfg = ProvidersConfig::default();
        cfg.ladder = vec!["mock".into()];
        cfg.providers.insert("mock".into(), provider_cfg(&base));
        let ladder = ProviderLadder::from_config(&cfg);
        let out = ladder.chat(&req()).await.unwrap();
        assert_eq!(out.provider_id, "offline");
        assert_eq!(out.ladder_slid, 1);
        assert_eq!(out.model_calls, 2);
        assert_eq!(out.attempts[0].provider, "mock");
        assert!(out.attempts[0]
            .error
            .as_deref()
            .unwrap()
            .contains("HTTP 500"));
        assert!(out.attempts[1].skipped_reason.is_none());
    }

    #[tokio::test]
    async fn http_200_rung_wins_without_sliding() {
        let base = crate::test_support::spawn_mock(crate::test_support::OK_BODY).await;
        let mut cfg = ProvidersConfig::default();
        cfg.ladder = vec!["mock".into()];
        cfg.providers.insert("mock".into(), provider_cfg(&base));
        let ladder = ProviderLadder::from_config(&cfg);
        let out = ladder.chat(&req()).await.unwrap();
        assert_eq!(out.provider_id, "mock");
        assert_eq!(out.ladder_slid, 0);
        assert_eq!(out.model_calls, 1);
        assert_eq!(out.response.content.as_deref(), Some("pong"));
    }

    #[tokio::test]
    async fn three_consecutive_failures_arm_cooldown() {
        let base = crate::test_support::spawn_mock(crate::test_support::ERR_500_BODY).await;
        let mut cfg = ProvidersConfig::default();
        cfg.ladder = vec!["mock".into()];
        cfg.providers.insert("mock".into(), provider_cfg(&base));
        let ladder = ProviderLadder::from_config(&cfg);

        // Three calls: each fails over to offline; the third arms the cooldown.
        for _ in 0..3 {
            let out = ladder.chat(&req()).await.unwrap();
            assert_eq!(out.provider_id, "offline");
        }
        // Fourth call: the mock rung is skipped for cooldown, not attempted.
        let out = ladder.chat(&req()).await.unwrap();
        assert_eq!(out.provider_id, "offline");
        assert_eq!(out.model_calls, 1);
        assert_eq!(out.attempts.len(), 2);
        let skipped = &out.attempts[0];
        assert!(skipped
            .skipped_reason
            .as_deref()
            .unwrap()
            .starts_with("cooldown until"));
        assert_eq!(out.ladder_slid, 1);
    }

    #[tokio::test]
    async fn retry_after_arms_shorter_cooldown() {
        let base =
            crate::test_support::spawn_mock(crate::test_support::ERR_500_WITH_RETRY_AFTER).await;
        let mut cfg = ProvidersConfig::default();
        cfg.ladder = vec!["mock".into()];
        cfg.providers.insert("mock".into(), provider_cfg(&base));
        let ladder = ProviderLadder::from_config(&cfg);

        for _ in 0..3 {
            ladder.chat(&req()).await.unwrap();
        }
        // Retry-After 7s (< the 30s default) expires quickly: after it lapses
        // the rung is attempted again rather than skipped.
        tokio::time::sleep(Duration::from_millis(7500)).await;
        let out = ladder.chat(&req()).await.unwrap();
        assert_eq!(out.model_calls, 2, "cooldown should have expired");
        assert!(out.attempts[0].error.is_some());
    }

    #[test]
    fn rung_summary_reports_states() {
        let ladder = ProviderLadder::from_config(&empty_cfg());
        assert_eq!(
            ladder.rung_summary(),
            vec!["offline: configured".to_string()]
        );

        let mut cfg = ProvidersConfig::default();
        cfg.local_only = true;
        cfg.ladder = vec!["ghost".into(), "remote".into()];
        cfg.providers
            .insert("remote".into(), provider_cfg("https://example.com/v1"));
        cfg.providers
            .insert("ghost".into(), astrid_core::ProviderConfig::default());
        let ladder = ProviderLadder::from_config(&cfg);
        assert_eq!(
            ladder.rung_summary(),
            vec![
                "ghost: unconfigured".to_string(),
                "remote: local-only-blocked".to_string(),
                "offline: configured".to_string(),
            ]
        );
    }

    #[test]
    fn key_resolution_treats_empty_env_as_keyless() {
        // Unknown env var name → no key (valid keyless lane).
        assert_eq!(resolve_key(&Some("ASTRID_NO_SUCH_VAR_XYZ".into())), None);
        assert_eq!(resolve_key(&None), None);
        assert_eq!(resolve_key(&Some(String::new())), None);
        std::env::set_var("ASTRID_TEST_KEY_PRESENT", "sk-abc");
        assert_eq!(
            resolve_key(&Some("ASTRID_TEST_KEY_PRESENT".into())),
            Some("sk-abc".into())
        );
        std::env::set_var("ASTRID_TEST_KEY_EMPTY", "");
        assert_eq!(resolve_key(&Some("ASTRID_TEST_KEY_EMPTY".into())), None);
    }

    #[test]
    fn parse_retry_after_reads_seconds() {
        assert_eq!(
            parse_retry_after("x: HTTP 429 boom (retry-after 12s)"),
            Some(Duration::from_secs(12))
        );
        assert_eq!(parse_retry_after("no marker here"), None);
        assert_eq!(parse_retry_after("(retry-after Ns)"), None);
    }

    async fn drain_stream(mut s: LadderStream) -> Vec<StreamItem> {
        let mut items = Vec::new();
        while let Some(item) = s.rx.recv().await {
            items.push(item);
        }
        items
    }

    #[tokio::test]
    async fn first_token_timeout_slides_to_the_next_rung() {
        // A rung that accepts the connection but never produces an item
        // must not hold the turn: the timeout narrates a failure and the
        // ladder slides to offline (the 0.1.6.x phone hung here for 300 s).
        let base = crate::test_support::spawn_hang_mock().await;
        let mut cfg = ProvidersConfig {
            ladder: vec!["hang".into()],
            local_only: false,
            providers: std::collections::BTreeMap::new(),
            first_token_timeout_secs: 1,
            local_first_token_secs: 180,
            local: astrid_core::config::LocalModelConfig::default(),
        };
        cfg.providers.insert(
            "hang".into(),
            astrid_core::ProviderConfig {
                base_url: Some(base),
                model: Some("m".into()),
                key_ref: None,
                key: None,
                protocol: None,
            },
        );
        let ladder = ProviderLadder::from_config(&cfg);
        let started = std::time::Instant::now();
        let out = ladder.chat_stream(&req()).await.unwrap();
        assert_eq!(out.provider_id, "offline", "timeout must slide");
        assert_eq!(out.ladder_slid, 1);
        let err = out.attempts[0].error.clone().unwrap_or_default();
        assert!(err.contains("first-token timeout"), "got: {err}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the wait must be bounded, took {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn text_protocol_rung_gets_the_teaching_prompt_and_no_native_tools() {
        let base = crate::test_support::spawn_echo_body_mock().await;
        let mut cfg = ProvidersConfig {
            ladder: vec!["weak".into()],
            local_only: false,
            providers: std::collections::BTreeMap::new(),
            first_token_timeout_secs: 30,
            local_first_token_secs: 180,
            local: astrid_core::config::LocalModelConfig::default(),
        };
        cfg.providers.insert(
            "weak".into(),
            astrid_core::ProviderConfig {
                base_url: Some(base),
                model: Some("m".into()),
                key_ref: None,
                key: None,
                protocol: Some("text".into()),
            },
        );
        let ladder = ProviderLadder::from_config(&cfg);
        let mut out = ladder
            .chat_stream(&ChatRequest {
                system: "base system".into(),
                messages: vec![ChatMessage {
                    role: crate::chat::Role::User,
                    content: "run ls".into(),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                }],
                tools: vec![crate::chat::ToolSpec {
                    name: "shell".into(),
                    description: "run".into(),
                    parameters_json_schema: serde_json::json!({}),
                }],
                temperature: 0.2,
                max_tokens: None,
            })
            .await
            .unwrap();
        assert_eq!(out.protocol, crate::protocol::RungProtocol::Text);
        let mut items = Vec::new();
        while let Some(x) = out.rx.recv().await {
            items.push(x);
        }
        let content = match items.last() {
            Some(crate::chat::StreamItem::Final(r)) => r.content.clone().unwrap_or_default(),
            other => panic!("expected final, got {other:?}"),
        };
        assert!(content.contains("## Tool use"), "prompt must teach the protocol");
        assert!(!content.contains("\"tools\":"), "native tools must be stripped");
    }

    #[tokio::test]
    async fn native_rung_keeps_tools_and_protocol_field() {
        let base = crate::test_support::spawn_echo_body_mock().await;
        let mut cfg = ProvidersConfig {
            ladder: vec!["nat".into()],
            local_only: false,
            providers: std::collections::BTreeMap::new(),
            first_token_timeout_secs: 30,
            local_first_token_secs: 180,
            local: astrid_core::config::LocalModelConfig::default(),
        };
        cfg.providers.insert(
            "nat".into(),
            astrid_core::ProviderConfig {
                base_url: Some(base),
                model: Some("m".into()),
                key_ref: None,
                key: None,
                protocol: None,
            },
        );
        let ladder = ProviderLadder::from_config(&cfg);
        let mut out = ladder
            .chat_stream(&ChatRequest {
                system: "base system".into(),
                messages: vec![ChatMessage {
                    role: crate::chat::Role::User,
                    content: "run ls".into(),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                }],
                tools: vec![crate::chat::ToolSpec {
                    name: "shell".into(),
                    description: "run".into(),
                    parameters_json_schema: serde_json::json!({}),
                }],
                temperature: 0.2,
                max_tokens: None,
            })
            .await
            .unwrap();
        assert_eq!(out.protocol, crate::protocol::RungProtocol::Native);
        let mut items = Vec::new();
        while let Some(x) = out.rx.recv().await {
            items.push(x);
        }
        let content = match items.last() {
            Some(crate::chat::StreamItem::Final(r)) => r.content.clone().unwrap_or_default(),
            other => panic!("expected final, got {other:?}"),
        };
        assert!(content.contains("\"tools\""), "native rung keeps its tools, echoed: {content}");
        assert!(!content.contains("## Tool use"));
    }

    #[tokio::test]
    async fn builtin_rungs_lead_the_default_ladder_and_hermetic_mode_skips_them() {
        // Fresh-install default: the four built-in keyless rungs, then offline.
        let ladder = ProviderLadder::from_config(&ProvidersConfig::default());
        let summary = ladder.rung_summary();
        assert_eq!(
            summary.len(),
            5,
            "kilo, pollinations, llm7, ovhcloud, offline"
        );
        assert!(summary[0].starts_with("kilo-auto/free"), "{}", summary[0]);
        assert!(summary[1].starts_with("pollinations"), "{}", summary[1]);
        assert!(summary[2].starts_with("llm7"), "{}", summary[2]);
        assert!(summary[3].starts_with("ovhcloud"), "{}", summary[3]);
        assert!(summary[4].starts_with("offline"), "{}", summary[4]);

        // Hermetic mode excludes the built-ins WITHOUT hiding them: each
        // attempt carries its skip reason, then offline serves.
        let mut cfg = ProvidersConfig::default();
        cfg.local_only = true;
        let ladder = ProviderLadder::from_config(&cfg);
        let out = ladder.chat(&req()).await.unwrap();
        assert_eq!(out.provider_id, "offline");
        assert_eq!(out.ladder_slid, 4, "all four built-ins skipped as local_only");
        let reasons: Vec<&str> = out
            .attempts
            .iter()
            .filter_map(|a| a.skipped_reason.as_deref())
            .collect();
        assert_eq!(reasons.len(), 4);
        assert!(reasons.iter().all(|r| r.contains("local_only=true")));
    }

    #[tokio::test]
    async fn streaming_offline_serves_final_without_deltas() {
        let ladder = ProviderLadder::from_config(&empty_cfg());
        let out = ladder.chat_stream(&req()).await.unwrap();
        assert_eq!(out.provider_id, "offline");
        assert_eq!(out.ladder_slid, 0);
        assert_eq!(out.model_calls, 1);
        let items = drain_stream(out).await;
        assert_eq!(items.len(), 1, "offline emits exactly one terminal item");
        assert!(matches!(items[0], StreamItem::Final(_)));
    }

    #[tokio::test]
    async fn streaming_failure_before_commit_slides_to_offline() {
        let base = crate::test_support::spawn_mock(crate::test_support::ERR_500_BODY).await;
        let mut cfg = ProvidersConfig::default();
        cfg.ladder = vec!["mock".into()];
        cfg.providers.insert("mock".into(), provider_cfg(&base));
        let ladder = ProviderLadder::from_config(&cfg);
        let out = ladder.chat_stream(&req()).await.unwrap();
        assert_eq!(out.provider_id, "offline", "failed stream must slide");
        assert_eq!(out.ladder_slid, 1);
        assert!(out.attempts[0].error.as_deref().unwrap().contains("HTTP 500"));
        let items = drain_stream(out).await;
        assert!(matches!(items.last(), Some(StreamItem::Final(_))));
    }

    #[tokio::test]
    async fn streaming_cooldown_skips_rung_like_chat() {
        let base = crate::test_support::spawn_mock(crate::test_support::ERR_500_BODY).await;
        let mut cfg = ProvidersConfig::default();
        cfg.ladder = vec!["mock".into()];
        cfg.providers.insert("mock".into(), provider_cfg(&base));
        let ladder = ProviderLadder::from_config(&cfg);
        for _ in 0..3 {
            let out = ladder.chat_stream(&req()).await.unwrap();
            assert_eq!(out.provider_id, "offline");
        }
        let out = ladder.chat_stream(&req()).await.unwrap();
        assert_eq!(out.attempts.len(), 2, "cooldown must skip the mock rung");
        assert!(out.attempts[0]
            .skipped_reason
            .as_deref()
            .unwrap()
            .starts_with("cooldown until"));
    }

    #[tokio::test]
    async fn health_snapshot_reports_failures_cooldown_and_last_error() {
        // Build 2 (decisions A.20 gap): the snapshot the Settings screen
        // renders — a rung that failed reports the failure count and the
        // remembered error; the cooldown arms only after the third failure.
        let mut cfg = ProvidersConfig {
            ladder: vec!["dead".into()],
            local_only: false,
            providers: std::collections::BTreeMap::new(),
            first_token_timeout_secs: 1,
            local_first_token_secs: 180,
            local: astrid_core::config::LocalModelConfig::default(),
        };
        cfg.providers.insert(
            "dead".into(),
            astrid_core::ProviderConfig {
                base_url: Some("http://127.0.0.1:1/v1".into()), // nothing listens
                model: Some("m".into()),
                key_ref: None,
                key: None,
                protocol: None,
            },
        );
        let ladder = ProviderLadder::from_config(&cfg);
        // The implicit offline rung catches every slide, so chat() is Ok —
        // the FAILING rung's attempt is what the health snapshot records.
        let res = ladder.chat(&ChatRequest::default()).await.unwrap();
        assert_eq!(res.provider_id, "offline", "offline catches the slide");
        let dead = res
            .attempts
            .iter()
            .find(|a| a.provider == "dead")
            .expect("the dead rung's attempt is recorded");
        assert!(dead.error.is_some(), "the connect-refused error is recorded");
        let snap = ladder.health_snapshot().await;
        let row = snap.iter().find(|r| r.id == "dead").expect("row");
        assert_eq!(row.consecutive_failures, 1, "the failure is counted");
        assert!(row.last_error.is_some(), "the error is remembered");
        assert_eq!(row.cooldown_secs, 0, "cooldown not armed after 1 failure");
    }
}
