//! astrid-ffi — the bridge between Astrid core and the Android UI (Kotlin via
//! UniFFI). Phase 3 fix 3: the UI holds no demo data. Every screen calls into
//! this bridge, and this bridge calls the REAL core:
//!
//! - Chat runs the actual `astrid::session::Session::turn` pipeline (kernel
//!   intent gate → capability answer / offline agent / provider ladder) on an
//!   embedded tokio runtime. The transcript, sessions, attachments and
//!   receipts are persisted in SQLite in app-private storage.
//! - Files picked via SAF (or captured by the camera) are ingested by the
//!   core: copied into app storage, hashed, deduped by sha256 and linked to
//!   the message that carried them.
//! - Memory, agents, skills, plugins, approval rules, scheduler rows,
//!   connector state and provider config all live here.
//!
//! The UI layer draws; every decision and every write lives on this side.

mod browser;
mod store;

use astrid::session::{Session, TurnReport};
use astrid_core::config::{AgentBackend, AstridConfig, Profile, ProviderConfig, ProvidersConfig};
use astrid_core::envelope::RadarEnvelope;
use astrid_core::events::{Event, NarrationKind, TurnOutcome};
use astrid_core::ids::new_id;
use astrid_core::registry::build_registry;
use astrid_tools::GateDecision;
use astrid_memory::protocol::PageSummary;
use sha2::{Digest, Sha256};
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{Store, now_ms};
use uniffi::Record;
use chrono::Local;
use astrid_core::{SmallTalkFacts, SmallTalkPicker};

pub use browser::{BrowserAct, BrowserCapabilities, BrowserEval, BrowserFfiError, BrowserFrame, BrowserPage};
pub use store::{CapabilityRecord, ChatMessageRecord, ChatSessionRecord, ConnectorRecord, EventRecord, PhotoRecord, RuleRecord, TaskRecord, UploadRecord};

/// Who the app is. The UI renders this on its first screen instead of
/// hardcoding strings; the version comes from the repo-root VERSION file.
#[derive(Debug, Clone, Record)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub tagline: String,
}

/// Which agent runtime is configured, and whether its secrets are present.
/// The Settings screen renders this; `has_*` is true for an env var or a
/// readable key file.
#[derive(Debug, Clone, Record)]
pub struct BackendInfo {
    /// `native` or `openhands`.
    pub kind: String,
    pub base_url: String,
    pub model: String,
    pub has_session_key: bool,
    pub has_llm_key: bool,
}

/// #3: the "agent ready to work" hero state for the fresh-conversation
/// pane. Every fact is read from the live core session — provider ladder,
/// backend, memory, tools, skills, approval profile — so the card can never
/// drift into marketing copy. `greeting_line` is drawn from the small-talk
/// pool (varied, time-flavored, live-facts fill) and `starters` are the
/// suggested prompts the UI renders as click-to-fill chips.
#[derive(Debug, Clone, Record)]
pub struct ReadyState {
    pub agent_name: String,
    pub version: String,
    /// `native` or `openhands`.
    pub backend: String,
    /// The live provider ladder description.
    pub provider_desc: String,
    pub memory_pages: u32,
    pub tool_count: u32,
    pub skill_count: u32,
    pub agent_count: u32,
    /// Active approval profile (`auto` by default).
    pub profile: String,
    /// Varied, time-flavored greeting from the small-talk pool.
    pub greeting_line: String,
    /// Suggested starter prompts, click-to-fill in the UI.
    pub starters: Vec<String>,
}

/// Whether the configured agent server can actually be reached from this
/// device. Settings shows this instead of assuming: a phone pointed at
/// 127.0.0.1 is pointed at itself, and claiming it is "answering" there is
/// how a dead backend kept serving every turn.
#[derive(Debug, Clone, uniffi::Record)]
pub struct BackendProbe {
    pub reachable: bool,
    pub detail: String,
    pub ms: u64,
}

/// Why a bridge call failed. Kotlin renders these in the trace, never
/// silently swallows them.
#[derive(Debug, uniffi::Error)]
pub enum BridgeError {
    Store { msg: String },
    NoStore,
    NoCore,
    Io { msg: String },
    Config { msg: String },
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BridgeError::Store { msg } => write!(f, "store error: {msg}"),
            BridgeError::NoStore => write!(f, "no store attached to this bridge"),
            BridgeError::NoCore => write!(f, "no core session attached to this bridge"),
            BridgeError::Io { msg } => write!(f, "io error: {msg}"),
            BridgeError::Config { msg } => write!(f, "config error: {msg}"),
        }
    }
}

/// Non-exported helpers. Kept out of the `#[uniffi::export]` block: UniFFI
/// generates scaffolding for every method there, and a `dyn BrowserHost` is
/// not an FFI type.
impl Bridge {
    fn browser_host(&self) -> Result<Arc<dyn astrid_core::browser::BrowserHost>, BrowserFfiError> {
        self.browser
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(BrowserFfiError::Unavailable {
                reason: "no browser runtime is attached to this bridge".into(),
            })
    }
}

/// One bundled skill from the compiled-in catalog.
#[derive(Debug, Clone, Record)]
pub struct SkillRecord {
    pub name: String,
    pub description: String,
    pub when_to_use: Option<String>,
}

/// One curated agent from the compiled-in roster.
#[derive(Debug, Clone, Record)]
pub struct AgentRecord {
    pub id: String,
    pub name: String,
    pub division: String,
    pub role: String,
    pub capabilities: Vec<String>,
}

/// One memory page (five-verb protocol store).
#[derive(Debug, Clone, Record)]
pub struct MemoryPageRecord {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub forgotten: bool,
    pub updated_at: String,
}

/// One plugin discovered by the manifest scan (possibly none, possibly broken).
#[derive(Debug, Clone, Record)]
pub struct PluginRecord {
    pub name: String,
    pub problem: Option<String>,
}

/// The configured provider rung (persisted; applied to the ladder on rebuild).
#[derive(Debug, Clone, Record)]
pub struct ProviderRecord {
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub has_key: bool,
}

/// One on-device model in the catalog: what it is, how big, and whether this
/// install already has it. `active` marks the one the ladder currently uses.
#[derive(Debug, Clone, Record)]
pub struct LocalModelRecord {
    pub id: String,
    pub name: String,
    pub note: String,
    pub bytes: u64,
    /// Where the app downloads the weights and the tokenizer from.
    pub gguf_url: String,
    pub tokenizer_url: String,
    pub installed: bool,
    pub active: bool,
}

/// Result of [`Bridge::local_test`]: the reply, how long it took, and how many
/// tokens the model produced.
#[derive(Debug, Clone, Record)]
pub struct LocalTestRecord {
    pub text: String,
    pub ms: u64,
    pub tokens: u64,
    /// #6: completion tokens per second — the "Test this model" card shows
    /// the real speed, not a guess.
    pub tokens_per_sec: f64,
}

/// Build 2: provider-reported token accounting for a turn (radar §26), when
/// the serving rung reports usage. Null = the rung does not report it.
#[derive(Debug, Clone, Record)]
pub struct UsageRecord {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

/// Build 2: one rung's rolling health (decisions A.20 gap) — consecutive
/// failures, remaining cooldown and the last error. The Settings screen
/// renders it so a cooling rung says WHY it would be skipped.
#[derive(Debug, Clone, Record)]
pub struct RungHealthRecord {
    pub id: String,
    pub consecutive_failures: u32,
    pub cooldown_secs: u64,
    pub last_error: Option<String>,
}

/// The assistant answer of one turn, with the honest provider label.
#[derive(Debug, Clone, Record)]
pub struct TurnReply {
    pub reply: String,
    pub provider: String,
    pub turn_id: String,
    /// Why the answer came from a non-first ladder rung (rung errors and
    /// skips, verbatim); null when the first rung served. Rendered as-is:
    /// the fallback is shown, never hidden.
    pub fallback_reason: Option<String>,
    /// Build 2: usage telemetry from the winning rung, when it reports any.
    pub usage: Option<UsageRecord>,
    /// Build 2: time to the first token of the winning model call (ms).
    pub ttft_ms: Option<u64>,
}

/// One rung of the effective ladder, in try-order. The offline rung is
/// always present as the last row (it is implicit in the Rust ladder).
#[derive(Debug, Clone, Record)]
pub struct LadderRungRecord {
    pub id: String,
    /// One line of plain language: what this rung is.
    pub desc: String,
    /// True for the built-in keyless lanes (kilo-auto/free, pollinations,
    /// llm7, ovhcloud).
    pub builtin: bool,
}

/// One check of the network self-test (Settings > Providers > Test).
#[derive(Debug, Clone, Record)]
pub struct NetSelfTestCheck {
    /// "dns" | "https" | "chat"
    pub name: String,
    pub ok: bool,
    /// Human-readable result: the status line, the first 200 chars of the
    /// body, or the RAW error chain — errors are surfaced, never swallowed.
    pub detail: String,
    /// Wall-clock milliseconds this check took.
    pub ms: u64,
}

/// The whole per-rung network self-test report.
#[derive(Debug, Clone, Record)]
pub struct NetSelfTestReport {
    pub rung: String,
    pub checks: Vec<NetSelfTestCheck>,
}

/// The embedded core: a tokio runtime plus the real session turn loop.

/// 0.1.6.2: the live turn stream. Deltas land here (in memory — NEVER in
/// SQLite) and the UI polls them off the main thread without touching the
/// core mutex. Consecutive deltas of one kind coalesce for up to 100 ms so
/// the UI gets batched, bigger updates instead of token-sized ones.
#[derive(Default)]
pub struct StreamRing {
    inner: std::sync::Mutex<StreamRingState>,
}

#[derive(Default)]
struct StreamRingState {
    /// 1-BASED: `since = 0` means "seen nothing" and must drain everything,
    /// so seq 0 is never used.
    next_seq: u64,
    items: std::collections::VecDeque<(u64, String)>,
    /// Set when drop-oldest discarded items a poller has not seen yet.
    truncated_before: Option<u64>,
}

const STREAM_RING_CAP: usize = 800;

impl StreamRing {
    fn push(&self, ev_json: String) -> u64 {
        let mut st = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let seq = st.next_seq.max(1);
        st.next_seq = seq + 1;
        st.items.push_back((seq, ev_json));
        while st.items.len() > STREAM_RING_CAP {
            let (dropped, _) = st.items.pop_front().expect("non-empty");
            if st.truncated_before.map(|t| dropped > t).unwrap_or(true) {
                st.truncated_before = Some(dropped + 1);
            }
        }
        seq
    }

    fn coalesce_push(&self, kind: &str, turn_id: &str, text: &str) -> u64 {
        let ev = serde_json::json!({
            "type": kind,
            "turn_id": turn_id,
            "text": text,
        })
        .to_string();
        self.push(ev)
    }

    /// Drain everything after `since`. Returns the JSON envelope
    /// `{"next": seq, "truncated": bool, "events": ["{...}", ...]}` — each
    /// element is itself a serialized event object.
    pub fn poll_json(&self, since: u64) -> String {
        let st = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let from = since.max(
            st.truncated_before
                .unwrap_or(0)
                .saturating_sub(1),
        );
        let events: Vec<String> = st
            .items
            .iter()
            .filter(|(seq, _)| *seq > from)
            .map(|(_, ev)| ev.clone())
            .collect();
        let next = st
            .items
            .back()
            .map(|(seq, _)| *seq)
            .unwrap_or(since);
        let truncated = st
            .truncated_before
            .map(|t| t > since)
            .unwrap_or(false);
        serde_json::json!({ "next": next, "truncated": truncated, "events": events }).to_string()
    }
}

/// The per-pump delta coalescer: one accumulator across kinds, flushed on
/// kind/turn change, on any non-delta event, or at the 100 ms deadline.
struct DeltaCoalescer {
    kind: Option<&'static str>,
    turn_id: String,
    text: String,
}

impl DeltaCoalescer {
    fn new() -> Self {
        Self { kind: None, turn_id: String::new(), text: String::new() }
    }
}

/// Spawned in `attach_core`: consumes a PRIVATE broadcast cursor of core
/// events into the ring. Deltas coalesce for ≤100 ms; every other event
/// passes through immediately. Runs while the runtime is driven (i.e. for
/// the whole turn) — the same contract as the audit pump.
fn spawn_stream_pump(
    mut rx: tokio::sync::broadcast::Receiver<Event>,
    ring: std::sync::Arc<StreamRing>,
) {
    tokio::spawn(async move {
        use tokio::time::{sleep_until, Instant as TInstant};
        let mut acc = DeltaCoalescer::new();
        let mut deadline: Option<TInstant> = None;
        const COALESCE_WINDOW: std::time::Duration = std::time::Duration::from_millis(100);
        loop {
            // Flush helper: push the accumulated delta, if any.
            if let Some(dl) = deadline {
                if TInstant::now() >= dl {
                    if !acc.text.is_empty() {
                        ring.coalesce_push(acc.kind.expect("kind set with text"), &acc.turn_id, &acc.text);
                        acc.text.clear();
                    }
                    deadline = None;
                }
            }
            let sleep_fut = async {
                match deadline {
                    Some(dl) => sleep_until(dl).await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                ev = rx.recv() => {
                    match ev {
                        Ok(ev) => {
                            let delta: Option<(&'static str, &str, String)> = match &ev {
                                Event::MessageDelta { turn_id, text } => {
                                    Some(("answer.delta", turn_id, text.clone()))
                                }
                                Event::ThinkingDelta { turn_id, text } => {
                                    Some(("reasoning.delta", turn_id, text.clone()))
                                }
                                _ => None,
                            };
                            match delta {
                                Some((kind, turn_id, text)) => {
                                    if acc.kind != Some(kind) || acc.turn_id != turn_id {
                                        if !acc.text.is_empty() {
                                            ring.coalesce_push(acc.kind.expect("kind set"), &acc.turn_id, &acc.text);
                                            acc.text.clear();
                                        }
                                        acc.kind = Some(kind);
                                        acc.turn_id = turn_id.to_string();
                                    }
                                    acc.text.push_str(&text);
                                    if acc.text.len() > 4096 {
                                        ring.coalesce_push(acc.kind.expect("kind set"), &acc.turn_id, &acc.text);
                                        acc.text.clear();
                                        deadline = None;
                                    } else if deadline.is_none() {
                                        deadline = Some(TInstant::now() + COALESCE_WINDOW);
                                    }
                                }
                                None => {
                                    if !acc.text.is_empty() {
                                        ring.coalesce_push(acc.kind.expect("kind set"), &acc.turn_id, &acc.text);
                                        acc.text.clear();
                                    }
                                    deadline = None;
                                    let json = serde_json::to_string(&ev)
                                        .unwrap_or_else(|_| "{\"type\":\"serialize_error\"}".to_string());
                                    ring.push(json);
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            // The ring is big; a lagged cursor still gets a
                            // visible marker instead of a silent gap.
                            ring.push("{\"type\":\"stream.lagged\"}".to_string());
                        }
                    }
                }
                _ = sleep_fut => {
                    if !acc.text.is_empty() {
                        ring.coalesce_push(acc.kind.expect("kind set"), &acc.turn_id, &acc.text);
                        acc.text.clear();
                    }
                    deadline = None;
                }
            }
        }
    });
}

fn agent_records(session: &Session) -> Vec<AgentRecord> {
    session
        .roster
        .agents()
        .iter()
        .map(|a| AgentRecord {
            id: a.id.clone(),
            name: a.name.clone(),
            division: a.division.clone(),
            role: a.role.clone(),
            capabilities: a.capabilities.clone(),
        })
        .collect()
}

fn skill_records(session: &Session) -> Vec<SkillRecord> {
    session
        .skills
        .list()
        .into_iter()
        .map(|s| SkillRecord {
            name: s.name,
            description: s.description,
            when_to_use: s.when_to_use,
        })
        .collect()
}

fn plugin_records(session: &Session) -> Vec<PluginRecord> {
    let mut out: Vec<PluginRecord> = session
        .plugin_names
        .iter()
        .map(|n| PluginRecord {
            name: n.clone(),
            problem: None,
        })
        .collect();
    out.extend(
        session
            .plugin_problems
            .iter()
            .map(|p| PluginRecord {
                name: p.clone(),
                problem: Some(p.clone()),
            }),
    );
    out
}

fn memory_records(pages: Vec<PageSummary>) -> Vec<MemoryPageRecord> {
    pages
        .into_iter()
        .map(|p| MemoryPageRecord {
            id: p.id,
            title: p.title,
            kind: p.kind,
            forgotten: p.forgotten,
            updated_at: p.updated_at,
        })
        .collect()
}

struct Core {
    rt: tokio::runtime::Runtime,
    session: Arc<Session>,
    data_dir: PathBuf,
    /// 0.1.6.2: the live stream ring the UI polls (same Arc as the Bridge's).
    stream_ring: std::sync::Arc<StreamRing>,
    /// Broadcast receiver for core events. Drained synchronously into the
    /// audit log: events travel session → mpsc → the eventlog pump task →
    /// broadcast, and that pump only runs while the runtime is driven, so
    /// a turn's tail events would otherwise sit in the mpsc queue until
    /// some later turn drove the runtime again.
    events: tokio::sync::broadcast::Receiver<Event>,
    /// The agent sandbox folder (phase 5): shell commands run only inside it.
    sandbox: PathBuf,
}

/// Entry object handed to Kotlin. One instance, owned by the app process.
#[derive(uniffi::Object)]
pub struct Bridge {
    started_at_ms: u64,
    store: Option<Arc<Store>>,
    core: Mutex<Option<Core>>,
    /// The session's approval bridge, cloned out of the core: approval reads
    /// and answers must work WHILE the turn loop holds the core mutex (it
    /// holds it for the whole turn, approval waits included — a locking read
    /// would never see the pending request and the popup would never show).
    approvals: Mutex<Option<Arc<astrid_core::approvals::ApprovalBridge>>>,
    /// The browser engine (docs/browser-sandbox/ARCHITECTURE.md). None until
    /// Kotlin attaches one: the TUI never does, and a phone whose WebView
    /// refused the socket keeps it None — every browser call then answers
    /// `browser_unavailable` with the measured reason instead of hanging.
    browser: Mutex<Option<Arc<dyn astrid_core::browser::BrowserHost>>>,
    /// Cached sandbox folder (Build 2): the approval popup's 400 ms poll
    /// calls sandbox_dir() DURING a turn — with_core_ref would park on the
    /// core mutex the turn holds until the turn ends, but the turn waits
    /// for that very popup (the approvalWait deadlock). Set at attach.
    sandbox_str: Mutex<String>,
    /// The pending direct-shell approval: (approval_id, command, why).
    pending_shell: Mutex<Option<(String, String, String)>>,
    /// 0.1.6.2: the live stream ring (set at construction, filled by the
    /// pump spawned in attach_core). pollStream reads it WITHOUT the core
    /// mutex, so the UI streams while the turn holds that mutex.
    stream_ring: std::sync::Arc<StreamRing>,
    /// 0.1.6.2: the turn's cancel flag, cloned out at attach. stopTurn
    /// reaches it WITHOUT the core mutex (which the turn holds throughout).
    turn_cancel: Mutex<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>,
    /// Build 1: this run's id, stamped into every persisted radar-Q envelope
    /// (radar §Q run_id). New id per process start — replay can group by run.
    current_run: String,
    /// App-private data dir attached to the core. `config.toml` and the
    /// OpenHands key files live here; backend settings write through it.
    data_dir: Mutex<Option<PathBuf>>,
    /// The FIRST-TOKEN timeout this bridge was built with. Every core rebuild
    /// (set_provider / set_ladder / set_provider_protocol /
    /// set_permissions_profile) re-attaches through attach_core, which used
    /// to hardcode 30 s and silently discard the with_core_timeout value —
    /// the hermetic tests configured rungs AFTER with_core_timeout(1 s) and
    /// got 30 s slides back. Production keeps 30 s (with_core), tests keep
    /// the value they constructed the bridge with.
    first_token_timeout_secs: u64,
    /// UI getters read these snapshots WITHOUT the core mutex. The turn loop
    /// holds that mutex for the whole turn, so a locking getter called from
    /// the Compose poll would park for minutes (and ANR the main thread).
    /// Updated at attach and after every turn / memory mutation.
    profile_cache: Mutex<Profile>,
    rung_health_cache: Mutex<Vec<RungHealthRecord>>,
    agents_cache: Mutex<Vec<AgentRecord>>,
    skills_cache: Mutex<Vec<SkillRecord>>,
    mcp_report_cache: Mutex<Vec<String>>,
    plugins_cache: Mutex<Vec<PluginRecord>>,
    memories_cache: Mutex<Vec<MemoryPageRecord>>,
}

/// The waiting turn-loop approval, for the live popup (phase 5.1).
#[derive(Debug, Clone, uniffi::Record)]
pub struct ApprovalRequest {
    /// "turn" for the tool-call flow.
    pub kind: String,
    /// The registry's details JSON (command / path / reason...).
    pub details: String,
}

/// One shell command's outcome on the direct FFI surface (phase 5).
#[derive(Debug, Clone, uniffi::Record)]
pub struct ShellCommandRecord {
    /// "ran" | "refused" | "needs_approval"
    pub outcome: String,
    pub output: String,
    pub approval_id: String,
    pub reason: String,
}

/// Map a core event to an audit-log (kind, text) row. Deltas are skipped:
/// they are rendering detail, not receipts.
fn event_row(event: &Event) -> Option<(String, String)> {
    match event {
        Event::SessionStarted { session_id, .. } => {
            Some(("session.started".into(), session_id.clone()))
        }
        Event::SessionEnded { session_id } => {
            Some(("session.ended".into(), session_id.clone()))
        }
        Event::TurnStarted { turn_id, input_preview } => Some((
            "turn.started".into(),
            format!("{turn_id}: {input_preview}"),
        )),
        Event::MessageDelta { .. } | Event::ThinkingDelta { .. } => None,
        Event::NarrationLine { kind, text, .. } => {
            let kind_tag = match kind {
                NarrationKind::Ack => "ack",
                NarrationKind::Finding => "finding",
                NarrationKind::Progress => "progress",
                NarrationKind::Decision => "decision",
                NarrationKind::Completion => "completion",
            };
            Some((format!("narration.{kind_tag}"), text.clone()))
        }
        Event::ToolStarted { receipt } => Some((
            "tool.started".into(),
            format!("{} [{:?}] {}", receipt.tool, receipt.risk, receipt.args_json),
        )),
        Event::ToolCompleted { tool, result_preview, duration_ms, .. } => Some((
            "tool.completed".into(),
            format!("{tool}: {result_preview} ({duration_ms}ms)"),
        )),
        Event::ToolFailed { tool, error, duration_ms, .. } => Some((
            "tool.failed".into(),
            format!("{tool}: {error} ({duration_ms}ms)"),
        )),
        Event::ToolRefused { tool, reason, .. } => {
            Some(("tool.refused".into(), format!("{tool}: {reason}")))
        }
        Event::ApprovalRequested { tool, details, .. } => {
            Some(("approval.requested".into(), format!("{tool}: {details}")))
        }
        Event::ApprovalResolved { approved, .. } => Some((
            "approval.resolved".into(),
            if *approved { "approved" } else { "denied" }.into(),
        )),
        Event::HookFired { event, script, decision } => Some((
            "hook.fired".into(),
            format!("{event} → {script} ({decision})"),
        )),
        Event::TurnCompleted { turn_id, outcome, provider, .. } => Some((
            "turn.completed".into(),
            format!("{turn_id}: {} via {provider}", outcome_label(outcome)),
        )),
    }
}

fn outcome_label(outcome: &TurnOutcome) -> &'static str {
    match outcome {
        TurnOutcome::Completed => "completed",
        TurnOutcome::CompletedFastPath => "fast path",
        TurnOutcome::Cancelled => "cancelled",
        TurnOutcome::Failed(_) => "failed",
        TurnOutcome::Unverified => "unverified",
    }
}

fn map_store<T>(r: Result<T, rusqlite::Error>) -> Result<T, BridgeError> {
    r.map_err(|e| BridgeError::Store { msg: e.to_string() })
}

fn map_io<T>(r: Result<T, std::io::Error>) -> Result<T, BridgeError> {
    r.map_err(|e| BridgeError::Io { msg: e.to_string() })
}

/// True when the env var is set and non-empty, or the key file reads
/// non-empty. Used only for the Settings summary — the client re-resolves.
fn secret_available(env_name: &str, file: Option<&Path>) -> bool {
    if !env_name.trim().is_empty() {
        if std::env::var(env_name)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
        {
            return true;
        }
    }
    file.and_then(|path| std::fs::read_to_string(path).ok())
        .map(|raw| !raw.trim().is_empty())
        .unwrap_or(false)
}

/// App-private key file, readable by the app only.
fn write_key_file(path: &Path, value: &str) -> Result<(), BridgeError> {
    std::fs::write(path, value).map_err(|e| BridgeError::Io {
        msg: format!("write {}: {e}", path.display()),
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn backend_info_of(cfg: &AstridConfig) -> BackendInfo {
    let oh = &cfg.openhands;
    BackendInfo {
        kind: match cfg.agent.backend {
            AgentBackend::Native => "native",
            AgentBackend::Openhands => "openhands",
        }
        .to_string(),
        base_url: oh.base_url.clone(),
        model: oh.model.clone(),
        has_session_key: secret_available(&oh.session_api_key_env, oh.session_api_key_file.as_deref()),
        has_llm_key: secret_available(&oh.llm_api_key_env, oh.llm_api_key_file.as_deref()),
    }
}

/// Sanitize a user-supplied file name for on-disk storage.
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() { "file".into() } else { trimmed.to_string() }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    let out = h.finalize();
    let mut s = String::with_capacity(64);
    for b in out {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

const PROVIDER_KV: &str = "provider.cfg";
const ACTIVE_SESSION_KV: &str = "chat.active_session";
/// KV marker: this chat row already has a memory digest page (#2).
const DIGESTED_CHAT_KV: &str = "chat.digested";
const LADDER_KV: &str = "ladder.order";
/// Whether the browser group is in the tool list. Off until the engine has
/// proved itself on THIS device: a WebView that misbehaves takes the process
/// with it, and five tools are not worth a crash in the middle of a chat.
const BROWSER_KV: &str = "browser.tools_enabled";

/// The effective ladder order: the saved order (Settings > Providers reorder)
/// wins; otherwise the built-in keyless rungs first, then the user's rung.
/// The offline rung is stripped — from_config re-appends it, always last.
fn models_dir(b: &Bridge) -> Result<PathBuf, BridgeError> {
    let dir = b
        .data_dir
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or(BridgeError::NoStore)?;
    Ok(dir.join("models"))
}

impl Bridge {
    fn local_model_paths(&self) -> Result<Option<(PathBuf, PathBuf)>, BridgeError> {
        let dir = self
            .data_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(BridgeError::NoStore)?;
        let (cfg, _) = AstridConfig::load(&dir).unwrap_or_default();
        Ok(match (cfg.providers.local.model_path, cfg.providers.local.tokenizer_path) {
            (Some(m), Some(t)) => Some((m, t)),
            _ => None,
        })
    }
}

/// Where a catalog model's files live: `models/<id>/<id>.gguf` + `tokenizer.json`.
fn model_files(dir: &std::path::Path, id: &str) -> (PathBuf, PathBuf) {
    let dir = dir.join(id);
    (dir.join(format!("{id}.gguf")), dir.join("tokenizer.json"))
}

fn ladder_order(saved: Option<Vec<String>>, custom: Option<String>) -> Vec<String> {
    let mut ladder = match saved {
        Some(v) if !v.is_empty() => v,
        _ => astrid_providers::BUILTIN_IDS
            .iter()
            .map(|s| s.to_string())
            .collect(),
    };
    ladder.retain(|id| id != "offline");
    if let Some(c) = custom {
        if !ladder.iter().any(|id| id == &c) {
            ladder.push(c);
        }
    }
    ladder
}

/// Full error chain of any error, joined with ": " — a reqwest TLS or DNS
/// failure is worthless as "request failed"; the chain names the real cause.
fn err_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(err) = src {
        s.push_str(": ");
        s.push_str(&err.to_string());
        src = err.source();
    }
    s
}

/// Can this device open a TCP connection to the endpoint? A closed port or
/// a loopback address on the phone itself answers "no" in milliseconds,
/// which is the whole point: the settings screen must not claim a server is
/// answering when the socket says otherwise.
fn probe_endpoint(base_url: &str) -> BackendProbe {
    let (host, port) = host_of(base_url);
    let started = Instant::now();
    if host.trim().is_empty() {
        return BackendProbe {
            reachable: false,
            detail: format!("`{base_url}` has no host"),
            ms: 0,
        };
    }
    let addr = match (host.as_str(), port).to_socket_addrs() {
        Ok(mut addrs) => addrs.next(),
        Err(e) => {
            return BackendProbe {
                reachable: false,
                detail: format!("cannot resolve {host}: {e}"),
                ms: started.elapsed().as_millis() as u64,
            }
        }
    };
    let Some(addr) = addr else {
        return BackendProbe {
            reachable: false,
            detail: format!("{host} resolved to no address"),
            ms: started.elapsed().as_millis() as u64,
        };
    };
    match std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
        Ok(_) => BackendProbe {
            reachable: true,
            detail: format!("connected to {addr}"),
            ms: started.elapsed().as_millis() as u64,
        },
        Err(e) => BackendProbe {
            reachable: false,
            detail: err_chain(&e),
            ms: started.elapsed().as_millis() as u64,
        },
    }
}

/// Host (and port) of a base_url. Returns (host, port) with the scheme
/// default applied when the authority carries no explicit port.
/// Agent-tuned catalog models speak hermes; chat models get the text
/// protocol. A hand-pointed GGUF has no catalog id and defaults to text.
fn local_protocol(local: &astrid_core::config::LocalModelConfig) -> astrid_providers::RungProtocol {
    match local
        .model_id
        .as_deref()
        .and_then(astrid_local_llm::catalog_entry)
        .map(|e| e.kind)
    {
        Some(astrid_local_llm::ModelKind::Agent) => astrid_providers::RungProtocol::Hermes,
        _ => astrid_providers::RungProtocol::Text,
    }
}

fn host_of(base_url: &str) -> (String, u16) {
    let rest = base_url
        .strip_prefix("https://")
        .or_else(|| base_url.strip_prefix("http://"))
        .unwrap_or(base_url);
    let authority = rest.split('/').next().unwrap_or(rest);
    let default_port = if base_url.starts_with("https") { 443 } else { 80 };
    match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
            (h.trim_matches(['[', ']']).to_string(), p.parse().unwrap_or(default_port))
        }
        _ => (
            authority.trim_matches(['[', ']']).to_string(),
            default_port,
        ),
    }
}

/// The configured custom provider, if any (base_url non-empty). Internal
/// helper outside the uniffi surface — ProviderCfg is not a Record.
fn custom_provider_cfg(
    bridge: &Bridge,
) -> Result<Option<ProviderCfg>, BridgeError> {
    let s = bridge.store.as_ref().ok_or(BridgeError::NoStore)?;
    match map_store(s.kv_get(PROVIDER_KV))? {
        Some(json) => Ok(serde_json::from_str::<ProviderCfg>(&json)
            .ok()
            .filter(|c| !c.base_url.is_empty())),
        None => Ok(None),
    }
}

/// The model the app itself uses: the custom provider when one is configured,
/// else the first built-in rung in the effective ladder. Used to fill the
/// OpenHands model and LLM key when the user leaves those fields empty.
fn provider_defaults(bridge: &Bridge) -> Result<Option<ProviderCfg>, BridgeError> {
    if let Some(cfg) = custom_provider_cfg(bridge)? {
        return Ok(Some(cfg));
    }
    let s = bridge.store.as_ref().ok_or(BridgeError::NoStore)?;
    let saved: Option<Vec<String>> = match map_store(s.kv_get(LADDER_KV))? {
        Some(json) => serde_json::from_str(&json).ok(),
        None => None,
    };
    Ok(ladder_order(saved, None)
        .iter()
        .find_map(|id| astrid_providers::builtin_rung(id))
        .map(|rung| ProviderCfg {
            name: rung.id.to_string(),
            base_url: rung.base_url.to_string(),
            api_key: String::new(),
            model: rung.model.to_string(),
            protocol: None,
        }))
}

#[derive(serde::Serialize, serde::Deserialize, Default, Clone)]
struct ProviderCfg {
    name: String,
    base_url: String,
    api_key: String,
    model: String,
    /// 0.1.6.2: "native" | "text" tool protocol (None = native).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protocol: Option<String>,
}

fn provider_record(cfg: &ProviderCfg) -> ProviderRecord {
    ProviderRecord {
        name: cfg.name.clone(),
        base_url: cfg.base_url.clone(),
        model: cfg.model.clone(),
        has_key: !cfg.api_key.is_empty(),
    }
}

#[uniffi::export]
impl Bridge {
    /// Store-less bridge (phase-1 surface; unit tests use it on the host JVM).
    #[uniffi::constructor]
    pub fn new() -> Self {
        Bridge {
            started_at_ms: now_ms(),
            store: None,
            core: Mutex::new(None),
            approvals: Mutex::new(None),
            browser: Mutex::new(None),
            sandbox_str: Mutex::new(String::new()),
            pending_shell: Mutex::new(None),
            stream_ring: std::sync::Arc::new(StreamRing::default()),
            turn_cancel: Mutex::new(None),
            current_run: new_id("run"),
            data_dir: Mutex::new(None),
            first_token_timeout_secs: 30,
            profile_cache: Mutex::new(Profile::Auto),
            rung_health_cache: Mutex::new(Vec::new()),
            agents_cache: Mutex::new(Vec::new()),
            skills_cache: Mutex::new(Vec::new()),
            mcp_report_cache: Mutex::new(Vec::new()),
            plugins_cache: Mutex::new(Vec::new()),
            memories_cache: Mutex::new(Vec::new()),
        }
    }

    // ---- browser sandbox (P0) ------------------------------------------

    /// Kotlin attaches the engine once, after its WebView exists. Until then
    /// every browser call answers `browser_unavailable` — the honest state of
    /// a TUI, or of a phone whose WebView refused the debug socket.
    pub fn attach_browser_host(&self, host: Box<dyn browser::BrowserHostCallback>) {
        let installed = browser::install(host);
        *self.browser.lock().unwrap_or_else(|e| e.into_inner()) = Some(installed);
    }

    /// Whether the five `browser_*` tools are in the model's tool list.
    /// Default false: attaching a host is not the same as trusting it.
    pub fn browser_tools_enabled(&self) -> bool {
        self.store
            .as_ref()
            .and_then(|s| map_store(s.kv_get(BROWSER_KV)).ok().flatten())
            .map(|v| v == "true")
            .unwrap_or(false)
    }

    /// Turn the browser group on or off and rebuild the core so the tool list
    /// matches without a relaunch. Enabling is the caller's claim that
    /// `browser_probe()` answered on this device.
    pub fn set_browser_tools_enabled(&self, enabled: bool) -> Result<(), BridgeError> {
        let store = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(store.kv_set(BROWSER_KV, if enabled { "true" } else { "false" }))?;
        self.append_event(
            "browser.tools".into(),
            if enabled { "enabled".into() } else { "disabled".into() },
        )?;
        let dir = self
            .data_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        match dir {
            Some(dir) => self.attach_core(dir),
            None => Ok(()),
        }
    }

    /// The names of the tools the model will actually see, in menu order.
    pub fn tool_names(&self) -> Vec<String> {
        let guard = self.core.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .map(|core| core.session.registry.names())
            .unwrap_or_default()
    }

    /// Whether a browser engine is attached to this bridge.
    pub fn browser_attached(&self) -> bool {
        self.browser
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// What this device's WebView can do, measured by the runtime.
    pub fn browser_probe(&self) -> Result<BrowserCapabilities, BrowserFfiError> {
        let host = self.browser_host()?;
        let caps = host.probe().map_err(BrowserFfiError::from)?;
        Ok(caps.into())
    }

    /// Open a URL and come back with the page once it settles. Policy (local
    /// files, the phone's own network) is enforced in the core, before the
    /// engine is asked.
    pub fn browser_open(
        &self,
        url: String,
        wait_ms: u64,
    ) -> Result<BrowserPage, BrowserFfiError> {
        let host = self.browser_host()?;
        let req = astrid_core::browser::OpenRequest::new(url).wait_ms(wait_ms);
        let page = host.open(&req).map_err(BrowserFfiError::from)?;
        if let Some(store) = &self.store {
            let _ = store.append(
                "browser.open",
                &format!(
                    "{} → {} ({} elements, {}, {} ms{})",
                    page.url,
                    page.title,
                    page.elements,
                    page.control_plane,
                    page.elapsed_ms,
                    if page.settled { "" } else { ", not settled" }
                ),
            );
        }
        Ok(page.into())
    }

    /// Click at a point in CSS pixels. The runtime paces the event and
    /// reports what actually changed.
    pub fn browser_click(&self, x: f64, y: f64) -> Result<BrowserAct, BrowserFfiError> {
        let host = self.browser_host()?;
        let req = astrid_core::browser::ClickRequest {
            session: astrid_core::browser::DEFAULT_SESSION.to_string(),
            x,
            y,
        };
        let act = host.click(&req).map_err(BrowserFfiError::from)?;
        if let Some(store) = &self.store {
            let _ = store.append(
                "browser.click",
                &format!("({x:.0}, {y:.0}) → {} on {}", act.effect, act.url),
            );
        }
        Ok(act.into())
    }

    /// Capture the visible frame as PNG.
    pub fn browser_screenshot(&self) -> Result<BrowserFrame, BrowserFfiError> {
        let host = self.browser_host()?;
        let req = astrid_core::browser::ShotRequest {
            session: astrid_core::browser::DEFAULT_SESSION.to_string(),
        };
        let frame = host.screenshot(&req).map_err(BrowserFfiError::from)?;
        Ok(frame.into())
    }

    /// Run a read-only script in the isolated world (`browser_eval` is off by
    /// default in the tool surface; this is the runtime's own entry point).
    pub fn browser_evaluate(&self, script: String) -> Result<BrowserEval, BrowserFfiError> {
        let host = self.browser_host()?;
        let req = astrid_core::browser::EvalRequest {
            session: astrid_core::browser::DEFAULT_SESSION.to_string(),
            script,
        };
        let out = host.evaluate(&req).map_err(BrowserFfiError::from)?;
        Ok(out.into())
    }

    /// Bridge with the audit/event log open at `path`. Every open logs a
    /// `core.boot` event, so the log shows every process start.
    #[uniffi::constructor]
    pub fn with_store(path: String) -> Result<Self, BridgeError> {
        let store = Store::open(&path).map_err(|e| BridgeError::Store { msg: e.to_string() })?;
        let current_run = new_id("run");
        let boot = format!("Astrid core {} booted", env!("ASTRID_VERSION"));
        store
            .append("core.boot", &boot)
            .map_err(|e| BridgeError::Store { msg: e.to_string() })?;
        // Build 1: the boot marker rides the radar-Q stream too, and the
        // radar-K registry snapshot is synced (capabilities table).
        let _ = store.append_envelope(&RadarEnvelope::custom("core.boot", &boot, &current_run));
        let _ = store.sync_capabilities(&build_registry());
        Ok(Bridge {
            started_at_ms: now_ms(),
            store: Some(Arc::new(store)),
            core: Mutex::new(None),
            approvals: Mutex::new(None),
            browser: Mutex::new(None),
            sandbox_str: Mutex::new(String::new()),
            pending_shell: Mutex::new(None),
            stream_ring: std::sync::Arc::new(StreamRing::default()),
            turn_cancel: Mutex::new(None),
            current_run,
            data_dir: Mutex::new(None),
            first_token_timeout_secs: 30,
            profile_cache: Mutex::new(Profile::Auto),
            rung_health_cache: Mutex::new(Vec::new()),
            agents_cache: Mutex::new(Vec::new()),
            skills_cache: Mutex::new(Vec::new()),
            mcp_report_cache: Mutex::new(Vec::new()),
            plugins_cache: Mutex::new(Vec::new()),
            memories_cache: Mutex::new(Vec::new()),
        })
    }

    /// Bridge with the full core attached: the same session turn loop the
    /// TUI runs, plus the SQLite store. `data_dir` is app-private storage;
    /// tools are confined to it; approvals are LIVE since phase 5: risky
    /// shell commands ask first (popup or notification), read-only runs free.
    #[uniffi::constructor]
    pub fn with_core(db_path: String, data_dir: String) -> Result<Self, BridgeError> {
        Self::with_core_timeout(db_path, data_dir, 30)
    }

    /// 0.1.6.2: the same, with an explicit FIRST-TOKEN timeout so the
    /// hermetic UI tests exercise the rung slide in seconds, not 30 s.
    /// Production uses [`Bridge::with_core`] (30 s).
    #[uniffi::constructor]
    pub fn with_core_timeout(
        db_path: String,
        data_dir: String,
        first_token_timeout_secs: u64,
    ) -> Result<Self, BridgeError> {
        let store = Store::open(&db_path).map_err(|e| BridgeError::Store { msg: e.to_string() })?;
        let current_run = new_id("run");
        let boot = format!("Astrid core {} booted", env!("ASTRID_VERSION"));
        store
            .append("core.boot", &boot)
            .map_err(|e| BridgeError::Store { msg: e.to_string() })?;
        let _ = store.append_envelope(&RadarEnvelope::custom("core.boot", &boot, &current_run));
        let _ = store.sync_capabilities(&build_registry());
        let bridge = Bridge {
            started_at_ms: now_ms(),
            store: Some(Arc::new(store)),
            core: Mutex::new(None),
            approvals: Mutex::new(None),
            browser: Mutex::new(None),
            sandbox_str: Mutex::new(String::new()),
            pending_shell: Mutex::new(None),
            stream_ring: std::sync::Arc::new(StreamRing::default()),
            turn_cancel: Mutex::new(None),
            current_run,
            data_dir: Mutex::new(None),
            first_token_timeout_secs: first_token_timeout_secs.max(1),
            profile_cache: Mutex::new(Profile::Auto),
            rung_health_cache: Mutex::new(Vec::new()),
            agents_cache: Mutex::new(Vec::new()),
            skills_cache: Mutex::new(Vec::new()),
            mcp_report_cache: Mutex::new(Vec::new()),
            plugins_cache: Mutex::new(Vec::new()),
            memories_cache: Mutex::new(Vec::new()),
        };
        bridge.attach_core_with_timeout(PathBuf::from(data_dir), first_token_timeout_secs)?;
        Ok(bridge)
    }

    /// 0.1.6.2: drain the live turn stream after `since`. Never blocks on
    /// the core mutex, so the UI streams DURING a turn. Returns
    /// `{"next": n, "truncated": b, "events": [...]}`.
    pub fn poll_stream(&self, since: u64) -> String {
        self.stream_ring.poll_json(since)
    }

    /// 0.1.6.2: end the current turn. The turn loop checks this between
    /// deltas and steps; a waiting approval also ends. Safe to call any time.
    pub fn stop_turn(&self) {
        if let Some(flag) = self
            .turn_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    pub fn app_info(&self) -> AppInfo {
        AppInfo {
            name: "Astrid".into(),
            version: env!("ASTRID_VERSION").into(),
            tagline: "agent OS for Android".into(),
        }
    }

    pub fn greeting(&self) -> String {
        format!("Astrid core {} ready", env!("ASTRID_VERSION"))
    }

    /// #3: the hero state for the fresh-conversation pane — an agent
    /// reporting for duty with LIVE runtime facts: backend, provider
    /// ladder, memory pages, tool/skill/agent counts, approval profile, a
    /// varied time-flavored greeting, and starter prompts. Read from the
    /// core session itself, never hardcoded.
    pub fn ready_state(&self) -> Result<ReadyState, BridgeError> {
        self.core_call(|core| {
            let s = &core.session;
            let hour: Option<u8> = Local::now().format("%H").to_string().parse().ok();
            let facts = SmallTalkFacts {
                agent_name: &s.cfg.agent_name,
                provider_desc: &s.provider_desc,
                memory_pages: s.memory.page_count(),
                hour,
            };
            ReadyState {
                agent_name: s.cfg.agent_name.clone(),
                version: env!("ASTRID_VERSION").into(),
                backend: match s.cfg.agent.backend {
                    AgentBackend::Native => "native",
                    AgentBackend::Openhands => "openhands",
                }
                .to_string(),
                provider_desc: s.provider_desc.clone(),
                memory_pages: s.memory.page_count() as u32,
                tool_count: s.registry.names().len() as u32,
                skill_count: s.skills.list().len() as u32,
                agent_count: s.roster.agents().len() as u32,
                profile: s.cfg.permissions.as_str().to_string(),
                greeting_line: SmallTalkPicker::new().reply("hello", &facts),
                starters: vec![
                    "What can you do?".into(),
                    "Run ls in the sandbox and show me the receipts".into(),
                    "Remember that I prefer concise answers".into(),
                ],
            }
        })
    }

    /// #3: a fresh conversation exists the moment the app opens — no stale
    /// transcript, no extra tap. If the active session already exists and is
    /// empty, it IS the fresh chat (no row pile-up across restarts); if the
    /// active session carries a transcript from the last run, a new empty
    /// chat becomes the active one.
    pub fn ensure_fresh_chat(&self) -> Result<ChatSessionRecord, BridgeError> {
        // #2: digest the outgoing chat's transcript before handing the
        // active slot over (also covers app-kill recovery: the next open
        // digests the last transcript).
        self.synthesize_outgoing_chat();
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        if let Some(id) = map_store(s.kv_get(ACTIVE_SESSION_KV))? {
            if let Ok(id) = id.parse::<i64>() {
                // An empty active session is already a fresh conversation.
                if map_store(s.recent_messages(id, 1))?.is_empty() {
                    if let Ok(rows) = s.list_sessions() {
                        if let Some(row) = rows.into_iter().find(|r| r.id == id) {
                            return Ok(row);
                        }
                    }
                }
            }
        }
        self.new_chat()
    }

    /// The configured agent runtime and whether its secrets resolve.
    pub fn backend_info(&self) -> Result<BackendInfo, BridgeError> {
        let dir = self.attached_data_dir()?;
        let (cfg, _) = AstridConfig::load(&dir)
            .map_err(|e| BridgeError::Config { msg: e.to_string() })?;
        Ok(backend_info_of(&cfg))
    }

    /// Probe the agent server's address from this device. The settings screen
    /// shows the answer instead of assuming the server is answering.
    pub fn probe_backend(&self, base_url: String) -> BackendProbe {
        probe_endpoint(base_url.trim())
    }

    /// Drop the on-device weights. Called when the system says memory is
    /// tight or the app is going to the background: a 1.5B model held
    /// resident is the first thing the low-memory killer takes, and taking
    /// it back on our terms beats being killed while the user is elsewhere.
    /// The next turn pays the load again. Returns whether anything was held.
    pub fn unload_local_model(&self) -> bool {
        let Ok(dir) = self.attached_data_dir() else {
            return false;
        };
        let Ok((cfg, _)) = AstridConfig::load(&dir) else {
            return false;
        };
        let Some(gguf) = cfg.providers.local.model_path.clone() else {
            return false;
        };
        let Some(tok) = cfg.providers.local.tokenizer_path.clone() else {
            return false;
        };
        let provider = astrid_providers::LocalProvider::new(
            gguf,
            tok,
            cfg.providers.local.n_ctx,
            cfg.providers.local.max_tokens,
            cfg.providers.local.temperature,
            local_protocol(&cfg.providers.local),
        );
        provider.unload()
    }

    /// Load the on-device model now rather than inside the first turn.
    /// Blocking (seconds to tens of seconds); the caller runs it off the UI
    /// thread. Returns how long the load took.
    pub fn warm_local_model(&self) -> Result<u64, BridgeError> {
        let dir = self.attached_data_dir()?;
        let (cfg, _) = AstridConfig::load(&dir)
            .map_err(|e| BridgeError::Config { msg: e.to_string() })?;
        let (Some(gguf), Some(tok)) = (
            cfg.providers.local.model_path.clone(),
            cfg.providers.local.tokenizer_path.clone(),
        ) else {
            return Err(BridgeError::Config {
                msg: "no on-device model is active".into(),
            });
        };
        for p in [&gguf, &tok] {
            if !p.is_file() {
                return Err(BridgeError::Config {
                    msg: format!("model file missing: {}", p.display()),
                });
            }
        }
        let started = Instant::now();
        let protocol = local_protocol(&cfg.providers.local);
        let provider = astrid_providers::LocalProvider::new(
            gguf,
            tok,
            cfg.providers.local.n_ctx,
            cfg.providers.local.max_tokens,
            cfg.providers.local.temperature,
            protocol,
        );
        provider.warm().map_err(|e| BridgeError::Config { msg: e.to_string() })?;
        Ok(started.elapsed().as_millis() as u64)
    }

    /// Switch the agent runtime and persist it to `<data_dir>/config.toml`.
    /// Non-empty keys are written to app-private files (0600); an empty key
    /// keeps the stored one, so re-saving without retyping works. The core is
    /// rebuilt so the choice applies without a relaunch.
    pub fn configure_backend(
        &self,
        kind: String,
        base_url: String,
        model: String,
        session_key: String,
        llm_key: String,
    ) -> Result<BackendInfo, BridgeError> {
        let dir = self.attached_data_dir()?;
        // The turn loop holds the core mutex for the whole turn; rebuilding
        // would block the settings screen until it ends. Refuse instead.
        match self.core.try_lock() {
            Ok(guard) => drop(guard),
            Err(std::sync::TryLockError::WouldBlock) => {
                return Err(BridgeError::Config {
                    msg: "a turn is running — stop it before switching backends".into(),
                })
            }
            Err(std::sync::TryLockError::Poisoned(poisoned)) => drop(poisoned.into_inner()),
        }
        let (mut cfg, _) = AstridConfig::load(&dir)
            .map_err(|e| BridgeError::Config { msg: e.to_string() })?;
        cfg.data_dir = dir.clone();
        match kind.trim().to_ascii_lowercase().as_str() {
            "native" => cfg.agent.backend = AgentBackend::Native,
            "openhands" | "open-hands" => {
                let base = base_url.trim();
                // An empty model means "use the models the app uses": the
                // model, LLM key and endpoint come from the provider in
                // Settings > Providers (custom rung first, then the first
                // built-in rung). A typed model keeps the user's own choices.
                let provider = if model.trim().is_empty() {
                    provider_defaults(self)?
                } else {
                    None
                };
                let model = match provider.as_ref() {
                    Some(p) => p.model.trim().to_string(),
                    None => model.trim().to_string(),
                };
                if base.is_empty() || model.is_empty() {
                    return Err(BridgeError::Config {
                        msg: "OpenHands needs the agent server URL and a model id \
                              (or a provider in Settings > Providers)"
                            .into(),
                    });
                }
                // A server this device cannot reach must never become the
                // backend: saving it makes every turn fail on a connection
                // error, and the old build then told the user it was
                // "answering" anyway.
                let probe = probe_endpoint(base);
                if !probe.reachable {
                    return Err(BridgeError::Config {
                        msg: format!(
                            "{} is not reachable from this device ({}). Nothing was changed — {} still answers.",
                            base,
                            probe.detail,
                            match cfg.agent.backend {
                                AgentBackend::Native => "the native agent",
                                AgentBackend::Openhands => "the current OpenHands server",
                            }
                        ),
                    });
                }
                let secrets = dir.join("secrets");
                std::fs::create_dir_all(&secrets).map_err(|e| BridgeError::Io {
                    msg: format!("create {}: {e}", secrets.display()),
                })?;
                let session_file = secrets.join("openhands-session.key");
                let llm_file = secrets.join("openhands-llm.key");
                if !session_key.trim().is_empty() {
                    write_key_file(&session_file, session_key.trim())?;
                }
                if !llm_key.trim().is_empty() {
                    write_key_file(&llm_file, llm_key.trim())?;
                } else if let Some(key) = provider
                    .as_ref()
                    .map(|p| p.api_key.trim().to_string())
                    .filter(|k| !k.is_empty())
                {
                    write_key_file(&llm_file, &key)?;
                }
                cfg.agent.backend = AgentBackend::Openhands;
                cfg.openhands.base_url = base.to_string();
                cfg.openhands.model = model;
                if let Some(p) = &provider {
                    cfg.openhands.llm_base_url = Some(p.base_url.trim().to_string())
                        .filter(|b| !b.is_empty());
                }
                // Point at a file only when it exists: a dangling path would
                // turn "no LLM key" into a hard error at conversation start.
                cfg.openhands.session_api_key_file = session_file.exists().then_some(session_file);
                cfg.openhands.llm_api_key_file = llm_file.exists().then_some(llm_file);
            }
            other => {
                return Err(BridgeError::Config {
                    msg: format!("unknown backend `{other}` (use native or openhands)"),
                })
            }
        }
        cfg.validate()
            .map_err(|e| BridgeError::Config { msg: e.to_string() })?;
        cfg.save().map_err(|e| BridgeError::Io { msg: e.to_string() })?;
        self.attach_core_with_timeout(dir, self.first_token_timeout_secs)?;
        self.backend_info()
    }

    // ---- on-device model (tiny GGUF, runs in this process) ------------------

    /// Where models must be stored so `installed` and the ladder agree with
    /// what is on disk. Kotlin downloads into `<this>/<model id>/`.
    pub fn local_models_dir(&self) -> Result<String, BridgeError> {
        Ok(models_dir(self)?.display().to_string())
    }

    /// The catalog with install/active flags. Settings > Providers renders it;
    /// the download itself happens in Kotlin (progress, resume, cancel).
    pub fn local_models(&self) -> Result<Vec<LocalModelRecord>, BridgeError> {
        let dir = models_dir(self)?;
        let active = self
            .local_model_paths()?
            .map(|(g, _)| g)
            .filter(|p| p.is_file());
        Ok(astrid_local_llm::CATALOG
            .iter()
            .map(|e| {
                let (gguf, tok) = model_files(&dir, e.id);
                LocalModelRecord {
                    id: e.id.to_string(),
                    name: e.name.to_string(),
                    note: e.note.to_string(),
                    bytes: e.bytes,
                    gguf_url: e.gguf_url.to_string(),
                    tokenizer_url: e.tokenizer_url.to_string(),
                    installed: gguf.is_file() && tok.is_file(),
                    active: active.as_deref() == Some(gguf.as_path()),
                }
            })
            .collect())
    }

    /// Point the ladder at a downloaded GGUF + tokenizer.json and rebuild the
    /// core. The files are read in place (a 270–490 MB copy would be wasted);
    /// the caller keeps them under the app's private data dir.
    pub fn install_local_model(
        &self,
        id: String,
        gguf_path: String,
        tokenizer_path: String,
    ) -> Result<Vec<LocalModelRecord>, BridgeError> {
        let entry = astrid_local_llm::catalog_entry(id.trim()).ok_or_else(|| {
            BridgeError::Config { msg: format!("unknown on-device model `{id}`") }
        })?;
        let gguf = PathBuf::from(gguf_path.trim());
        let tok = PathBuf::from(tokenizer_path.trim());
        for (what, p) in [("model", &gguf), ("tokenizer", &tok)] {
            if !p.is_file() {
                return Err(BridgeError::Config {
                    msg: format!("{what} file not found: {}", p.display()),
                });
            }
        }
        let dir = self
            .data_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(BridgeError::NoStore)?;
        let (mut cfg, _) = AstridConfig::load(&dir).unwrap_or_default();
        cfg.data_dir = dir.clone();
        cfg.providers.local.model_id = Some(entry.id.to_string());
        cfg.providers.local.model_path = Some(gguf.clone());
        cfg.providers.local.tokenizer_path = Some(tok.clone());
        cfg.validate()
            .map_err(|e| BridgeError::Config { msg: e.to_string() })?;
        cfg.save().map_err(|e| BridgeError::Io { msg: e.to_string() })?;
        self.attach_core_with_timeout(dir, self.first_token_timeout_secs)?;
        self.append_event(
            "local.model.installed".into(),
            format!("{} ({})", entry.name, gguf.display()),
        )?;
        self.local_models()
    }

    /// Stop using the on-device model. The files stay on disk so a later
    /// re-install is instant; Kotlin deletes them when the user removes one.
    pub fn remove_local_model(&self) -> Result<Vec<LocalModelRecord>, BridgeError> {
        let dir = self
            .data_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(BridgeError::NoStore)?;
        let (mut cfg, _) = AstridConfig::load(&dir).unwrap_or_default();
        cfg.data_dir = dir.clone();
        cfg.providers.local.model_id = None;
        cfg.providers.local.model_path = None;
        cfg.providers.local.tokenizer_path = None;
        cfg.validate()
            .map_err(|e| BridgeError::Config { msg: e.to_string() })?;
        cfg.save().map_err(|e| BridgeError::Io { msg: e.to_string() })?;
        self.attach_core_with_timeout(dir, self.first_token_timeout_secs)?;
        self.append_event("local.model.removed".into(), "on-device model disabled".into())?;
        self.local_models()
    }

    /// Run one short generation on the active on-device model and hand back
    /// what it said. The Settings card uses this as a "does it work" button:
    /// a load failure (truncated download, wrong tokenizer) becomes a visible
    /// message instead of a silent non-answer in the chat.
    pub fn local_test(&self, prompt: String) -> Result<LocalTestRecord, BridgeError> {
        let dir = self
            .data_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(BridgeError::NoStore)?;
        let (cfg, _) = AstridConfig::load(&dir).unwrap_or_default();
        let (Some(gguf), Some(tok)) = (
            cfg.providers.local.model_path.clone(),
            cfg.providers.local.tokenizer_path.clone(),
        ) else {
            return Err(BridgeError::Config {
                msg: "no on-device model is active — download one and tap Use".into(),
            });
        };
        for (what, p) in [("model", &gguf), ("tokenizer", &tok)] {
            if !p.is_file() {
                return Err(BridgeError::Config {
                    msg: format!("{what} file missing: {}", p.display()),
                });
            }
        }
        let ask = if prompt.trim().is_empty() {
            "Say hello in one short sentence.".to_string()
        } else {
            prompt.trim().to_string()
        };
        let local = cfg.providers.local.clone();
        let protocol = local_protocol(&local);
        let provider = astrid_providers::local::LocalProvider::new(
            gguf,
            tok,
            local.n_ctx,
            local.max_tokens.min(96),
            local.temperature,
            protocol,
        );
        let req = astrid_providers::chat::ChatRequest {
            system: "Answer in one short sentence.".into(),
            messages: vec![astrid_providers::chat::ChatMessage::user(&ask)],
            ..Default::default()
        };
        let started = std::time::Instant::now();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| BridgeError::Config { msg: format!("runtime: {e}") })?;
        use astrid_providers::chat::Provider as _;
        let resp = runtime
            .block_on(provider.chat(&req))
            .map_err(|e| BridgeError::Config { msg: e.to_string() })?;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let tokens = resp.usage.map(|u| u.completion_tokens).unwrap_or(0);
        let tokens_per_sec = if elapsed_ms > 0 {
            tokens as f64 / (elapsed_ms as f64 / 1000.0)
        } else {
            0.0
        };
        Ok(LocalTestRecord {
            text: resp.content.unwrap_or_default().trim().to_string(),
            ms: elapsed_ms,
            tokens,
            tokens_per_sec,
        })
    }

    pub fn uptime_ms(&self) -> u64 {
        now_ms().saturating_sub(self.started_at_ms)
    }

    pub fn permissions_profile(&self) -> String {
        self.profile_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_str()
            .to_string()
    }

    // ---- event log ------------------------------------------------------

    pub fn append_event(&self, kind: String, text: String) -> Result<EventRecord, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        let row = map_store(s.append(&kind, &text))?;
        // Build 1: every persisted audit row also lands on the radar-Q
        // stream (custom channel), stamped with this run's id.
        let env = RadarEnvelope::custom(&kind, &text, &self.current_run);
        let _ = map_store(s.append_envelope(&env));
        Ok(row)
    }

    pub fn recent_events(&self, limit: u32) -> Result<Vec<EventRecord>, BridgeError> {
        // Quick drain before reading: pull whatever already reached the
        // broadcast channel WITHOUT driving the runtime — this method is
        // called from UI polling loops, and blocking here (a turn holds
        // the core mutex for its whole duration; a driving drain parks
        // ~40ms per call) would keep compose from ever reporting idle.
        // The runtime-driving drain after each turn lands the tail rows.
        self.drain_audit_quick();
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.recent(limit))
    }

    pub fn event_count(&self) -> Result<u64, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.count())
    }

    /// Build 1 (radar-K): the capability registry, synced from the core at
    /// boot and persisted. Statuses are docs/audit.md truths — the app
    /// renders built, partial, minimal AND absent rows.
    pub fn capabilities(&self) -> Result<Vec<CapabilityRecord>, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.list_capabilities())
    }

    /// Build 1 (radar-Q): replay the persisted envelopes after `since`, in
    /// sequence order, one radar-Q JSON per row. The live ring is the
    /// real-time surface; this is its durable counterpart.
    pub fn replay_envelopes(&self, since: u64) -> Result<Vec<String>, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(
            s.replay_envelopes(since, 10_000)
                .map(|rows| rows.into_iter().map(|(_, json)| json).collect()),
        )
    }

    /// Build 1: how many radar-Q envelopes are persisted.
    pub fn envelope_count(&self) -> Result<u64, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.envelope_count())
    }

    // ---- chat -----------------------------------------------------------

    /// Start a new chat: a fresh persisted session row becomes the active one.
    /// The outgoing chat's transcript is digested into memory first (#2), so
    /// the conversation survives the switch as recallable summary pages.
    pub fn new_chat(&self) -> Result<ChatSessionRecord, BridgeError> {
        self.synthesize_outgoing_chat();
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        let row = map_store(s.insert_session("New chat"))?;
        map_store(s.kv_set(ACTIVE_SESSION_KV, &row.id.to_string()))?;
        self.append_event("chat.new".into(), format!("session {}", row.id))?;
        Ok(row)
    }

    /// #2: digest the ACTIVE chat's transcript into a memory summary page,
    /// once per chat (a KV marker guards the double-digest). The Rust core
    /// session outlives the chat row; the memory root is the durable part.
    fn synthesize_outgoing_chat(&self) {
        let Ok(s) = self.store.as_ref().ok_or(BridgeError::NoStore) else {
            return;
        };
        let Ok(active) = self.active_session(s) else {
            return;
        };
        // Already digested: once is enough, and forget stays the only
        // deletion path — the memory principles are not regressed.
        let marker = format!("{DIGESTED_CHAT_KV}:{active}");
        if matches!(s.kv_get(&marker), Ok(Some(_))) {
            return;
        }
        let Ok(messages) = s.recent_messages(active, 200) else {
            return;
        };
        if messages.is_empty() {
            return;
        }
        let mut body = String::new();
        let headline = messages
            .iter()
            .find(|m| m.role == "user")
            .map(|m| m.text.clone())
            .unwrap_or_default();
        if !headline.trim().is_empty() {
            let head: String = headline.chars().take(400).collect();
            body.push_str(&format!("{head}\n\n"));
        }
        for m in &messages {
            let who = if m.role == "user" { "user" } else { "astrid" };
            let text: String = m.text.chars().take(400).collect();
            body.push_str(&format!("- {who}: {text}\n"));
        }
        // The headline rides in the TITLE: recall renders hit titles, so a
        // later "what did we talk about" sees the subject directly.
        let title_head: String = headline.chars().take(60).collect();
        let topic = format!("conversation digest: {title_head}");
        let ok = self.core_call(|core| {
            core.session
                .memory
                .synthesize(&topic, &[format!("chat-{active}")], &body)
                .map(|id| {
                    let _ = (active, id);
                })
        });
        if ok.is_ok() {
            let _ = s.kv_set(&marker, "1");
            let _ = self.append_event(
                "memory.chat_digest".into(),
                format!("chat {active} -> summary page"),
            );
            // The memories() cache is refresh-on-turn; a new digest page
            // must be visible immediately after the switch that wrote it.
            let _ = self.core_call(|core| {
                *self
                    .memories_cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) =
                    memory_records(core.session.memory.list_pages());
            });
        }
    }

    pub fn chat_sessions(&self) -> Result<Vec<ChatSessionRecord>, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.list_sessions())
    }

    /// Make a persisted session the active chat. The outgoing chat's
    /// transcript is digested into memory first (#2).
    pub fn open_session(&self, id: i64) -> Result<(), BridgeError> {
        self.synthesize_outgoing_chat();
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.kv_set(ACTIVE_SESSION_KV, &id.to_string()))?;
        self.append_event("chat.open".into(), format!("session {id}"))?;
        Ok(())
    }

    /// The active chat's transcript, oldest first. Creates a session lazily
    /// so a fresh install has a chat to type into.
    pub fn recent_messages(&self, limit: u32) -> Result<Vec<ChatMessageRecord>, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        let session_id = self.active_session(s)?;
        map_store(s.recent_messages(session_id, limit))
    }

    /// Run a REAL turn through the core and persist both sides of the
    /// exchange. The reply is computed by the session pipeline (kernel intent
    /// gate → capability answer / offline agent / provider ladder), never by
    /// the UI.
    pub fn send_message(&self, text: String) -> Result<TurnReply, BridgeError> {
        self.send_message_with_files(text, Vec::new())
    }

    /// Send with attachments: every file is ingested (same sha256 = same
    /// upload, no duplicate rows), linked to the user message, and the turn
    /// runs as usual.
    pub fn send_message_with_files(
        &self,
        text: String,
        paths: Vec<String>,
    ) -> Result<TurnReply, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        let session_id = self.active_session(s)?;
        let mut upload_ids = Vec::new();
        for path in &paths {
            let path_buf = PathBuf::from(path);
            let name = path_buf
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".into());
            let rec = self.ingest_upload(name, path.clone())?;
            upload_ids.push(rec.id);
        }
        let user = map_store(s.insert_message(session_id, "user", &text, ""))?;
        map_store(s.link_message_files(user.id, &upload_ids))?;

        let (answer, provider, turn_id, fallback_reason, usage, ttft_ms) = self.core_call(|core| {
            let report: TurnReport = core
                .rt
                .block_on(core.session.turn(&text))
                .map_err(|e| BridgeError::Io { msg: e.to_string() })?;
            self.refresh_turn_caches(core);
            // An empty answer must never become an empty bubble. Say what
            // happened: the failure the turn reported, or that the backend
            // answered with nothing (an OpenHands server that returns no
            // assistant message looks exactly like a model that said "").
            let answer = report
                .answer
                .filter(|a| !a.trim().is_empty())
                .unwrap_or_else(|| match &report.outcome {
                    TurnOutcome::Failed(error) => format!("The turn failed: {error}"),
                    TurnOutcome::Cancelled => "(stopped before an answer)".to_string(),
                    _ => {
                        if report.provider == "openhands" {
                            "The OpenHands server returned no message. Check Settings > Backend: the server address, the session key, and the server's own logs.".to_string()
                        } else {
                            format!(
                                "{} returned an empty reply. Check Settings > Providers and try the model's Test button.",
                                report.provider
                            )
                        }
                    }
                });
            Ok((
                answer,
                report.provider,
                report.turn_id,
                report.fallback_reason,
                report.usage,
                report.ttft_ms,
            ))
        })??;
        // The turn is over: drain its receipt stream now, so the caller
        // sees the whole turn in the Live trace the moment this returns.
        self.drain_audit();
        map_store(s.insert_message(session_id, "assistant", &answer, &provider))?;
        Ok(TurnReply {
            reply: answer,
            provider,
            turn_id,
            fallback_reason,
            usage: usage.map(|u| UsageRecord {
                prompt_tokens: u.prompt_tokens,
                completion_tokens: u.completion_tokens,
                total_tokens: u.total_tokens,
            }),
            ttft_ms,
        })
    }

    // ---- uploads (picked or captured files, copied + hashed by the core) --

    pub fn ingest_upload(&self, name: String, src_path: String) -> Result<UploadRecord, BridgeError> {
        let dir = self.core_call(|core| core.data_dir.join("uploads"))?;
        map_io(std::fs::create_dir_all(&dir))?;
        let dest = dir.join(format!("{}_{}", now_ms(), safe_name(&name)));
        map_io(std::fs::copy(&src_path, &dest))?;
        let bytes = map_io(std::fs::metadata(&dest))?.len();
        let content = map_io(std::fs::read(&dest))?;
        let rec = map_store(
            self.store
                .as_ref()
                .ok_or(BridgeError::NoStore)?
                .insert_upload(&safe_name(&name), &sha256_hex(&content), bytes),
        )?;
        self.append_event(
            "upload.ingested".into(),
            format!("{} ({} bytes, sha256 {}…)", rec.name, rec.bytes, &rec.sha256[..12.min(rec.sha256.len())]),
        )?;
        Ok(rec)
    }

    pub fn uploads(&self) -> Result<Vec<UploadRecord>, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.list_uploads())
    }

    // ---- photos (camera captures recorded by the bridge) ------------------

    pub fn record_photo(&self, path: String) -> Result<PhotoRecord, BridgeError> {
        let bytes = map_io(std::fs::metadata(&path))?.len();
        let rec = map_store(
            self.store
                .as_ref()
                .ok_or(BridgeError::NoStore)?
                .insert_photo(&path, bytes),
        )?;
        self.append_event("photo.saved".into(), format!("{} ({} bytes)", path.rsplit('/').next().unwrap_or(&path), rec.bytes))?;
        Ok(rec)
    }

    pub fn photos(&self) -> Result<Vec<PhotoRecord>, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.list_photos())
    }

    // ---- memory (five-verb protocol, markdown store) ----------------------

    pub fn remember(&self, topic: String, body: String) -> Result<String, BridgeError> {
        let id = self.core_call(|core| {
            let id = core
                .session
                .memory
                .remember(&topic, &body, "note")
                .map_err(|e| BridgeError::Io { msg: e.to_string() })?;
            *self
                .memories_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner()) =
                memory_records(core.session.memory.list_pages());
            Ok(id)
        })??;
        self.append_event("memory.remember".into(), format!("{topic}: {}", body.chars().take(60).collect::<String>()))?;
        Ok(id)
    }

    pub fn memories(&self) -> Result<Vec<MemoryPageRecord>, BridgeError> {
        Ok(self
            .memories_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    pub fn forget_memory(&self, id: String) -> Result<bool, BridgeError> {
        let ok = self.core_call(|core| {
            let ok = core
                .session
                .memory
                .forget(&id, "removed from the Android UI")
                .is_ok();
            *self
                .memories_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner()) =
                memory_records(core.session.memory.list_pages());
            ok
        })?;
        self.append_event("memory.forget".into(), id.clone())?;
        Ok(ok)
    }

    // ---- workforce (compiled-in roster + skills catalog) -------------------

    pub fn agents(&self) -> Result<Vec<AgentRecord>, BridgeError> {
        Ok(self
            .agents_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    pub fn skills(&self) -> Result<Vec<SkillRecord>, BridgeError> {
        Ok(self
            .skills_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    /// Plugins found by the manifest scan; entries with a `problem` are the
    /// manifests that failed to load — visible, never silent.
    pub fn plugins(&self) -> Result<Vec<PluginRecord>, BridgeError> {
        Ok(self
            .plugins_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    /// The MCP connection report lines the session recorded at startup.
    pub fn mcp_report(&self) -> Result<Vec<String>, BridgeError> {
        Ok(self
            .mcp_report_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    // ---- connectors (state persisted here; intents launched by Android) ----

    pub fn connectors(&self) -> Result<Vec<ConnectorRecord>, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.list_connectors())
    }

    pub fn set_connector(&self, id: String, state: String) -> Result<(), BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.set_connector(&id, &state))?;
        self.append_event("connector.state".into(), format!("{id} → {state}"))?;
        Ok(())
    }

    // ---- approval rules (persisted; enforced live since phase 5) ----------

    pub fn rules(&self) -> Result<Vec<RuleRecord>, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.list_rules())
    }

    pub fn add_rule(&self, pattern: String, decision: String) -> Result<RuleRecord, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        if decision != "allow" && decision != "deny" {
            return Err(BridgeError::Io { msg: "decision must be allow or deny".into() });
        }
        let rec = map_store(s.add_rule(&pattern, &decision))?;
        self.append_event("rule.add".into(), format!("{pattern} → {decision}"))?;
        Ok(rec)
    }

    pub fn delete_rule(&self, id: i64) -> Result<bool, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        let ok = map_store(s.delete_rule(id))?;
        if ok {
            self.append_event("rule.delete".into(), id.to_string())?;
        }
        Ok(ok)
    }

    // ---- phase 5: live approvals + the app-agent shell surface -------------

    /// The agent sandbox folder shell commands are confined to.
    pub fn sandbox_dir(&self) -> String {
        // Lock-free (Build 2): a poll during a turn must never park on the
        // core mutex the turn holds — the turn waits for this very popup.
        self.sandbox_str
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// True while the core's turn loop waits on an approval decision
    /// (BridgeApproval): the popup or the background notification must
    /// answer with resolve_approval.
    pub fn approval_pending(&self) -> bool {
        // Lock-free by design: the turn loop holds the core mutex for its
        // whole run — a locking read would block until the turn ends and
        // never report the pending approval (the v0.1.5 ANR + hang).
        self.approvals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|b| b.is_pending())
            .unwrap_or(false)
    }

    /// The waiting request's kind + details, straight from the approval
    /// bridge — the popup shows it while the turn is still running.
    pub fn approval_request(&self) -> Option<ApprovalRequest> {
        self.approvals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|b| b.pending_request())
            .map(|(kind, details)| ApprovalRequest { kind, details })
    }

    /// Answer the pending turn-loop approval (the one the core asked via
    /// Event::ApprovalRequested). Returns false when nothing was pending.
    /// The registry emits approval.resolved either way; drain_audit lands
    /// it in the Live trace.
    pub fn resolve_approval(&self, approved: bool) -> bool {
        // Lock-free (see approval_pending): the answer must reach the waiting
        // turn loop without touching the mutex the loop itself holds.
        self.approvals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|b| b.respond(approved))
            .unwrap_or(false)
    }

    /// The app-agent shell surface (phase 5). Classifies exactly like the
    /// shell_run tool: read-only runs free; the five approval patterns
    /// (rm -rf, git push, git commit, git reset --hard, curl|sh) return
    /// needs_approval and wait for resolve_shell; hard denies refuse; an
    /// absolute path outside the sandbox folder is refused with a clear
    /// error. Every decision lands in the audit log (Live trace).
    pub fn shell_command(&self, command: String) -> Result<ShellCommandRecord, BridgeError> {
        if self.store.is_none() {
            return Err(BridgeError::NoStore);
        }
        // The user typed this command: Auto/Full treat that as the approval
        // for the High-risk class, while the RiskGuard still asks for the
        // five destructive patterns. ReadOnly is the one profile that must
        // refuse outright.
        let profile = *self
            .profile_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if profile == Profile::ReadOnly {
            let reason =
                "readonly profile allows safe tools only; shell_run is high risk".to_string();
            let _ = self.append_event("shell.refused".into(), format!("shell_run: {reason}"));
            return Ok(ShellCommandRecord {
                outcome: "refused".into(),
                output: String::new(),
                approval_id: String::new(),
                reason,
            });
        }
        let decision = astrid_tools::RiskGuard::refine(
            "shell_run",
            &serde_json::json!({ "command": command.clone() }),
        );
        // Cached at attach: a turn holds the core mutex, and this path is
        // reachable while it does.
        let sandbox = PathBuf::from(
            self.sandbox_str
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        );
        match decision {
            GateDecision::Deny(reason) => {
                let _ = self.append_event("shell.refused".into(), format!("shell_run: {reason}"));
                Ok(ShellCommandRecord {
                    outcome: "refused".into(),
                    output: String::new(),
                    approval_id: String::new(),
                    reason,
                })
            }
            GateDecision::Ask(reason) => {
                let approval_id = astrid_core::ids::new_id("approval");
                let why = reason
                    .unwrap_or_else(|| "this command needs your approval".to_string());
                *self.pending_shell.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((approval_id.clone(), command.clone(), why.clone()));
                let _ = self.append_event(
                    "shell.requested".into(),
                    format!("shell_run[{approval_id}]: {command} — {why}"),
                );
                Ok(ShellCommandRecord {
                    outcome: "needs_approval".into(),
                    output: String::new(),
                    approval_id,
                    reason: why,
                })
            }
            GateDecision::Allow => {
                if let Err(reason) =
                    astrid_tools::gate::shell_sandbox_guard(&command, &sandbox)
                {
                    let _ = self
                        .append_event("shell.refused".into(), format!("shell_run: {reason}"));
                    return Ok(ShellCommandRecord {
                        outcome: "refused".into(),
                        output: String::new(),
                        approval_id: String::new(),
                        reason,
                    });
                }
                self.run_shell_in_sandbox(command)
            }
        }
    }

    /// Answer a pending direct-shell approval from shell_command. Deny
    /// stops the command; Approve runs it in the sandbox folder.
    pub fn resolve_shell(
        &self,
        approval_id: String,
        approved: bool,
    ) -> Result<ShellCommandRecord, BridgeError> {
        let pending = self
            .pending_shell
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        match pending {
            Some((id, command, why)) if id == approval_id => {
                if !approved {
                    let _ = self.append_event(
                        "shell.denied".into(),
                        format!("shell_run: {command}"),
                    );
                    return Ok(ShellCommandRecord {
                        outcome: "refused".into(),
                        output: String::new(),
                        approval_id,
                        reason: format!("denied by you — {why}"),
                    });
                }
                let _ = self.append_event(
                    "shell.approved".into(),
                    format!("shell_run: {command}"),
                );
                let sandbox = PathBuf::from(
                    self.sandbox_str
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone(),
                );
                if let Err(reason) =
                    astrid_tools::gate::shell_sandbox_guard(&command, &sandbox)
                {
                    let _ = self
                        .append_event("shell.refused".into(), format!("shell_run: {reason}"));
                    return Ok(ShellCommandRecord {
                        outcome: "refused".into(),
                        output: String::new(),
                        approval_id,
                        reason,
                    });
                }
                self.run_shell_in_sandbox(command)
            }
            other => {
                // A stale id must not discard the real pending request.
                if other.is_some() {
                    *self.pending_shell.lock().unwrap_or_else(|e| e.into_inner()) = other;
                }
                Err(BridgeError::Io {
                    msg: "no such pending shell approval".into(),
                })
            }
        }
    }

    /// Run a command with cwd INSIDE the app sandbox folder. The core's
    /// tokio runtime gives the same kill-on-timeout semantics the shell_run
    /// tool has (30s hard cap).
    fn run_shell_in_sandbox(&self, command: String) -> Result<ShellCommandRecord, BridgeError> {
        let (output, exit_code) = self.core_call(|core| {
            let sandbox = core.sandbox.clone();
            core.rt.block_on(async {
                use std::process::Stdio;
                use tokio::process::Command;
                let child = Command::new("sh")
                    .arg("-c")
                    .arg(&command)
                    .current_dir(&sandbox)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()
                    .map_err(|e| BridgeError::Io { msg: e.to_string() })?;
                match tokio::time::timeout(
                    std::time::Duration::from_secs(30),
                    child.wait_with_output(),
                )
                .await
                {
                    Ok(Ok(o)) => {
                        let code = o.status.code();
                        let text = format!(
                            "--- stdout ---\n{}\n--- stderr ---\n{}",
                            String::from_utf8_lossy(&o.stdout),
                            String::from_utf8_lossy(&o.stderr)
                        );
                        Ok::<(String, Option<i32>), BridgeError>((text, code))
                    }
                    Ok(Err(e)) => Err(BridgeError::Io { msg: e.to_string() }),
                    Err(_) => Ok((
                        "timed out after 30000ms (process killed)".to_string(),
                        None,
                    )),
                }
            })
        })??;
        let _ = self.append_event(
            "shell.ran".into(),
            format!("shell_run: {command} (exit {exit_code:?})"),
        );
        Ok(ShellCommandRecord {
            outcome: "ran".into(),
            output,
            approval_id: String::new(),
            reason: String::new(),
        })
    }

    // ---- provider config (applied to the ladder on save) --------------------

    pub fn provider(&self) -> Result<ProviderRecord, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        let cfg: ProviderCfg = match map_store(s.kv_get(PROVIDER_KV))? {
            Some(json) => serde_json::from_str(&json)
                .map_err(|e| BridgeError::Store { msg: e.to_string() })?,
            None => ProviderCfg::default(),
        };
        Ok(provider_record(&cfg))
    }

    /// Hand the connector's GitHub token to the tool layer, or clear it.
    /// Memory only: the app owns the durable copy, sealed by the Keystore,
    /// and re-injects it after a restart.
    pub fn set_github_token(&self, token: Option<String>) {
        astrid_tools::set_runtime_token(token);
    }

    /// Whether the tool layer currently holds a GitHub token.
    pub fn github_token_present(&self) -> bool {
        astrid_tools::runtime_token().is_some()
    }

    /// Persist the provider rung and rebuild the session so the ladder
    /// actually serves from it. The API key is stored app-privately and
    /// injected as an environment variable; the config references the var
    /// NAME (keyRef discipline), never the key.
    pub fn set_provider(
        &self,
        name: String,
        base_url: String,
        api_key: String,
        model: String,
    ) -> Result<ProviderRecord, BridgeError> {
        if name.trim().is_empty() {
            return Err(BridgeError::Io { msg: "provider name must not be empty".into() });
        }
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        let cfg = ProviderCfg {
            name: name.trim().to_string(),
            base_url: base_url.trim().to_string(),
            api_key,
            model: model.trim().to_string(),
            protocol: None,
        };
        let json = serde_json::to_string(&cfg)
            .map_err(|e| BridgeError::Store { msg: e.to_string() })?;
        map_store(s.kv_set(PROVIDER_KV, &json))?;
        let data_dir = self.core_call(|core| core.data_dir.clone())?;
        self.attach_core(data_dir)?;
        self.append_event(
            "provider.configured".into(),
            format!("{} → {} ({})", cfg.name, cfg.base_url, cfg.model),
        )?;
        Ok(provider_record(&cfg))
    }

    /// 0.1.6.2: like [`Bridge::set_provider`] with an explicit TOOL
    /// PROTOCOL ("native" | "text"). The hermetic UI tests use "text" to
    /// prove the weak-model path; Settings can expose it later.
    pub fn set_provider_protocol(
        &self,
        name: String,
        base_url: String,
        api_key: String,
        model: String,
        protocol: String,
    ) -> Result<ProviderRecord, BridgeError> {
        if name.trim().is_empty() {
            return Err(BridgeError::Io { msg: "provider name must not be empty".into() });
        }
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        let cfg = ProviderCfg {
            name: name.trim().to_string(),
            base_url: base_url.trim().to_string(),
            api_key,
            model: model.trim().to_string(),
            protocol: Some(protocol),
        };
        let json = serde_json::to_string(&cfg)
            .map_err(|e| BridgeError::Store { msg: e.to_string() })?;
        map_store(s.kv_set(PROVIDER_KV, &json))?;
        let data_dir = self.core_call(|core| core.data_dir.clone())?;
        self.attach_core(data_dir)?;
        self.append_event(
            "provider.configured".into(),
            format!("{} → {} ({} , {} protocol)", cfg.name, cfg.base_url, cfg.model, cfg.protocol.clone().unwrap_or_default()),
        )?;
        Ok(provider_record(&cfg))
    }

    /// Clear the configured provider rung: back to the built-in ladder
    /// (offline last). Settings uses it for "remove provider"; the hermetic
    /// test setup uses it so one class's saved provider never leaks into the
    /// next class's expectations (the chip-label order flake, root-caused).
    pub fn clear_provider(&self) -> Result<(), BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.kv_del(PROVIDER_KV))?;
        let data_dir = self.core_call(|core| core.data_dir.clone())?;
        self.attach_core(data_dir)?;
        self.append_event(
            "provider.cleared".into(),
            "back to the built-in ladder".into(),
        )?;
        Ok(())
    }

    /// Build 2: per-rung rolling health for the Settings screen (see
    /// ProviderLadder::health_snapshot). Goes through the core mutex — the
    /// live ladder lives on the session.
    pub fn rung_health(&self) -> Result<Vec<RungHealthRecord>, BridgeError> {
        Ok(self
            .rung_health_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    /// The effective ladder in try-order (Settings > Providers renders and
    /// reorders these rows; the offline rung is always shown last).
    pub fn ladder_rungs(&self) -> Result<Vec<LadderRungRecord>, BridgeError> {
        let custom = custom_provider_cfg(self)?;
        let saved: Option<Vec<String>> = {
            let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
            match map_store(s.kv_get(LADDER_KV))? {
                Some(json) => serde_json::from_str::<Vec<String>>(&json).ok(),
                None => None,
            }
        };
        let local_active = self
            .local_model_paths()?
            .map(|(g, t)| g.is_file() && t.is_file())
            .unwrap_or(false);
        let mut rungs: Vec<LadderRungRecord> = ladder_order(saved, custom.as_ref().map(|c| c.name.clone()))
            .into_iter()
            .map(|id| {
                let (desc, builtin) = match astrid_providers::builtin_rung(&id) {
                    Some(b) => (b.desc.to_string(), true),
                    None => match &custom {
                        Some(c) if c.name == id => (
                            format!(
                                "your provider — {} ({})",
                                c.base_url,
                                if c.model.is_empty() { "model unset".to_string() } else { c.model.clone() }
                            ),
                            false,
                        ),
                        _ => (format!("configured rung {id}"), false),
                    },
                };
                LadderRungRecord { id, desc, builtin }
            })
            .collect();
        if local_active && !rungs.iter().any(|r| r.id == astrid_providers::LOCAL_RUNG_ID) {
            rungs.insert(
                0,
                LadderRungRecord {
                    id: astrid_providers::LOCAL_RUNG_ID.to_string(),
                    desc: "On-device model — runs on this phone, no network".to_string(),
                    builtin: false,
                },
            );
        }
        rungs.push(LadderRungRecord {
            id: "offline".to_string(),
            desc: "Local fallback agent — answers without a model, never fails".to_string(),
            builtin: false,
        });
        Ok(rungs)
    }

    /// Persist the user's rung order (Settings > Providers). The offline rung
    /// is implicit and always last. Rebuilds the core so the ladder serves
    /// in the new order. The saved order KEEPS "offline" as a row (the UI
    /// lists it); the ladder builder strips it — so a hermetic order of just
    /// ["offline"] is valid and yields offline-only service.
    pub fn set_ladder(&self, order: Vec<String>) -> Result<Vec<LadderRungRecord>, BridgeError> {
        let cleaned: Vec<String> = order
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if cleaned.is_empty() {
            return Err(BridgeError::Io {
                msg: "ladder order must contain at least one rung".into(),
            });
        }
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        let json = serde_json::to_string(&cleaned)
            .map_err(|e| BridgeError::Store { msg: e.to_string() })?;
        map_store(s.kv_set(LADDER_KV, &json))?;
        let data_dir = self.core_call(|core| core.data_dir.clone())?;
        self.attach_core(data_dir)?;
        self.append_event("ladder.order".into(), cleaned.join(" → "))?;
        self.ladder_rungs()
    }

    /// Per-rung network self-test (Settings > Providers > Test): DNS, HTTPS
    /// handshake (GET {base}/models), and a REAL chat request ("Say hi in 3
    /// words") with latency and the first 200 chars of the answer. Every
    /// failure carries the RAW error chain — never swallowed, never pretty.
    pub fn net_selftest(&self, rung_id: String) -> Result<NetSelfTestReport, BridgeError> {
        let rung_id = rung_id.trim().to_string();
        let (base_url, chat_path, model, key) = match astrid_providers::builtin_rung(&rung_id) {
            Some(b) => (
                b.base_url.to_string(),
                b.chat_path.to_string(),
                b.model.to_string(),
                // LLM7's free tier requires a bearer token even though it is
                // keyless; the built-in rung carries the literal "unused".
                b.key.map(str::to_string),
            ),
            None if rung_id == "offline" => {
                return Ok(NetSelfTestReport {
                    rung: rung_id,
                    checks: vec![NetSelfTestCheck {
                        name: "local".to_string(),
                        ok: true,
                        detail: "offline agent — no network involved, always answers".to_string(),
                        ms: 0,
                    }],
                });
            }
            None => {
                let cfg = custom_provider_cfg(self)?.ok_or_else(|| BridgeError::Io {
                    msg: format!("rung {rung_id} is not a configured provider"),
                })?;
                let key = (!cfg.api_key.is_empty()).then(|| cfg.api_key.clone());
                (
                    cfg.base_url.clone(),
                    "/chat/completions".to_string(),
                    if cfg.model.is_empty() {
                        "(model unset)".to_string()
                    } else {
                        cfg.model.clone()
                    },
                    key,
                )
            }
        };
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| BridgeError::Io { msg: err_chain(&e) })?;
        self.core_call(|core| {
            core.rt.block_on(async {
                let mut checks: Vec<NetSelfTestCheck> = Vec::new();

                // DNS lookup of the host.
                let t0 = Instant::now();
                let (host, port) = host_of(&base_url);
                let ms = t0.elapsed().as_millis() as u64;
                match (host.as_str(), port).to_socket_addrs() {
                    Ok(addrs) => {
                        let count = addrs.count();
                        checks.push(NetSelfTestCheck {
                            name: "dns".into(),
                            ok: count > 0,
                            detail: format!("{host} resolved to {count} address(es)"),
                            ms,
                        });
                    }
                    Err(e) => checks.push(NetSelfTestCheck {
                        name: "dns".into(),
                        ok: false,
                        detail: err_chain(&e),
                        ms,
                    }),
                }

                // HTTPS handshake + models listing.
                let t0 = Instant::now();
                let mut models_req = client.get(format!("{base_url}/models"));
                if let Some(k) = key.as_deref() {
                    models_req = models_req.bearer_auth(k);
                }
                match models_req.send().await {
                    Ok(resp) => {
                        let status = resp.status();
                        let ms = t0.elapsed().as_millis() as u64;
                        checks.push(NetSelfTestCheck {
                            name: "https".into(),
                            ok: status.is_success(),
                            detail: format!(
                                "GET {base_url}/models → HTTP {}",
                                status.as_u16()
                            ),
                            ms,
                        });
                    }
                    Err(e) => {
                        let ms = t0.elapsed().as_millis() as u64;
                        checks.push(NetSelfTestCheck {
                            name: "https".into(),
                            ok: false,
                            detail: err_chain(&e),
                            ms,
                        });
                    }
                }

                // A REAL chat request, timed, first 200 chars of the body.
                let t0 = Instant::now();
                let body = serde_json::json!({
                    "model": model,
                    "messages": [{"role": "user", "content": "Say hi in 3 words"}],
                    "max_tokens": 512,
                });
                let mut chat_req = client
                    .post(format!("{base_url}{chat_path}"))
                    .json(&body);
                if let Some(k) = key.as_deref() {
                    chat_req = chat_req.bearer_auth(k);
                }
                match chat_req.send().await {
                    Ok(resp) => {
                        let status = resp.status();
                        let text = resp.text().await.unwrap_or_default();
                        let ms = t0.elapsed().as_millis() as u64;
                        if status.is_success() {
                            let parsed = serde_json::from_str::<serde_json::Value>(&text).ok();
                            let content = parsed
                                .as_ref()
                                .and_then(|v| {
                                    v["choices"][0]["message"]["content"]
                                        .as_str()
                                        .map(str::to_string)
                                })
                                .filter(|s| !s.trim().is_empty())
                                .or_else(|| {
                                    // reasoning-only reply: show it, honestly labeled
                                    parsed.as_ref().and_then(|v| {
                                        v["choices"][0]["message"]["reasoning"]
                                            .as_str()
                                            .map(|s| {
                                                format!("(reasoning-only reply) {s}")
                                            })
                                    })
                                })
                                .unwrap_or_else(|| {
                                    format!(
                                        "(unparsable body) {}",
                                        text.chars().take(200).collect::<String>()
                                    )
                                });
                            let first200: String = content.chars().take(200).collect();
                            checks.push(NetSelfTestCheck {
                                name: "chat".into(),
                                ok: true,
                                detail: format!(
                                    "HTTP {} in {ms} ms — \"{first200}\"",
                                    status.as_u16()
                                ),
                                ms,
                            });
                        } else {
                            let first200: String = text.chars().take(200).collect();
                            checks.push(NetSelfTestCheck {
                                name: "chat".into(),
                                ok: false,
                                detail: format!("HTTP {} — {first200}", status.as_u16()),
                                ms,
                            });
                        }
                    }
                    Err(e) => {
                        let ms = t0.elapsed().as_millis() as u64;
                        checks.push(NetSelfTestCheck {
                            name: "chat".into(),
                            ok: false,
                            detail: err_chain(&e),
                            ms,
                        });
                    }
                }
                NetSelfTestReport { rung: rung_id.clone(), checks }
            })
        })
    }

    // ---- scheduler (rows here; Android WorkManager does the timing) ---------

    pub fn add_task(&self, name: String, every_minutes: u32) -> Result<TaskRecord, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        if every_minutes < 15 {
            return Err(BridgeError::Io { msg: "WorkManager floor is 15 minutes".into() });
        }
        let rec = map_store(s.add_task(&name, every_minutes))?;
        self.append_event("task.add".into(), format!("{} every {}m", rec.name, rec.every_minutes))?;
        Ok(rec)
    }

    pub fn set_task_enabled(&self, id: i64, enabled: bool) -> Result<(), BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.set_task_enabled(id, enabled))?;
        self.append_event("task.state".into(), format!("{id} → {}", if enabled { "on" } else { "off" }))?;
        Ok(())
    }

    pub fn tasks(&self) -> Result<Vec<TaskRecord>, BridgeError> {
        let s = self.store.as_ref().ok_or(BridgeError::NoStore)?;
        map_store(s.list_tasks())
    }
}

impl Bridge {
    /// Run a closure with the embedded core. Replaces a MutexGuard return:
    /// the guard type is internal, the result crosses the FFI.
    fn core_call<R>(&self, f: impl FnOnce(&Core) -> R) -> Result<R, BridgeError> {
        let mut guard = self.core.lock().unwrap_or_else(|e| e.into_inner());
        let core = guard.as_mut().ok_or(BridgeError::NoCore)?;
        Ok(f(core))
    }

    fn drain_audit_quick(&self) {
        let store = match self.store.as_ref() {
            Some(s) => s.clone(),
            None => return,
        };
        let mut guard = match self.core.try_lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        let core = match guard.as_mut() {
            Some(c) => c,
            None => return,
        };
        let events = &mut core.events;
        loop {
            match events.try_recv() {
                Ok(event) => {
                    if let Some((kind, text)) = event_row(&event) {
                        let _ = store.append(&kind, &text);
                    }
                    // Build 1: the radar-Q envelope rides along with the
                    // audit row (taxonomy events fold; deltas too — they are
                    // real stream events, the audit log just doesn't render).
                    let env = RadarEnvelope::from_taxonomy(&event, &self.current_run);
                    let _ = store.append_envelope(&env);
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    }

    /// Synchronously drain the core's event stream into the audit log (the
    /// Live trace screen). The eventlog pump task only runs while the
    /// runtime is driven, so this block_on-drives it in short windows until
    /// the stream is quiet, appending every receipt to the store — a turn's
    /// rows are visible the moment the turn or the next audit read returns.
    fn drain_audit(&self) {
        let store = match self.store.as_ref() {
            Some(s) => s.clone(),
            None => return,
        };
        // Non-blocking: core_call HOLDS the core mutex for the whole turn
        // (a streaming turn can run for seconds). A UI poll of the audit log
        // must never block behind it — the explicit post-turn drain lands
        // those rows when the turn completes.
        let mut guard = match self.core.try_lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        let core = match guard.as_mut() {
            Some(c) => c,
            None => return,
        };
        let started = std::time::Instant::now();
        let mut quiet_windows = 0u32;
        core.rt.block_on(async {
            loop {
                match tokio::time::timeout(
                    std::time::Duration::from_millis(20),
                    core.events.recv(),
                )
                .await
                {
                    Ok(Ok(event)) => {
                        quiet_windows = 0;
                        if let Some((kind, text)) = event_row(&event) {
                            let _ = store.append(&kind, &text);
                        }
                        let env = RadarEnvelope::from_taxonomy(&event, &self.current_run);
                        let _ = store.append_envelope(&env);
                    }
                    Ok(Err(_)) => break, // sender dropped: stream closed
                    Err(_) => {
                        // A quiet 20 ms window; two in a row means the
                        // mpsc → broadcast pipeline is fully flushed.
                        quiet_windows += 1;
                        if quiet_windows >= 2
                            || started.elapsed() > std::time::Duration::from_millis(200)
                        {
                            break;
                        }
                    }
                }
            }
        });
    }

    fn active_session(&self, s: &Store) -> Result<i64, BridgeError> {
        if let Some(id) = map_store(s.kv_get(ACTIVE_SESSION_KV))? {
            if let Ok(id) = id.parse::<i64>() {
                return Ok(id);
            }
        }
        let row = map_store(s.insert_session("New chat"))?;
        map_store(s.kv_set(ACTIVE_SESSION_KV, &row.id.to_string()))?;
        Ok(row.id)
    }

    fn attached_data_dir(&self) -> Result<PathBuf, BridgeError> {
        self.data_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(BridgeError::NoCore)
    }

    /// (Re)build the embedded core from the persisted provider config. The
    /// rebuild keeps the bridge's OWN first-token timeout (see the
    /// `first_token_timeout_secs` field) instead of silently resetting it.
    fn attach_core(&self, data_dir: PathBuf) -> Result<(), BridgeError> {
        self.attach_core_with_timeout(data_dir, self.first_token_timeout_secs.max(1))
    }

    fn attach_core_with_timeout(&self, data_dir: PathBuf, first_token_timeout_secs: u64) -> Result<(), BridgeError> {
        // Cache the sandbox BEFORE anything can park the poll on the core
        // mutex (see the sandbox_str field note — the approvalWait deadlock).
        *self.sandbox_str.lock().unwrap_or_else(|e| e.into_inner()) =
            data_dir.join("agent-sandbox").display().to_string();
        map_io(std::fs::create_dir_all(&data_dir))?;
        *self.data_dir.lock().unwrap_or_else(|e| e.into_inner()) = Some(data_dir.clone());

        // The app's config.toml is authoritative (Settings > Backend writes
        // it). A malformed file falls back to defaults instead of blocking
        // boot; Android always forces the safe profile and no stdio MCP.
        let (mut cfg, _warnings) =
            AstridConfig::load(&data_dir).unwrap_or_else(|_| (AstridConfig::default(), Vec::new()));
        cfg.data_dir = data_dir.clone();
        cfg.permissions = Profile::Auto;
        cfg.mcp.enabled = false; // stdio MCP servers are a phase-9 surface
        let mut custom_name: Option<String> = None;
        if let Some(json) = map_store(
            self.store
                .as_ref()
                .ok_or(BridgeError::NoStore)?
                .kv_get(PROVIDER_KV),
        )? {
            if let Ok(pcfg) = serde_json::from_str::<ProviderCfg>(&json) {
                if !pcfg.base_url.is_empty() {
                    let local = cfg.providers.local.clone();
                    cfg.providers = ProvidersConfig {
                        ladder: Vec::new(), // the effective order is set below
                        local_only: false,
                        local,
                        first_token_timeout_secs: first_token_timeout_secs.max(1),
                        local_first_token_secs: cfg.providers.local_first_token_secs,
                        providers: [(
                            pcfg.name.clone(),
                            ProviderConfig {
                                base_url: Some(pcfg.base_url.clone()),
                                model: (!pcfg.model.is_empty()).then_some(pcfg.model.clone()),
                                // The key goes straight to the provider. It is
                                // never placed in the process environment,
                                // where shell/plugin/MCP/hook children could
                                // read it.
                                key_ref: None,
                                key: (!pcfg.api_key.is_empty())
                                    .then(|| pcfg.api_key.clone()),
                                // Build 2 fix: the configured tool protocol
                                // MUST survive the rebuild — it was
                                // hardcoded None here, so set_provider_
                                // protocol's "text" never reached the rung
                                // (the rung served native and the session
                                // narrated the wrong pick).
                                protocol: pcfg.protocol.clone(),
                            },
                        )]
                        .into_iter()
                        .collect(),
                    };
                    custom_name = Some(pcfg.name.clone());
                }
            }
        }
        // Effective ladder (Phase 4.1): the saved order wins (Settings >
        // Providers reorder); otherwise built-in keyless rungs first, then
        // the user's own rung; the offline agent is implicit and last.
        let saved: Option<Vec<String>> = match map_store(
            self.store
                .as_ref()
                .ok_or(BridgeError::NoStore)?
                .kv_get(LADDER_KV),
        )? {
            Some(json) => serde_json::from_str::<Vec<String>>(&json).ok(),
            None => None,
        };
        cfg.providers.ladder = ladder_order(saved, custom_name);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| BridgeError::Io { msg: e.to_string() })?;

        // Phase 5: the agent sandbox folder — a dedicated directory under the
        // app data dir. Shell commands run ONLY inside it (cwd + path guard).
        let sandbox = data_dir.join("agent-sandbox");
        std::fs::create_dir_all(&sandbox)
            .map_err(|e| BridgeError::Io { msg: e.to_string() })?;
        // The browser engine, when the app attached one at boot AND the user
        // enabled the group. Read before the session is built so the registry
        // carries the browser tools; a rebuild (provider change, toggle) picks
        // it up again the same way.
        let browser = if self.browser_tools_enabled() {
            self.browser
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        } else {
            None
        };
        let (session, events) = rt.block_on(Session::new_with_browser(
            cfg,
            sandbox.clone(),
            None, // live approvals: the popup / notification answers
            browser,
        ))
        .map_err(|e| BridgeError::Io { msg: e.to_string() })?;

        // Snapshot everything the UI polls. Computed before the core is
        // published, then written while holding the core lock so the lock
        // order is always core → cache.
        let profile = session.cfg.permissions;
        let agents = agent_records(&session);
        let skills = skill_records(&session);
        let plugins = plugin_records(&session);
        let mcp_report = session.mcp_report.clone();
        let memories = memory_records(session.memory.list_pages());
        let health: Vec<RungHealthRecord> = rt
            .block_on(session.ladder.health_snapshot())
            .into_iter()
            .map(|h| RungHealthRecord {
                id: h.id,
                consecutive_failures: h.consecutive_failures,
                cooldown_secs: h.cooldown_secs,
                last_error: h.last_error,
            })
            .collect();

        // 0.1.6.2: the stream pump gets its OWN broadcast cursor (receivers
        // clone independently); it fills the ring the UI polls. Started here
        // so it lives exactly as long as the runtime.
        let stream_ring = self.stream_ring.clone();
        let pump_rx = rt.block_on(async { session.subscribe_stream() });
        rt.block_on(async move {
            spawn_stream_pump(pump_rx, stream_ring);
        });

        // The approval bridge, reachable WITHOUT the core mutex (see the
        // field comment): the popup derives the request mid-turn from here.
        *self
            .approvals
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(session.approval_bridge.clone());

        // The Stop button's handle: same no-core-mutex discipline as the
        // approval bridge (the turn loop checks it between deltas).
        *self
            .turn_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::clone(&session.cancel));

        // The event receiver lives on the Core and is drained synchronously
        // (drain_audit): after every turn and before every audit read.
        let mut core_guard = self.core.lock().unwrap_or_else(|e| e.into_inner());
        *core_guard = Some(Core {
            rt,
            session,
            data_dir,
            events,
            sandbox,
            stream_ring: self.stream_ring.clone(),
        });
        *self
            .profile_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = profile;
        *self
            .rung_health_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = health;
        *self
            .agents_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = agents;
        *self
            .skills_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = skills;
        *self
            .mcp_report_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = mcp_report;
        *self
            .plugins_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = plugins;
        *self
            .memories_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = memories;
        drop(core_guard);
        Ok(())
    }

    /// Refresh the turn-varying snapshots. Called with the core lock already
    /// held (inside `core_call`), so the lock order stays core → cache.
    fn refresh_turn_caches(&self, core: &Core) {
        let health: Vec<RungHealthRecord> = core
            .rt
            .block_on(core.session.ladder.health_snapshot())
            .into_iter()
            .map(|h| RungHealthRecord {
                id: h.id,
                consecutive_failures: h.consecutive_failures,
                cooldown_secs: h.cooldown_secs,
                last_error: h.last_error,
            })
            .collect();
        *self
            .rung_health_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = health;
        *self
            .memories_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) =
            memory_records(core.session.memory.list_pages());
    }
}

uniffi::setup_scaffolding!("astrid_ffi");

#[cfg(test)]
mod stream_ring_tests {
    use super::*;

    #[test]
    fn poll_json_drains_since_and_reports_next() {
        let ring = StreamRing::default();
        let _ = ring.push("{\"type\":\"narration\",\"text\":\"one\"}".into());
        let _b = ring.push("{\"type\":\"narration\",\"text\":\"two\"}".into());
        let out = ring.poll_json(0);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["next"], serde_json::json!(2), "next = last seq; poll(next) drains nothing new");
        let events = v["events"].as_array().unwrap();
        assert_eq!(events.len(), 2, "since=0 means seen-nothing: both events");
        assert!(events[0].as_str().unwrap().contains("one"));
        // Since = 2 (everything seen): nothing new.
        let out = ring.poll_json(2);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["events"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn coalesce_push_accumulates_text_into_one_event() {
        let ring = StreamRing::default();
        ring.coalesce_push("answer.delta", "t1", "Hel");
        ring.coalesce_push("answer.delta", "t1", "lo w");
        ring.coalesce_push("answer.delta", "t1", "orld");
        let out = ring.poll_json(0);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let events = v["events"].as_array().unwrap();
        assert_eq!(events.len(), 3, "each flush is one ring event; the pump accumulates BEFORE flushing");
        let texts: Vec<String> = events
            .iter()
            .map(|e| {
                let v: serde_json::Value = serde_json::from_str(e.as_str().unwrap()).unwrap();
                v["text"].as_str().unwrap().to_string()
            })
            .collect();
        assert_eq!(texts, ["Hel", "lo w", "orld"]);
    }

    #[test]
    fn drop_oldest_marks_truncation_for_late_pollers() {
        let ring = StreamRing::default();
        for i in 0..(STREAM_RING_CAP + 50) {
            ring.push(format!("{{\"i\":{i}}}"));
        }
        let out = ring.poll_json(0);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["truncated"], serde_json::json!(true));
        assert!(v["events"].as_array().unwrap().len() <= STREAM_RING_CAP);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host that answers nothing: enough to prove the group is registered.
    struct NullHost;

    impl crate::browser::BrowserHostCallback for NullHost {
        fn open(
            &self,
            _session: String,
            _url: String,
            _wait_ms: u64,
        ) -> std::result::Result<crate::browser::BrowserPage, crate::browser::BrowserFfiError> {
            Err(crate::browser::BrowserFfiError::Unavailable {
                reason: "null host".into(),
            })
        }

        fn observe(
            &self,
            _session: String,
        ) -> std::result::Result<crate::browser::BrowserPage, crate::browser::BrowserFfiError> {
            Err(crate::browser::BrowserFfiError::Unavailable {
                reason: "null host".into(),
            })
        }

        fn close(&self, _session: String) -> std::result::Result<(), crate::browser::BrowserFfiError> {
            Ok(())
        }

        fn evaluate(
            &self,
            _session: String,
            _script: String,
        ) -> std::result::Result<crate::browser::BrowserEval, crate::browser::BrowserFfiError> {
            Err(crate::browser::BrowserFfiError::Unavailable {
                reason: "null host".into(),
            })
        }

        fn click(
            &self,
            _session: String,
            _x: f64,
            _y: f64,
        ) -> std::result::Result<crate::browser::BrowserAct, crate::browser::BrowserFfiError> {
            Err(crate::browser::BrowserFfiError::Unavailable {
                reason: "null host".into(),
            })
        }

        fn screenshot(
            &self,
            _session: String,
        ) -> std::result::Result<crate::browser::BrowserFrame, crate::browser::BrowserFfiError> {
            Err(crate::browser::BrowserFfiError::Unavailable {
                reason: "null host".into(),
            })
        }

        fn probe(
            &self,
        ) -> std::result::Result<crate::browser::BrowserCapabilities, crate::browser::BrowserFfiError>
        {
            Err(crate::browser::BrowserFfiError::Unavailable {
                reason: "null host".into(),
            })
        }
    }

    /// The browser group is opt-in: an engine that has not answered on this
    /// device must not put five tools in front of the model. A host attached
    /// at boot is not consent, and a crash in the engine must not be able to
    /// take chat with it.
    #[test]
    fn browser_tools_are_off_until_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let b = Bridge::with_core(
            dir.path().join("astrid.db").to_string_lossy().to_string(),
            dir.path().to_string_lossy().to_string(),
        )
        .unwrap();
        b.attach_browser_host(Box::new(NullHost));
        assert!(b.browser_attached());
        assert!(!b.browser_tools_enabled());
        assert_eq!(b.tool_names().len(), 28);
        assert!(!b.tool_names().iter().any(|n| n.starts_with("browser_")));

        b.set_browser_tools_enabled(true).unwrap();
        assert!(b.browser_tools_enabled());
        let names = b.tool_names();
        assert_eq!(names.len(), 33);
        assert!(names.contains(&"browser_open".to_string()));
        assert!(names.contains(&"browser_observe".to_string()));
        assert!(names.contains(&"browser_act".to_string()));
        assert!(names.contains(&"browser_screenshot".to_string()));
        assert!(names.contains(&"browser_close".to_string()));

        b.set_browser_tools_enabled(false).unwrap();
        assert_eq!(b.tool_names().len(), 28);
    }

    /// A failed switch must not become the backend: before this, saving an
    /// unreachable server left every later turn failing on connect while the
    /// Providers card still said the server was answering.
    #[test]
    fn configure_backend_refuses_an_unreachable_server() {
        let dir = tempfile::tempdir().unwrap();
        let b = Bridge::with_core(
            dir.path().join("astrid.db").to_string_lossy().to_string(),
            dir.path().to_string_lossy().to_string(),
        )
        .unwrap();
        let err = b
            .configure_backend(
                "openhands".into(),
                "http://127.0.0.1:1".into(),
                "test/model".into(),
                String::new(),
                String::new(),
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("not reachable"), "got: {err}");
        assert!(err.contains("native agent"), "must say what still answers: {err}");
        assert_eq!(b.backend_info().unwrap().kind, "native");
        assert!(!dir.path().join("secrets/openhands-session.key").exists());
    }

    #[test]
    fn probe_reports_a_closed_port_and_a_live_one() {
        let dir = tempfile::tempdir().unwrap();
        let b = Bridge::with_core(
            dir.path().join("astrid.db").to_string_lossy().to_string(),
            dir.path().to_string_lossy().to_string(),
        )
        .unwrap();
        assert!(!b.probe_backend("http://127.0.0.1:1".into()).reachable);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        assert!(b.probe_backend(url).reachable);
    }

    #[test]
    fn configure_backend_persists_keys_and_rebuilds() {
        let dir = tempfile::tempdir().unwrap();
        let b = Bridge::with_core(
            dir.path().join("astrid.db").to_string_lossy().to_string(),
            dir.path().to_string_lossy().to_string(),
        )
        .unwrap();
        assert_eq!(b.backend_info().unwrap().kind, "native");
        // The switch now probes the address first, so the test server has to
        // exist: any listening socket proves reachability.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());

        // A default agent server runs without auth: switching with empty key
        // fields must succeed and store no session key.
        let info = b
            .configure_backend(
                "openhands".into(),
                url.clone(),
                "test/model".into(),
                String::new(),
                String::new(),
            )
            .unwrap();
        assert_eq!(info.kind, "openhands");
        assert!(!info.has_session_key);
        assert!(!dir.path().join("secrets/openhands-session.key").exists());

        let info = b
            .configure_backend(
                "openhands".into(),
                url.clone(),
                "test/model".into(),
                "SUPERSECRETSESSIONKEY".into(),
                "SUPERSECRETLLMKEY".into(),
            )
            .unwrap();
        assert_eq!(info.kind, "openhands");
        assert!(info.has_session_key && info.has_llm_key);
        assert_eq!(info.base_url, url.as_str());

        let cfg_raw = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(cfg_raw.contains("openhands"));
        assert!(!cfg_raw.contains("SUPERSECRET"));
        let key_path = dir.path().join("secrets/openhands-session.key");
        assert_eq!(std::fs::read_to_string(&key_path).unwrap(), "SUPERSECRETSESSIONKEY");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // An empty model means "use the app's provider": the model, key and
        // endpoint come from Settings > Providers.
        b.set_provider(
            "groq".into(),
            "https://api.groq.com/openai/v1".into(),
            "PROVIDERKEY".into(),
            "llama-3.1-8b-instant".into(),
        )
        .unwrap();
        let info = b
            .configure_backend(
                "openhands".into(),
                url.clone(),
                String::new(),
                String::new(),
                String::new(),
            )
            .unwrap();
        assert_eq!(info.model, "llama-3.1-8b-instant");
        assert_eq!(info.base_url, url.as_str());
        assert!(info.has_llm_key);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("secrets/openhands-llm.key")).unwrap(),
            "PROVIDERKEY"
        );
        let cfg_raw = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!cfg_raw.contains("PROVIDERKEY"));
        assert!(cfg_raw.contains("api.groq.com"));

        // Switching back keeps the stored keys but stops using them.
        let info = b
            .configure_backend("native".into(), String::new(), String::new(), String::new(), String::new())
            .unwrap();
        assert_eq!(info.kind, "native");
        assert_eq!(b.backend_info().unwrap().kind, "native");
    }

    #[test]
    fn clear_provider_returns_to_the_built_in_ladder() {
        let dir = tempfile::tempdir().unwrap();
        let b = Bridge::with_core(
            dir.path().join("astrid.db").to_string_lossy().to_string(),
            dir.path().to_string_lossy().to_string(),
        )
        .unwrap();
        b.set_provider(
            "fake".to_string(),
            "http://127.0.0.1:1".to_string(),
            String::new(),
            "fake-model".to_string(),
        )
        .unwrap();
        assert_eq!(b.provider().unwrap().name, "fake");
        b.clear_provider().unwrap();
        assert_eq!(b.provider().unwrap().name, "");
        // Clearing twice is fine (idempotent).
        b.clear_provider().unwrap();
    }

    #[test]
    fn local_test_explains_why_it_cannot_run() {
        let dir = tempfile::tempdir().unwrap();
        let b = Bridge::with_core(
            dir.path().join("astrid.db").to_string_lossy().to_string(),
            dir.path().to_string_lossy().to_string(),
        )
        .unwrap();
        // Nothing selected yet.
        let err = b.local_test(String::new()).unwrap_err().to_string();
        assert!(err.contains("no on-device model is active"), "{err}");

        // Selected, but the files are gone (user deleted them from a file
        // manager): the message names the missing file, never a silent hang.
        let models = b.local_models_dir().unwrap();
        let folder = std::path::Path::new(&models).join("smollm2-360m");
        std::fs::create_dir_all(&folder).unwrap();
        let gguf = folder.join("smollm2-360m.gguf");
        let tok = folder.join("tokenizer.json");
        std::fs::write(&gguf, b"not a gguf").unwrap();
        std::fs::write(&tok, b"{}").unwrap();
        b.install_local_model(
            "smollm2-360m".into(),
            gguf.to_string_lossy().to_string(),
            tok.to_string_lossy().to_string(),
        )
        .unwrap();
        std::fs::remove_file(&gguf).unwrap();
        let err = b.local_test(String::new()).unwrap_err().to_string();
        assert!(err.contains("model file missing"), "{err}");
    }

    #[test]
    fn ladder_order_handles_the_hermetic_offline_only_order() {
        // setLadder(["offline"]) — the UI/test hermetic switch — must yield
        // an empty pre-offline ladder (from_config re-appends offline).
        assert_eq!(
            ladder_order(Some(vec!["offline".to_string()]), None),
            Vec::<String>::new()
        );
        // Fresh install: built-ins first; the user's rung follows.
        assert_eq!(
            ladder_order(None, Some("mine".to_string())),
            vec![
                "kilo-auto/free".to_string(),
                "pollinations".to_string(),
                "llm7".to_string(),
                "ovhcloud".to_string(),
                "mine".to_string()
            ]
        );
    }

    #[test]
    fn app_info_matches_the_version_file() {
        let b = Bridge::new();
        let info = b.app_info();
        assert_eq!(info.name, "Astrid");
        assert_eq!(info.version, env!("ASTRID_VERSION"));
        assert!(!info.tagline.is_empty());
    }

    #[test]
    fn greeting_carries_the_version() {
        let b = Bridge::new();
        assert!(b.greeting().contains(env!("ASTRID_VERSION")));
    }

    #[test]
    fn ready_state_reports_live_core_facts() {
        // #3: the hero card is built from the LIVE core session — agent
        // name, backend, profile, tool/skill counts, a filled greeting.
        let dir = tempfile::tempdir().expect("tempdir");
        let b = Bridge::with_core(
            dir.path().join("astrid.db").to_string_lossy().into_owned(),
            dir.path().join("data").to_string_lossy().into_owned(),
        )
        .expect("bridge");
        let rs = b.ready_state().expect("ready state");
        assert_eq!(rs.agent_name, "Astrid");
        assert_eq!(rs.backend, "native");
        assert_eq!(rs.profile, "auto");
        assert!(rs.tool_count >= 20, "the builtin registry is live");
        assert!(rs.skill_count >= 5, "bundled skills are live");
        assert_eq!(rs.version, env!("ASTRID_VERSION"));
        assert!(!rs.provider_desc.is_empty());
        assert!(
            !rs.greeting_line.is_empty(),
            "the greeting line must be a real sentence"
        );
        assert!(
            !rs.greeting_line.contains('{'),
            "no raw placeholders in the hero: {}",
            rs.greeting_line
        );
        assert!(rs.starters.len() >= 3, "starters for click-to-fill");
        assert!(rs.starters.iter().all(|s| !s.is_empty()));
    }

    #[test]
    fn chat_transcripts_are_digested_into_memory_once() {
        // #2 on Android: switching away from a chat digests its transcript
        // into a memory summary page — once (a KV marker guards the repeat).
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        // Offline-only: no network from a unit test.
        std::fs::write(
            data_dir.join("config.toml"),
            "[providers]\nlocal_only = true\nladder = []\n",
        )
        .unwrap();
        let data = data_dir.to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge");
        b.send_message("my favorite editor is neovim".into()).expect("turn");
        // Switching to a new chat digests the outgoing transcript.
        b.new_chat().expect("new chat");
        let pages = b.memories().expect("memories");
        assert!(
            pages.iter().any(|p| p.title.contains("conversation digest")),
            "a digest page must exist: {pages:?}"
        );
        let count_first = pages
            .iter()
            .filter(|p| p.title.contains("conversation digest"))
            .count();
        // Re-opening the old chat and switching again must NOT double-digest.
        let sessions = b.chat_sessions().expect("sessions");
        let old = sessions.iter().max_by_key(|s| s.message_count).expect("old chat");
        b.open_session(old.id).expect("open old");
        b.new_chat().expect("new chat again");
        let count_second = b
            .memories()
            .expect("memories")
            .iter()
            .filter(|p| p.title.contains("conversation digest"))
            .count();
        assert_eq!(count_first, count_second, "the digest is written once per chat");
    }

    #[test]
    fn ensure_fresh_chat_lands_in_a_new_empty_conversation() {
        // #3 acceptance: cold start lands directly in a usable NEW
        // conversation — and re-opens do not pile up empty chat rows.
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data = dir.path().join("data").to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge");
        // 1. First open: no active chat -> one is created, empty.
        let first = b.ensure_fresh_chat().expect("fresh chat");
        assert_eq!(first.message_count, 0);
        // 2. Re-open with no messages: the SAME chat — no pile-up.
        let second = b.ensure_fresh_chat().expect("fresh chat");
        assert_eq!(first.id, second.id, "an empty chat is reused");
        assert_eq!(b.chat_sessions().expect("sessions").len(), 1);
        // 3. After a real exchange, the next open starts a NEW fresh chat
        //    (no stale transcript), and the old one stays in the list.
        b.send_message("hello".into()).expect("turn");
        let third = b.ensure_fresh_chat().expect("fresh chat");
        assert_ne!(third.id, first.id, "a transcripted chat is not reused");
        assert_eq!(third.message_count, 0);
        assert_eq!(b.chat_sessions().expect("sessions").len(), 2);
    }
    #[test]
    fn approval_reads_answer_while_the_turn_holds_the_core_mutex() {
        // The v0.1.5 regression: approval_pending/resolve went through the
        // core mutex, which the turn loop holds for its whole run — the popup
        // could neither see nor answer a mid-turn approval, the request sat
        // out its 120s timeout, and MainActivity's onPause read froze the
        // main thread (ANR). The surface must work with the mutex HELD.
        let dir = std::env::temp_dir().join(format!("astrid-ffi-approval-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let b = Bridge::with_core(
            dir.join("astrid.db").to_string_lossy().to_string(),
            dir.join("core").to_string_lossy().to_string(),
        )
        .unwrap();
        // A request arrives mid-turn: registered on the approval bridge while
        // "the turn loop" (here: this test) holds the core mutex.
        let approvals = b
            .approvals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .unwrap()
            .clone();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        assert!(approvals.register("turn", "{\"tool\":\"shell_run\",\"command\":\"rm -rf x\"}", tx));
        // Hold the core mutex exactly like a running turn does.
        let core_guard = b.core.lock().unwrap_or_else(|e| e.into_inner());
        assert!(b.approval_pending(), "pending must be visible with the mutex held");
        let req = b
            .approval_request()
            .expect("details must be readable with the mutex held");
        assert_eq!(req.kind, "turn");
        assert!(req.details.contains("rm -rf"));
        assert!(
            b.resolve_approval(false),
            "the answer must reach the waiting turn with the mutex held"
        );
        assert!(!b.approval_pending());
        drop(core_guard);
        let _ = std::fs::remove_dir_all(&dir);
    }


    #[test]
    fn uptime_is_small_and_monotonic() {
        let b = Bridge::new();
        let first = b.uptime_ms();
        std::thread::sleep(std::time::Duration::from_millis(15));
        let second = b.uptime_ms();
        assert!(first <= 50, "fresh bridge should report ~0 uptime");
        assert!(second >= first, "uptime must be monotonic");
    }

    #[test]
    fn bridge_without_store_reports_nostore() {
        let b = Bridge::new();
        let err = b.append_event("x".into(), "y".into()).unwrap_err();
        assert!(matches!(err, BridgeError::NoStore));
    }

    #[test]
    fn with_store_logs_a_boot_event() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let b = Bridge::with_store(path.clone()).expect("bridge with store");
        let rows = b.recent_events(10).expect("recent");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "core.boot");
        assert!(rows[0].text.contains(env!("ASTRID_VERSION")));
        assert_eq!(b.event_count().expect("count"), 1);
    }

    /// The real chat path: a full core must answer "hi" from the kernel gate
    /// — the reply is computed by Rust, persisted in SQLite, and labeled
    /// with its provider.
    #[test]
    fn send_message_runs_the_real_turn_pipeline() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        // #5 made small talk answer through a real rung when one can serve,
        // which would make this unit test hit the network (kilo-auto) and
        // flap on provider latency. Pin the core to offline-only: the kernel
        // gate answers from the deterministic pool, no network involved.
        std::fs::write(
            data_dir.join("config.toml"),
            "[providers]\nlocal_only = true\nladder = []\n",
        )
        .unwrap();
        let data = data_dir.to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge with core");

        let reply = b.send_message("hi".into()).expect("turn");
        assert!(
            !reply.reply.trim().is_empty(),
            "small talk must be answered by the kernel gate, got: {}",
            reply.reply
        );
        assert!(
            !reply.reply.contains("{name}") && !reply.reply.contains("{provider}"),
            "pool placeholders must be filled with live facts: {}",
            reply.reply
        );
        assert_eq!(
            reply.provider, "local (no model)",
            "small talk is answered by the kernel gate, never by a provider"
        );

        let msgs = b.recent_messages(10).expect("messages");
        assert_eq!(msgs.len(), 2, "user + assistant persisted");
        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[0].text, "hi");
        assert_eq!(msgs[1].role, "assistant");

        // sessions listing shows the lazily created chat
        let sessions = b.chat_sessions().expect("sessions");
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title, "hi");
        assert_eq!(sessions[0].message_count, 2);
    }

    #[test]
    fn send_with_files_ingests_links_and_dedupes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data = dir.path().join("data").to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge with core");

        let src = dir.path().join("report.md");
        std::fs::write(&src, "attached content\n").unwrap();
        let p = src.to_string_lossy().into_owned();
        b.send_message_with_files("see attached".into(), vec![p.clone(), p.clone()])
            .expect("turn with files");

        // same sha256 ingested twice -> ONE upload row
        assert_eq!(b.uploads().expect("uploads").len(), 1);
        // the user bubble carries the file name
        let msgs = b.recent_messages(10).expect("messages");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].files, vec!["report.md".to_string()]);
        assert!(msgs[1].files.is_empty());
    }

    #[test]
    fn uploads_are_copied_hashed_and_listed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data = dir.path().join("data").to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge with core");

        let src = dir.path().join("note.md");
        std::fs::write(&src, "# hello\nfrom a SAF pick\n").unwrap();
        let rec = b
            .ingest_upload("note.md".into(), src.to_string_lossy().into_owned())
            .expect("ingest");
        assert_eq!(rec.name, "note.md");
        assert!(rec.bytes > 0);
        assert_eq!(rec.sha256.len(), 64);
        assert_eq!(b.uploads().expect("list").len(), 1);
    }

    #[test]
    fn memory_rules_connectors_persist() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data = dir.path().join("data").to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge with core");

        b.remember("coffee".into(), "Oat latte, no sugar".into()).expect("remember");
        let pages = b.memories().expect("pages");
        assert!(pages.iter().any(|p| p.title.contains("coffee")));

        b.add_rule("rm -rf*".into(), "deny".into()).expect("rule");
        assert_eq!(b.rules().expect("rules").len(), 1);
        let rule = b.rules().unwrap()[0].clone();
        assert!(b.delete_rule(rule.id).expect("delete"));
        assert!(b.rules().expect("rules").is_empty());

        let connectors = b.connectors().expect("connectors");
        assert!(connectors.len() >= 3, "seeded connector rows");
        b.set_connector("github".into(), "connected".into()).expect("set");
        assert!(b
            .connectors()
            .unwrap()
            .iter()
            .any(|c| c.id == "github" && c.state == "connected"));

        let agents = b.agents().expect("agents");
        assert!(!agents.is_empty(), "bundled roster must be non-empty");
        let skills = b.skills().expect("skills");
        assert!(!skills.is_empty(), "bundled skills must be non-empty");
    }

    #[test]
    fn ui_getters_read_caches_without_a_core() {
        let b = Bridge::new();
        assert_eq!(b.permissions_profile(), Profile::Auto.as_str());
        assert!(b.agents().unwrap().is_empty());
        assert!(b.skills().unwrap().is_empty());
        assert!(b.plugins().unwrap().is_empty());
        assert!(b.mcp_report().unwrap().is_empty());
        assert!(b.memories().unwrap().is_empty());
        assert!(b.rung_health().unwrap().is_empty());
    }

    #[test]
    fn memory_cache_updates_after_remember_and_forget() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data = dir.path().join("data").to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge with core");
        let id = b
            .remember("deploy note".into(), "the body".into())
            .expect("remember");
        assert!(
            b.memories().unwrap().iter().any(|m| m.id == id),
            "the cache must see the new page"
        );
        assert!(b.forget_memory(id.clone()).expect("forget"));
        let page = b
            .memories()
            .unwrap()
            .into_iter()
            .find(|m| m.id == id)
            .expect("page still listed");
        assert!(page.forgotten, "the cache must see the tombstone");
    }

    #[test]
    fn the_shell_surface_asks_denies_runs_and_refuses_outside_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data = dir.path().join("data").to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge with core");

        // Read-only commands run free, inside the sandbox folder.
        let rec = b.shell_command("echo ffi-shell-ok".into()).expect("shell");
        assert_eq!(rec.outcome, "ran", "read-only must run without asking");
        assert!(rec.output.contains("ffi-shell-ok"), "got: {}", rec.output);

        // A risky command asks first and carries an approval id + reason.
        let rec = b.shell_command("rm -rf sub".into()).expect("shell");
        assert_eq!(rec.outcome, "needs_approval");
        assert!(!rec.approval_id.is_empty(), "an approval id must be returned");
        assert!(rec.reason.contains("rm -rf"), "the popup why: {}", rec.reason);

        // Deny stops the command.
        let id = rec.approval_id.clone();
        let rec = b.resolve_shell(id, false).expect("resolve");
        assert_eq!(rec.outcome, "refused");
        assert!(rec.reason.contains("denied by you"), "got: {}", rec.reason);

        // Approve runs the command inside the sandbox folder.
        let rec = b.shell_command("rm -rf sub2".into()).expect("shell");
        let rec = b.resolve_shell(rec.approval_id, true).expect("resolve");
        assert_eq!(rec.outcome, "ran");

        // A path outside the sandbox folder is refused with a clear error.
        let rec = b.shell_command("cat /etc/passwd".into()).expect("shell");
        assert_eq!(rec.outcome, "refused");
        assert!(
            rec.reason.contains("outside the sandbox folder"),
            "got: {}",
            rec.reason
        );

        // Every decision is in the audit log (Live trace).
        let rows = b.recent_events(60u32).expect("rows");
        for kind in [
            "shell.requested",
            "shell.approved",
            "shell.denied",
            "shell.ran",
            "shell.refused",
        ] {
            assert!(
                rows.iter().any(|r| r.kind == kind),
                "the audit log must contain a {kind} row"
            );
        }
    }

    #[test]
    fn the_sandbox_folder_is_a_dedicated_agent_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data = dir.path().join("data").to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge with core");
        let sandbox = b.sandbox_dir();
        assert!(
            sandbox.ends_with("agent-sandbox"),
            "sandbox must be a dedicated folder, got: {sandbox}"
        );
        assert!(
            std::path::Path::new(&sandbox).is_dir(),
            "the sandbox folder must exist: {sandbox}"
        );
    }

    #[test]
    fn a_turns_audit_rows_are_visible_the_moment_send_returns() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data = dir.path().join("data").to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge with core");

        let reply = b.send_message("hi".into()).expect("offline turn");
        assert!(!reply.reply.is_empty());

        // The tail of the turn (turn.completed and the final narrations)
        // must be in the audit log the moment send_message returns — no
        // later turn or pump tick required.
        let rows = b.recent_events(100u32).expect("rows");
        assert!(
            rows.iter().any(|r| r.kind == "turn.completed"),
            "turn.completed must be drained into the audit log immediately"
        );
    }

    /// A streamed turn writes one audit row per event, so the log has to be
    /// bounded or the phone fills up. The cap keeps the newest rows; the id is
    /// the sequence, so "newest" is exact.
    #[test]
    fn the_audit_log_is_bounded_and_keeps_the_newest_rows() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.db").to_string_lossy().into_owned();
        let s = crate::store::Store::open_with_caps(&path, 10, 10, 5).expect("store");
        for i in 0..20 {
            s.append("test.row", &format!("row {i}")).expect("append");
        }
        assert_eq!(s.event_count().expect("count"), 10, "the cap holds");
        let rows = s.recent(50).expect("rows");
        assert!(
            rows.iter().any(|r| r.text == "row 19"),
            "the newest row survives: {rows:?}"
        );
        assert!(
            !rows.iter().any(|r| r.text == "row 9"),
            "the oldest rows are the ones pruned: {rows:?}"
        );
    }

    /// A log that grew while pruning was off (an older build, a long turn)
    /// is trimmed on the next open, before anything reads it.
    #[test]
    fn opening_prunes_a_log_that_outgrew_its_cap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.db").to_string_lossy().into_owned();
        {
            let s = crate::store::Store::open_with_caps(&path, 10, 10, 0).expect("store");
            for i in 0..50 {
                s.append("test.row", &format!("row {i}")).expect("append");
            }
            assert_eq!(s.event_count().expect("count"), 50, "no pruning in-process");
        }
        let s = crate::store::Store::open_with_caps(&path, 10, 10, 5).expect("reopen");
        assert_eq!(s.event_count().expect("count"), 10, "open prunes");
    }

    /// The envelope log carries the same rows plus a payload, so it is the
    /// table that actually costs disk. Same cap, same code path.
    #[test]
    fn the_envelope_log_is_bounded_too() {
        use astrid_core::envelope::RadarEnvelope;
        let envelope = |i: usize| -> RadarEnvelope {
            serde_json::from_value(serde_json::json!({
                "event_id": format!("ev-{i}"),
                "sequence": 0,
                "run_id": "run-test",
                "task_id": null,
                "agent_id": null,
                "parent_agent_id": null,
                "step_id": null,
                "timestamp": "2026-01-01T00:00:00Z",
                "provider": null,
                "model": null,
                "event_type": "test",
                "channel": "status",
                "visibility": "user_visible",
                "payload": {},
                "terminal": false
            }))
            .expect("envelope")
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.db").to_string_lossy().into_owned();
        let s = crate::store::Store::open_with_caps(&path, 10, 10, 5).expect("store");
        for i in 0..20 {
            s.append_envelope(&envelope(i)).expect("append");
        }
        assert_eq!(s.envelope_count().expect("count"), 10, "the cap holds");
    }

    /// Build 1: append_event writes the audit row AND a radar-Q envelope
    /// (custom channel, stamped with this run's id); replay returns it.
    #[test]
    fn append_event_also_writes_a_radar_q_envelope() {
        let dir = tempfile::tempdir().expect("tempdir");
        let b = Bridge::with_store(dir.path().join("a.db").to_string_lossy().into_owned())
            .expect("bridge with store");
        let boot_envelopes = b.envelope_count().expect("count");
        assert_eq!(boot_envelopes, 1, "the core.boot marker is the first envelope");

        b.append_event("test.kind".into(), "hello replay".into())
            .expect("append");
        assert_eq!(b.envelope_count().expect("count"), 2);

        let rows = b.replay_envelopes(1).expect("replay");
        assert_eq!(rows.len(), 1, "since=1: only the appended envelope");
        let v: serde_json::Value = serde_json::from_str(&rows[0]).expect("envelope json");
        assert_eq!(v["event_type"], "test.kind");
        assert_eq!(v["channel"], "custom");
        assert_eq!(v["sequence"], 2, "the row id is the sequence");
        assert!(v["run_id"].as_str().unwrap().starts_with("run_"), "run-stamped");
        for field in ["event_id", "run_id", "timestamp", "visibility", "payload", "terminal"] {
            assert!(v.get(field).is_some(), "replayed envelope missing {field}");
        }
        // since=2 (everything seen) drains nothing new.
        assert!(b.replay_envelopes(2).expect("replay").is_empty());
    }

    /// Build 1: the core event drains write envelopes too — a turn's
    /// receipts land on the radar-Q stream with taxonomy-derived channels.
    #[test]
    fn drains_write_envelopes_for_core_events() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data = dir.path().join("data").to_string_lossy().into_owned();
        let b = Bridge::with_core(db, data).expect("bridge with core");

        b.send_message("hi".into()).expect("offline turn");
        b.recent_events(100u32).expect("drain");

        let rows = b.replay_envelopes(0).expect("replay");
        let parsed: Vec<serde_json::Value> = rows
            .iter()
            .map(|r| serde_json::from_str(r).expect("envelope json"))
            .collect();
        assert!(
            parsed.iter().any(|v| v["event_type"] == "turn.started"),
            "turn.started must reach the envelope stream"
        );
        let done = parsed.iter().find(|v| v["event_type"] == "turn.completed");
        let done = done.expect("turn.completed must reach the envelope stream");
        assert_eq!(done["terminal"], true, "turn completion is terminal");
        assert_eq!(done["channel"], "state");
        assert!(
            parsed.iter().any(|v| v["channel"] == "narration" || v["channel"] == "activity"),
            "turn activity (activity/narration channel) must reach the envelope stream"
        );
        // Every persisted channel is one of the radar's 14 — no rogue kinds.
        const CHANNELS: [&str; 14] = [
            "answer", "status", "activity", "narration", "reasoning_summary", "tool", "audio",
            "transcript", "media", "source", "usage", "state", "error", "custom",
        ];
        for v in &parsed {
            assert!(
                CHANNELS.contains(&v["channel"].as_str().unwrap()),
                "rogue channel: {}",
                v["channel"]
            );
            assert_eq!(v["visibility"], "user_visible");
        }
        // Sequences are 1-based and strictly increasing in replay order.
        let seqs: Vec<u64> = parsed.iter().map(|v| v["sequence"].as_u64().unwrap()).collect();
        assert_eq!(seqs[0], 1);
        assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "sequences contiguous");
    }

    /// Build 1: nothing unredacted reaches disk, whatever the caller passed.
    #[test]
    fn envelopes_are_redacted_at_rest() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::open(&dir.path().join("a.db").to_string_lossy()).expect("store");
        let mut env = RadarEnvelope::custom("probe", "x", "run_1");
        env.payload = serde_json::json!({
            "api_key": "sk-untouched-secret",
            "note": "fine"
        });
        let seq = store.append_envelope(&env).expect("append");
        let rows = store.replay_envelopes(0, 100).expect("replay");
        let (_, json) = rows.into_iter().find(|(id, _)| *id == seq).expect("row");
        assert!(json.contains("[REDACTED]"), "key blanked at rest");
        assert!(!json.contains("sk-untouched-secret"), "secret must not survive");
        assert!(json.contains("fine"), "non-secret data survives");
    }

    /// Build 1: the radar-K registry is synced at boot and reports the
    /// audit's TRUE statuses, including the honest absent rows.
    #[test]
    fn capabilities_sync_at_boot_report_true_statuses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let b = Bridge::with_store(dir.path().join("a.db").to_string_lossy().into_owned())
            .expect("bridge with store");
        let caps = b.capabilities().expect("capabilities");
        assert!(caps.len() >= 30, "registry shrank? {} entries", caps.len());
        const VOCAB: [&str; 4] = ["built", "partial", "minimal", "absent"];
        for c in &caps {
            assert!(VOCAB.contains(&c.status.as_str()), "{}: bad status {}", c.id, c.status);
            assert!(c.evidence.starts_with("docs/"), "{}: evidence must cite docs", c.id);
            if c.status == "built" {
                assert!(!c.tests.is_empty(), "{}: built without tests", c.id);
            }
            if c.status == "absent" {
                assert!(!c.enabled, "{}: absent but enabled", c.id);
            }
        }
        let absent = caps.iter().find(|c| c.id == "cross-device").expect("cross-device row");
        assert_eq!(absent.status, "absent", "the gap must be reported, not hidden");
    }

    /// Root cause of the 7 Kotlin failures (pre-existing at 8f7b931, NOT a
    /// Build 1 regression): every core rebuild went through attach_core(30 s),
    /// discarding the with_core_timeout value — so the hermetic suite's
    /// 1-second slide narrated "30 s" and every turn stalled 30 s. The
    /// rebuild must preserve the bridge's own timeout. Regression: hang rung
    /// + set_ladder/set_provider AFTER with_core_timeout(1) must slide in 1 s.
    #[test]
    fn rebuild_preserves_the_first_token_timeout() {
        let hang = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let hang_port = hang.local_addr().unwrap().port();
        // Hold every connection open without ever streaming an item: the
        // rung hangs. Same contract as astrid-providers' spawn_hang_mock:
        // drain the request headers, ANSWER WITH SSE HEADERS (the setup
        // phase — connect/send/pre-flight — sits OUTSIDE the first-token
        // timeout; without headers the client's own 300 s timeout fires
        // first), then never produce a data item.
        std::thread::spawn(move || {
            for stream in hang.incoming() {
                let mut s = match stream {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let mut buf = [0u8; 4096];
                let mut seen = Vec::new();
                loop {
                    match std::io::Read::read(&mut s, &mut buf) {
                        Ok(n) if n > 0 => {
                            seen.extend_from_slice(&buf[..n]);
                            if seen.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                let _ = std::io::Write::write_all(
                    &mut s,
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
                );
                let _ = std::io::Write::flush(&mut s);
                // Hold the connection open far beyond any test timeout.
                loop {
                    std::thread::park();
                }
            }
        });

        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("astrid.db").to_string_lossy().into_owned();
        let data = dir.path().join("data").to_string_lossy().into_owned();
        let b = Bridge::with_core_timeout(db, data, 1).expect("bridge");
        // THE REBUILD: both setters used to reset the timeout to 30 s.
        b.set_ladder(vec!["hang".into()]).expect("ladder");
        b.set_provider(
            "hang".into(),
            format!("http://127.0.0.1:{hang_port}/v1"),
            String::new(),
            "m1".into(),
        )
        .expect("provider");
        let started = Instant::now();
        let reply = b.send_message("answer me".into()).expect("turn");
        let elapsed = started.elapsed();
        assert!(
            reply.provider == "offline",
            "the slide target is the implicit offline rung, got {}",
            reply.provider
        );
        assert!(
            elapsed < Duration::from_secs(15),
            "the rebuild reset the timeout to 30 s — the turn took {elapsed:?}"
        );
        // The narration states the honest number: 1 s, not the old hardcoded 30.
        let stream = b.poll_stream(0);
        assert!(
            stream.contains("did not answer within 1 s (first-token timeout)"),
            "narration must say 1 s, ring: {}",
            &stream[..stream.len().min(1400)]
        );
    }
}
