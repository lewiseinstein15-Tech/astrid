//! The tool registry: the 28 builtins plus THE pipeline every call goes
//! through (ARCHITECTURE.md §3) — unknown check, started receipt, RiskGuard,
//! PreToolUse hooks, permission gate, approval, execute, terminal receipt.
//! Receipts always pair: exactly one terminal event per started receipt.

use astrid_core::ids::{new_id, now_iso};
use astrid_core::{
    redact_args, run_hook, Error, Event, HookDecision, HookEvent, HookRegistry, Profile, Receipt,
    ReceiptStatus, Result, Risk,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;
use tokio::sync::mpsc;

use crate::gate::{GateDecision, PermissionGate, RiskGuard};

/// Who answers approval questions. `true` = approved.
#[async_trait::async_trait]
pub trait ApprovalSink: Send + Sync {
    async fn request(&self, tool: &str, details: &str) -> bool;
}

/// Who actually runs sub-agent turns. The tools crate routes; the binary
/// implements the real sub-turn.
#[async_trait::async_trait]
pub trait DelegateSink: Send + Sync {
    async fn delegate(&self, agent_id: &str, task: &str) -> Result<String>;
}

/// Everything a tool execution needs. Immutable from the tool's perspective;
/// the binary builds one per turn.
#[derive(Clone)]
pub struct ToolCtx {
    pub session_id: String,
    pub turn_id: String,
    pub data_dir: std::path::PathBuf,
    /// Every fs tool resolves paths inside this root.
    pub confinement_root: std::path::PathBuf,
    pub memory: Arc<astrid_memory::MemoryKernel>,
    pub skills: Arc<astrid_workforce::SkillIndex>,
    pub events: mpsc::Sender<Event>,
    pub approval: Arc<dyn ApprovalSink>,
    pub delegate: Arc<dyn DelegateSink>,
    pub provider_desc: String,
    pub agent_count: usize,
}

/// A single builtin or extension tool.
#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn risk(&self) -> Risk;
    /// JSON schema object: `{"type":"object","properties":{…},"required":[…]}`.
    fn parameters_schema(&self) -> Value;
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput>;
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub content: String,
    pub meta_json: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters_json_schema: Value,
}

pub struct ToolRegistry {
    tools: Vec<Arc<dyn Tool>>,
    /// Profile knob for the pipeline's permission gate; the binary sets it
    /// from config (`registry.gate.profile = cfg.permissions`).
    pub gate: PermissionGate,
    /// Approvals the user already granted this session, keyed by tool + the
    /// squeezed command line (or the args for other tools). A repeated
    /// identical call runs without another tap — a different line still
    /// asks, and denials are never remembered (a retry re-asks).
    session_allows: Mutex<HashSet<String>>,
    /// Live mirror of registered tool names, shared with CapabilityReport.
    tool_names: Arc<RwLock<Vec<String>>>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Char-safe truncation (never splits a UTF-8 code point).
pub(crate) fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}…[truncated {} chars]", s.chars().count())
    }
}

/// Registry-safe tool-name fragment: lowercase ASCII alphanumerics, other
/// characters folded to `_`, capped at 40 chars. Shared by the plugin loader
/// and the MCP adapters so provenance prefixes stay consistent.
pub fn sanitize_fragment(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    out.truncate(40);
    out
}

async fn emit(ctx: &ToolCtx, event: Event) {
    // A dropped event bus must not fail the tool that emitted into it.
    let _ = ctx.events.send(event).await;
}

fn refusal_reason(e: &Error) -> String {
    match e {
        Error::ToolRefused { reason, .. } => reason.clone(),
        Error::HookBlocked(reason) => reason.clone(),
        other => other.to_string(),
    }
}

/// Human reason carried by refusal-shaped errors (`ToolRefused`,
/// `HookBlocked`); used by the binary to plumb refusals into tool results.
pub fn refusal_reason_of(e: &Error) -> String {
    refusal_reason(e)
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            tools: Vec::new(),
            gate: PermissionGate::new(Profile::default()),
            session_allows: Mutex::new(HashSet::new()),
            tool_names: Arc::new(RwLock::new(Vec::new())),
        }
    }

    /// The signature an approval is remembered under. For `shell_run` it
    /// is the whitespace-squeezed command line; other tools use their
    /// canonical args JSON. Session-only, never persisted to disk.
    fn approval_signature(tool: &str, args: &Value) -> String {
        if tool == "shell_run" {
            let squeezed = args
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            format!("shell_run:{squeezed}")
        } else {
            format!("{tool}:{}", serde_json::to_string(args).unwrap_or_default())
        }
    }

    /// Remember an approval the user granted, so an identical retry this
    /// session runs without another popup.
    pub fn remember_approval(&self, tool: &str, args: &Value) {
        let sig = Self::approval_signature(tool, args);
        self.session_allows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(sig);
    }

    /// True when this exact call was already approved this session.
    pub fn is_approved_this_session(&self, tool: &str, args: &Value) -> bool {
        let sig = Self::approval_signature(tool, args);
        self.session_allows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(&sig)
    }

    /// Drop the remembered approvals (a new session starts clean).
    pub fn clear_session_approvals(&self) {
        self.session_allows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// The 28 builtins plus the five browser tools, in menu order. The
    /// browser group is only present when an engine is attached: a build with
    /// no WebView (the TUI) must not advertise a capability it cannot serve.
    pub fn with_builtins_and_browser(
        browser: Option<Arc<dyn astrid_core::browser::BrowserHost>>,
    ) -> Self {
        let mut registry = Self::with_builtins();
        if let Some(host) = browser {
            for tool in crate::builtin::browser_tools(host) {
                registry.register(tool);
            }
        }
        registry
    }

    /// Register the 28 builtins in menu order.
    pub fn with_builtins() -> Self {
        use crate::builtin::*;
        let mut registry = Self::new();
        for tool in [
            Arc::new(FsRead) as Arc<dyn Tool>,
            Arc::new(FsWrite),
            Arc::new(FsEdit),
            Arc::new(FsLs),
            Arc::new(FsGrep),
            Arc::new(ShellRun),
            Arc::new(MemRememberTool),
            Arc::new(MemRecallTool),
            Arc::new(MemForgetImage),
            Arc::new(MemDreamTool),
            Arc::new(SkillsList),
            Arc::new(SkillsLoad),
            Arc::new(WebFetch),
            Arc::new(WebSearch::new()),
            Arc::new(GithubRepo),
            Arc::new(GithubIssues),
            Arc::new(GithubComment),
            Arc::new(GithubReadFile),
            Arc::new(GithubWriteFile),
            Arc::new(GithubCreateBranch),
            Arc::new(GithubOpenPr),
            Arc::new(GithubPrView),
            Arc::new(GithubPrFiles),
            Arc::new(GithubPrReview),
            Arc::new(GithubPrUpdate),
            Arc::new(GithubPrMerge),
            Arc::new(AgentDelegate),
            Arc::new(CapabilityReport::new(registry.tool_names.clone())),
        ] {
            registry.register(tool);
        }
        registry
    }

    /// Add a tool (builtins or bin-supplied extensions) and refresh the live
    /// name mirror CapabilityReport reads.
    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        self.tool_names
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tool.name().to_string());
        self.tools.push(tool);
    }

    pub fn names(&self) -> Vec<String> {
        self.tools.iter().map(|t| t.name().to_string()).collect()
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.iter().find(|t| t.name() == name).cloned()
    }

    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools
            .iter()
            .map(|t| ToolDefinition {
                name: t.name().to_string(),
                description: t.description().to_string(),
                parameters_json_schema: t.parameters_schema(),
            })
            .collect()
    }

    /// THE pipeline (ARCHITECTURE.md §3). Every call, every time.
    pub async fn dispatch(
        &self,
        ctx: &ToolCtx,
        name: &str,
        args: Value,
        hooks: &HookRegistry,
        hook_timeout_ms: u64,
    ) -> Result<ToolOutput> {
        // 1. Unknown tools are refused before any receipt exists.
        let Some(tool) = self.get(name) else {
            return Err(Error::ToolRefused {
                tool: name.to_string(),
                reason: "unknown tool".to_string(),
            });
        };

        let call_id = new_id("call");
        // The class the call actually carries: a read-only shell command is
        // Safe even though the tool can do anything.
        let risk = RiskGuard::effective_risk(name, &args, tool.risk());
        let redacted = redact_args(&args);

        // 2. Started receipt (redacted args only — the raw args never leave).
        emit(
            ctx,
            Event::ToolStarted {
                receipt: Receipt {
                    call_id: call_id.clone(),
                    tool: name.to_string(),
                    risk,
                    args_json: serde_json::to_string(&redacted)
                        .unwrap_or_else(|_| "{}".to_string()),
                    started_at: now_iso(),
                    duration_ms: 0,
                    status: ReceiptStatus::Started,
                },
            },
        )
        .await;

        // 3. RiskGuard: refuse on the ACTUAL args (mkfs, sudo, …); an Ask
        // from the guard means the argument itself is risky (the phase 5
        // approval list) — its reason is shown in the approval popup.
        let risk_decision = RiskGuard::refine(name, &args);
        if let GateDecision::Deny(reason) = &risk_decision {
            tracing::warn!(tool = name, %reason, "risk guard refused tool args");
            let labeled = format!("[gate: {}] {reason}", risk_decision.label());
            emit_refused(ctx, &call_id, name, &labeled).await;
            return Err(Error::ToolRefused {
                tool: name.to_string(),
                reason: labeled,
            });
        }
        let guard_ask_reason: Option<String> = match &risk_decision {
            GateDecision::Ask(reason) => reason.clone(),
            _ => None,
        };

        // 4. PreToolUse hooks, sequentially; Block refuses the call.
        let hook_payload = json!({
            "session_id": ctx.session_id,
            "turn_id": ctx.turn_id,
            "tool": name,
            "risk": risk.as_str(),
            "args": redacted,
        });
        for spec in hooks.specs_for(&HookEvent::PreToolUse, name) {
            let spec = with_timeout_floor(&spec, hook_timeout_ms);
            let decision = run_hook(&spec, &hook_payload, Some(&ctx.session_id)).await;
            let (label, blocked) = match &decision {
                HookDecision::Allow => ("allow".to_string(), None),
                HookDecision::Block { reason } => ("block".to_string(), Some(reason.clone())),
                HookDecision::Warn { .. } => ("warn".to_string(), None),
                HookDecision::FailOpen { .. } => ("fail-open".to_string(), None),
            };
            emit(
                ctx,
                Event::HookFired {
                    event: HookEvent::PreToolUse.as_str().to_string(),
                    script: spec.command.clone(),
                    decision: label,
                },
            )
            .await;
            if let Some(reason) = blocked {
                tracing::warn!(tool = name, %reason, "pre_tool_use hook blocked the call");
                emit_refused(ctx, &call_id, name, &reason).await;
                return Err(Error::HookBlocked(reason));
            }
        }

        // 5. Permission gate: deny → refused; ask → approval sink. An Ask
        // from the RiskGuard wins: the concrete arguments are risky even
        // when the tool risk class alone would allow.
        let gate_decision = if guard_ask_reason.is_some() {
            GateDecision::Ask(guard_ask_reason.clone())
        } else {
            self.gate.decision(risk)
        };
        match &gate_decision {
            GateDecision::Deny(reason) => {
                tracing::info!(tool = name, %reason, "permission gate denied tool");
                let labeled = format!("[gate: {}] {reason}", gate_decision.label());
                emit_refused(ctx, &call_id, name, &labeled).await;
                fire_permission_denied(ctx, hooks, name, risk, &labeled, hook_timeout_ms).await;
                return Err(Error::ToolRefused {
                    tool: name.to_string(),
                    reason: labeled,
                });
            }
            GateDecision::Ask(ask_reason) => {
                let mut details_value = redacted.clone();
                if let Some(why) = ask_reason {
                    if let Value::Object(ref mut map) = details_value {
                        map.insert("reason".to_string(), Value::String(why.clone()));
                    }
                }
                let details = serde_json::to_string(&details_value).unwrap_or_default();
                // PermissionRequest hooks run BEFORE the popup. A Block is a
                // denial, exactly like a gate deny.
                let request_payload = json!({
                    "session_id": ctx.session_id,
                    "turn_id": ctx.turn_id,
                    "tool": name,
                    "risk": risk.as_str(),
                    "args": redacted,
                    "reason": ask_reason,
                });
                if let Some(reason) = run_tool_hooks(
                    ctx,
                    hooks,
                    HookEvent::PermissionRequest,
                    name,
                    &request_payload,
                    hook_timeout_ms,
                )
                .await
                {
                    let labeled = format!("[hook: block] {reason}");
                    emit_refused(ctx, &call_id, name, &labeled).await;
                    fire_permission_denied(ctx, hooks, name, risk, &labeled, hook_timeout_ms)
                        .await;
                    return Err(Error::HookBlocked(reason));
                }
                // Session memory: an identical call already approved this
                // session runs without another popup. The hook above still
                // ran, so a hook-side policy cannot be bypassed silently.
                if self.is_approved_this_session(name, &args) {
                    tracing::debug!(tool = name, "approval remembered for this session");
                } else {
                    let approval_id = new_id("approval");
                    emit(
                        ctx,
                        Event::ApprovalRequested {
                            approval_id: approval_id.clone(),
                            tool: name.to_string(),
                            details: details.clone(),
                        },
                    )
                    .await;
                    let approved = ctx.approval.request(name, &details).await;
                    emit(
                        ctx,
                        Event::ApprovalResolved {
                            approval_id,
                            approved,
                        },
                    )
                    .await;
                    if !approved {
                        tracing::info!(tool = name, "approval denied");
                        emit_refused(ctx, &call_id, name, "approval denied").await;
                        fire_permission_denied(
                            ctx,
                            hooks,
                            name,
                            risk,
                            "approval denied",
                            hook_timeout_ms,
                        )
                        .await;
                        return Err(Error::ToolRefused {
                            tool: name.to_string(),
                            reason: "approval denied".to_string(),
                        });
                    }
                    // Remember ONLY grants; a denied call re-asks on retry.
                    self.remember_approval(name, &args);
                }
            }
            GateDecision::Allow => {}
        }

        // 6. Execute, then close the receipt pair honestly.
        let started = Instant::now();
        let result = tool.execute(&args, ctx).await;
        let duration_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(output) => {
                emit(
                    ctx,
                    Event::ToolCompleted {
                        call_id: call_id.clone(),
                        tool: name.to_string(),
                        result_preview: truncate_chars(&output.content, 500),
                        duration_ms,
                    },
                )
                .await;
                // PostToolUse hooks are non-blocking by contract: warn /
                // fail-open (even a Block) is logged, never acted on.
                let post_payload = json!({
                    "session_id": ctx.session_id,
                    "turn_id": ctx.turn_id,
                    "tool": name,
                    "result_preview": truncate_chars(&output.content, 500),
                });
                for spec in hooks.specs_for(&HookEvent::PostToolUse, name) {
                    let spec = with_timeout_floor(&spec, hook_timeout_ms);
                    let decision = run_hook(&spec, &post_payload, Some(&ctx.session_id)).await;
                    emit(
                        ctx,
                        Event::HookFired {
                            event: HookEvent::PostToolUse.as_str().to_string(),
                            script: spec.command.clone(),
                            decision: decision_label(&decision),
                        },
                    )
                    .await;
                }
                Ok(output)
            }
            Err(e) => {
                let error = truncate_chars(&e.to_string(), 300);
                emit(
                    ctx,
                    Event::ToolFailed {
                        call_id: call_id.clone(),
                        tool: name.to_string(),
                        error: error.clone(),
                        duration_ms,
                    },
                )
                .await;
                let fail_payload = json!({
                    "session_id": ctx.session_id,
                    "turn_id": ctx.turn_id,
                    "tool": name,
                    "error": error,
                });
                for spec in hooks.specs_for(&HookEvent::PostToolUseFailure, name) {
                    let spec = with_timeout_floor(&spec, hook_timeout_ms);
                    let decision = run_hook(&spec, &fail_payload, Some(&ctx.session_id)).await;
                    emit(
                        ctx,
                        Event::HookFired {
                            event: HookEvent::PostToolUseFailure.as_str().to_string(),
                            script: spec.command.clone(),
                            decision: decision_label(&decision),
                        },
                    )
                    .await;
                }
                Err(e)
            }
        }
    }
}

fn decision_label(decision: &HookDecision) -> String {
    match decision {
        HookDecision::Allow => "allow".to_string(),
        HookDecision::Block { .. } => "block".to_string(),
        HookDecision::Warn { .. } => "warn".to_string(),
        HookDecision::FailOpen { .. } => "fail-open".to_string(),
    }
}

/// The dispatch param is the config default; a per-hook `timeout_ms` overrides.
fn with_timeout_floor(spec: &astrid_core::HookSpec, default_ms: u64) -> astrid_core::HookSpec {
    let mut spec = spec.clone();
    if spec.timeout_ms.is_none() {
        spec.timeout_ms = Some(default_ms);
    }
    spec
}

async fn emit_refused(ctx: &ToolCtx, call_id: &str, tool: &str, reason: &str) {
    emit(
        ctx,
        Event::ToolRefused {
            call_id: call_id.to_string(),
            tool: tool.to_string(),
            reason: reason.to_string(),
        },
    )
    .await;
}

/// Run every hook registered for `event`/`tool`, emit a `hook.fired` receipt
/// per script, and return the first Block reason (None = not blocked).
async fn run_tool_hooks(
    ctx: &ToolCtx,
    hooks: &HookRegistry,
    event: HookEvent,
    tool: &str,
    payload: &Value,
    hook_timeout_ms: u64,
) -> Option<String> {
    let mut block = None;
    for spec in hooks.specs_for(&event, tool) {
        let spec = with_timeout_floor(&spec, hook_timeout_ms);
        let decision = run_hook(&spec, payload, Some(&ctx.session_id)).await;
        emit(
            ctx,
            Event::HookFired {
                event: event.as_str().to_string(),
                script: spec.command.clone(),
                decision: decision_label(&decision),
            },
        )
        .await;
        if block.is_none() {
            if let HookDecision::Block { reason } = decision {
                block = Some(reason);
            }
        }
    }
    block
}

async fn fire_permission_denied(
    ctx: &ToolCtx,
    hooks: &HookRegistry,
    tool: &str,
    risk: Risk,
    reason: &str,
    hook_timeout_ms: u64,
) {
    let payload = json!({
        "session_id": ctx.session_id,
        "turn_id": ctx.turn_id,
        "tool": tool,
        "risk": risk.as_str(),
        "reason": reason,
    });
    let _ = run_tool_hooks(
        ctx,
        hooks,
        HookEvent::PermissionDenied,
        tool,
        &payload,
        hook_timeout_ms,
    )
    .await;
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_github_tools_are_actually_registered() {
        // A tool that is written but not registered is invisible to the model
        // and silently absent from the shipped binary. 0.3.4 nearly shipped
        // that way.
        let registry = ToolRegistry::with_builtins();
        let names = registry.names();
        for tool in [
            "github_repo",
            "github_issues",
            "github_comment",
            "github_read_file",
            "github_write_file",
            "github_create_branch",
            "github_open_pr",
        ] {
            assert!(names.iter().any(|n| n == tool), "{tool} is missing from the registry");
        }
    }
    use super::*;
    use crate::test_support::{make_ctx, temp_root, RecordingApprovalSink, StubDelegateSink};
    use serde_json::json;
    use std::collections::HashMap;

    async fn drain(rx: &mut mpsc::Receiver<Event>) -> Vec<Event> {
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        events
    }

    fn count<'a>(events: &'a [Event], pred: impl Fn(&Event) -> bool + Copy) -> usize {
        events.iter().filter(|e| pred(e)).count()
    }

    /// call_id → number of terminal receipts (completed/failed/refused).
    fn terminal_pairs(events: &[Event]) -> HashMap<String, usize> {
        let mut started: HashMap<String, usize> = HashMap::new();
        let mut terminals: HashMap<String, usize> = HashMap::new();
        for event in events {
            match event {
                Event::ToolStarted { receipt } => {
                    started.insert(receipt.call_id.clone(), 1);
                }
                Event::ToolCompleted { call_id, .. }
                | Event::ToolFailed { call_id, .. }
                | Event::ToolRefused { call_id, .. } => {
                    *terminals.entry(call_id.clone()).or_default() += 1;
                }
                _ => {}
            }
        }
        let mut pairs = HashMap::new();
        for call_id in started.keys() {
            pairs.insert(
                call_id.clone(),
                terminals.get(call_id).copied().unwrap_or(0),
            );
        }
        pairs
    }

    #[tokio::test]
    async fn unknown_tool_refused_before_any_receipt() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let registry = ToolRegistry::with_builtins();
        let err = registry
            .dispatch(
                &ctx,
                "no_such_tool",
                json!({}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::ToolRefused { tool, reason } if tool == "no_such_tool" && reason == "unknown tool"),
            "got: {err}"
        );
        assert!(
            drain(&mut rx).await.is_empty(),
            "no receipt may exist for unknown tools"
        );
    }

    #[tokio::test]
    async fn successful_fs_write_pairs_started_with_completed() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let registry = ToolRegistry::with_builtins();
        let out = registry
            .dispatch(
                &ctx,
                "fs_write",
                json!({"path": "notes/x.txt", "content": "hello"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap();
        assert!(out.content.contains("wrote"));
        let events = drain(&mut rx).await;
        assert_eq!(
            count(&events, |e| matches!(e, Event::ToolStarted { .. })),
            1
        );
        assert_eq!(
            count(&events, |e| matches!(e, Event::ToolCompleted { .. })),
            1
        );
        // Redacted args travel on the started receipt.
        if let Some(Event::ToolStarted { receipt }) = events.first() {
            assert_eq!(receipt.tool, "fs_write");
            assert_eq!(receipt.risk, Risk::Medium);
            assert_eq!(receipt.status, ReceiptStatus::Started);
            assert!(receipt.args_json.contains("notes/x.txt"));
        } else {
            panic!("first event must be tool.started");
        }
    }

    #[tokio::test]
    async fn receipt_pairing_invariant_over_success_and_denial() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let registry = ToolRegistry::with_builtins();
        // 1. Successful fs_write.
        registry
            .dispatch(
                &ctx,
                "fs_write",
                json!({"path": "a.txt", "content": "x"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap();
        // 2. Approval-denied shell_run (High risk → Ask path → denied).
        let denying = ToolCtx {
            approval: Arc::new(RecordingApprovalSink::new(false)),
            ..ctx.clone()
        };
        let err = registry
            .dispatch(
                &denying,
                "shell_run",
                json!({"command": "rm -rf made-by-the-turn"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, Error::ToolRefused { reason, .. } if reason == "approval denied"));

        let events = drain(&mut rx).await;
        let pairs = terminal_pairs(&events);
        assert_eq!(pairs.len(), 2, "two started receipts expected");
        for (call_id, terminals) in &pairs {
            assert_eq!(
                *terminals, 1,
                "call {call_id} must have exactly one terminal receipt"
            );
        }
        // The Ask path emitted the approval pair.
        assert_eq!(
            count(&events, |e| matches!(e, Event::ApprovalRequested { .. })),
            1
        );
        assert_eq!(
            count(&events, |e| matches!(
                e,
                Event::ApprovalResolved {
                    approved: false,
                    ..
                }
            )),
            1
        );
        assert_eq!(
            count(&events, |e| matches!(e, Event::ToolRefused { .. })),
            1
        );
    }

    /// The unit tests cover parsing and validation; this covers the wire.
    /// Ignored by default because it needs a real token and the network:
    /// `GITHUB_TOKEN=… cargo test -p astrid-tools -- --ignored live_api`.
    #[tokio::test]
    #[ignore = "hits api.github.com; needs GITHUB_TOKEN"]
    async fn live_api_reads_a_directory_and_a_file() {
        if std::env::var("GITHUB_TOKEN").unwrap_or_default().trim().is_empty() {
            panic!("GITHUB_TOKEN must be set for this test");
        }
        let (ctx, _rx, _root) = make_ctx().await;
        let registry = ToolRegistry::with_builtins();
        let repo = std::env::var("ASTRID_LIVE_REPO")
            .unwrap_or_else(|_| "lewiseinstein15-Tech/astrid".to_string());

        let listing = registry
            .dispatch(
                &ctx,
                "github_read_file",
                json!({"repo": repo, "path": ""}),
                &HookRegistry::default(),
                30_000,
            )
            .await
            .unwrap();
        assert!(listing.content.contains("entries"), "got: {}", listing.content);

        let file = registry
            .dispatch(
                &ctx,
                "github_read_file",
                json!({"repo": repo, "path": "VERSION"}),
                &HookRegistry::default(),
                30_000,
            )
            .await
            .unwrap();
        assert!(file.content.contains("VERSION"), "got: {}", file.content);
        assert!(
            file.content.contains("0.3."),
            "VERSION should carry the release: {}",
            file.content
        );

        // A path that does not exist must say so, not return an empty string.
        let missing = registry
            .dispatch(
                &ctx,
                "github_read_file",
                json!({"repo": repo, "path": "no/such/file.txt"}),
                &HookRegistry::default(),
                30_000,
            )
            .await;
        assert!(missing.is_err(), "a missing file must be an error");
    }

    /// A browser engine that answers from memory. Every call is recorded, so a
    /// test can prove the pipeline reached the engine (or did not).
    struct FakeBrowser {
        clicks: std::sync::Mutex<Vec<(f64, f64)>>,
    }

    impl FakeBrowser {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                clicks: std::sync::Mutex::new(Vec::new()),
            })
        }

        fn page() -> astrid_core::browser::PageSnapshot {
            astrid_core::browser::PageSnapshot {
                url: "https://example.com/".into(),
                title: "Example Domain".into(),
                text: "This domain is for use in examples.".into(),
                elements: 1,
                frame_png: None,
                control_plane: astrid_core::browser::ControlPlane::Cdp,
                settled: true,
                elapsed_ms: 90,
            }
        }
    }

    impl astrid_core::browser::BrowserHost for FakeBrowser {
        fn open(
            &self,
            _r: &astrid_core::browser::OpenRequest,
        ) -> std::result::Result<astrid_core::browser::PageSnapshot, astrid_core::browser::BrowserError>
        {
            Ok(Self::page())
        }
        fn observe(
            &self,
            _s: &str,
        ) -> std::result::Result<astrid_core::browser::PageSnapshot, astrid_core::browser::BrowserError>
        {
            Ok(Self::page())
        }
        fn close(&self, _s: &str) -> std::result::Result<(), astrid_core::browser::BrowserError> {
            Ok(())
        }
        fn evaluate(
            &self,
            _r: &astrid_core::browser::EvalRequest,
        ) -> std::result::Result<astrid_core::browser::EvalOutcome, astrid_core::browser::BrowserError>
        {
            Ok(astrid_core::browser::EvalOutcome {
                value: "[]".into(),
                elapsed_ms: 1,
            })
        }
        fn click(
            &self,
            r: &astrid_core::browser::ClickRequest,
        ) -> std::result::Result<astrid_core::browser::ActOutcome, astrid_core::browser::BrowserError>
        {
            self.clicks.lock().unwrap().push((r.x, r.y));
            Ok(astrid_core::browser::ActOutcome {
                effect: "navigated".into(),
                url: "https://example.com/second".into(),
                title: "Second".into(),
            })
        }
        fn screenshot(
            &self,
            _r: &astrid_core::browser::ShotRequest,
        ) -> std::result::Result<astrid_core::browser::Frame, astrid_core::browser::BrowserError>
        {
            Ok(astrid_core::browser::Frame {
                png: vec![0x89, b'P', b'N', b'G'],
                width: 1,
                height: 1,
            })
        }
        fn probe(
            &self,
        ) -> std::result::Result<astrid_core::browser::CapabilityMatrix, astrid_core::browser::BrowserError>
        {
            Ok(astrid_core::browser::CapabilityMatrix::unavailable("test"))
        }
    }

    #[tokio::test]
    async fn browser_tools_join_the_registry_only_when_an_engine_is_attached() {
        let bare = ToolRegistry::with_builtins_and_browser(None);
        assert_eq!(bare.names().len(), 28, "no host, no browser tools");

        let attached = ToolRegistry::with_builtins_and_browser(Some(FakeBrowser::new()));
        let names = attached.names();
        assert_eq!(names.len(), 33, "28 builtins + 5 browser tools: {names:?}");
        for tool in [
            "browser_open",
            "browser_observe",
            "browser_act",
            "browser_screenshot",
            "browser_close",
        ] {
            assert!(names.contains(&tool.to_string()), "missing {tool}");
        }
        // The risk classes are the contract the gate reads.
        let risk = |n: &str| attached.get(n).expect(n).risk();
        assert_eq!(risk("browser_open"), astrid_core::Risk::External);
        assert_eq!(risk("browser_observe"), astrid_core::Risk::Safe);
        assert_eq!(risk("browser_screenshot"), astrid_core::Risk::Medium);
        assert_eq!(risk("browser_act"), astrid_core::Risk::Write);
        assert_eq!(risk("browser_close"), astrid_core::Risk::Medium);
    }

    #[tokio::test]
    async fn browser_open_through_the_pipeline_answers_with_the_page_and_pairs_receipts() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let registry = ToolRegistry::with_builtins_and_browser(Some(FakeBrowser::new()));
        let out = registry
            .dispatch(
                &ctx,
                "browser_open",
                json!({"url": "https://example.com/"}),
                &HookRegistry::default(),
                5_000,
            )
            .await
            .unwrap();
        assert!(out.content.contains("Example Domain"), "{}", out.content);
        assert!(out.content.contains("This domain is for use"));
        let events = drain(&mut rx).await;
        assert_eq!(count(&events, |e| matches!(e, Event::ToolStarted { .. })), 1);
        assert_eq!(count(&events, |e| matches!(e, Event::ToolCompleted { .. })), 1);
        // Every started receipt got exactly one terminal event.
        assert!(terminal_pairs(&events).values().all(|n| *n == 1));
        if let Some(Event::ToolStarted { receipt }) = events.first() {
            assert_eq!(receipt.tool, "browser_open");
            assert_eq!(receipt.risk, Risk::External);
        } else {
            panic!("first event must be tool.started");
        }
    }

    #[tokio::test]
    async fn browser_act_asks_once_and_only_then_clicks() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let sink = Arc::new(RecordingApprovalSink::new(true));
        let ctx = ToolCtx {
            approval: sink.clone(),
            ..ctx
        };
        let host = FakeBrowser::new();
        let registry = ToolRegistry::with_builtins_and_browser(Some(host.clone()));
        let out = registry
            .dispatch(
                &ctx,
                "browser_act",
                json!({"x": 180.0, "y": 322.0}),
                &HookRegistry::default(),
                5_000,
            )
            .await
            .unwrap();
        assert!(out.content.contains("the page navigated"), "{}", out.content);
        assert_eq!(sink.calls().len(), 1, "a click asks exactly once");
        assert_eq!(host.clicks.lock().unwrap().as_slice(), &[(180.0, 322.0)]);
        let events = drain(&mut rx).await;
        assert_eq!(count(&events, |e| matches!(e, Event::ApprovalRequested { .. })), 1);
        assert_eq!(count(&events, |e| matches!(e, Event::ToolCompleted { .. })), 1);
    }

    #[tokio::test]
    async fn a_denied_browser_act_never_reaches_the_engine() {
        let (ctx, _rx, _root) = make_ctx().await;
        let sink = Arc::new(RecordingApprovalSink::new(false));
        let ctx = ToolCtx {
            approval: sink.clone(),
            ..ctx
        };
        let host = FakeBrowser::new();
        let registry = ToolRegistry::with_builtins_and_browser(Some(host.clone()));
        let err = registry
            .dispatch(
                &ctx,
                "browser_act",
                json!({"x": 1.0, "y": 2.0}),
                &HookRegistry::default(),
                5_000,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::ToolRefused { reason, .. } if reason == "approval denied"),
            "got: {err}"
        );
        assert!(
            host.clicks.lock().unwrap().is_empty(),
            "a denied click must not reach the engine"
        );
    }

    #[tokio::test]
    async fn approval_ask_then_approve_runs_the_tool() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let sink = Arc::new(RecordingApprovalSink::new(true));
        let ctx = ToolCtx {
            approval: sink.clone(),
            ..ctx
        };
        let registry = ToolRegistry::with_builtins();
        let out = registry
            .dispatch(
                &ctx,
                "shell_run",
                json!({"command": "rm -rf ask-approved"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap();
        assert!(out.content.contains("exit"), "got: {}", out.content);
        // The sink saw the redacted-args details for shell_run.
        assert!(sink.calls().iter().any(|(tool, details)| tool == "shell_run"
            && details.contains("rm -rf ask-approved")));
        let events = drain(&mut rx).await;
        // Ordered: started → approval.requested → approval.resolved → completed.
        let kinds: Vec<&str> = events
            .iter()
            .map(|e| match e {
                Event::ToolStarted { .. } => "started",
                Event::ApprovalRequested { .. } => "approval_requested",
                Event::ApprovalResolved { .. } => "approval_resolved",
                Event::ToolCompleted { .. } => "completed",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                "started",
                "approval_requested",
                "approval_resolved",
                "completed"
            ],
            "got: {kinds:?}"
        );
    }

    #[tokio::test]
    async fn an_approved_call_repeats_without_a_second_popup_this_session() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let sink = Arc::new(RecordingApprovalSink::new(true));
        let ctx = ToolCtx {
            approval: sink.clone(),
            ..ctx
        };
        let registry = ToolRegistry::with_builtins();
        // First call asks and is approved.
        registry
            .dispatch(
                &ctx,
                "shell_run",
                json!({"command": "git push origin main"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap();
        // The exact same line again: remembered, no second popup.
        registry
            .dispatch(
                &ctx,
                "shell_run",
                json!({"command": "git   push origin main"}), // extra spaces, same signature
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap();
        // A different dangerous line still asks.
        registry
            .dispatch(
                &ctx,
                "shell_run",
                json!({"command": "rm -rf other-target"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap();
        let events = drain(&mut rx).await;
        assert_eq!(
            count(&events, |e| matches!(e, Event::ApprovalRequested { .. })),
            2,
            "exactly two popups: the first push and the rm"
        );
        assert_eq!(sink.calls().len(), 2, "the third identical call reused the grant");
        assert_eq!(
            count(&events, |e| matches!(e, Event::ToolCompleted { .. })),
            3
        );
    }

    #[tokio::test]
    async fn a_denied_call_is_not_remembered_so_a_retry_re_asks() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let sink = Arc::new(RecordingApprovalSink::new(false));
        let ctx = ToolCtx {
            approval: sink.clone(),
            ..ctx
        };
        let registry = ToolRegistry::with_builtins();
        for _ in 0..2 {
            let err = registry
                .dispatch(
                    &ctx,
                    "shell_run",
                    json!({"command": "rm -rf denied-marker"}),
                    &HookRegistry::default(),
                    1_000,
                )
                .await
                .unwrap_err();
            assert!(matches!(&err, Error::ToolRefused { reason, .. } if reason == "approval denied"));
        }
        let events = drain(&mut rx).await;
        assert_eq!(
            count(&events, |e| matches!(e, Event::ApprovalRequested { .. })),
            2,
            "a denial must not be remembered: both calls ask"
        );
    }

    #[tokio::test]
    async fn readonly_profile_denies_fs_write() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let mut registry = ToolRegistry::with_builtins();
        registry.gate.profile = Profile::ReadOnly;
        let err = registry
            .dispatch(
                &ctx,
                "fs_write",
                json!({"path": "x", "content": "y"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, Error::ToolRefused { reason, .. } if reason.contains("readonly")));
        let events = drain(&mut rx).await;
        assert_eq!(
            count(&events, |e| matches!(e, Event::ToolRefused { .. })),
            1
        );
        assert_eq!(
            count(&events, |e| matches!(e, Event::ToolCompleted { .. })),
            0
        );
    }

    #[tokio::test]
    async fn risk_guard_deny_beats_profile() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let mut registry = ToolRegistry::with_builtins();
        registry.gate.profile = Profile::Full; // full would allow shell_run
        // Phase 5: the hard denies (mkfs / dd if= / sudo / fork bomb) are
        // never approvable, so even Profile::Full cannot get them through —
        // the RiskGuard refuses at step 3 with a labeled reason. Destructive
        // commands that are merely ask-listed (rm -rf inside the sandbox)
        // are covered by the gate tests and the approval-flow tests.
        let err = registry
            .dispatch(
                &ctx,
                "shell_run",
                json!({"command": "mkfs.ext4 /dev/sda1"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("[gate: denied] filesystem reformat"),
            "Profile::Full must not bypass the risk-guard deny, got: {err}"
        );
        let events = drain(&mut rx).await;
        assert_eq!(
            count(&events, |e| matches!(e, Event::ToolRefused { .. })),
            1
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::ApprovalRequested { .. })),
            "a hard deny must never open an approval request"
        );
        // No approval row may appear — the call died at the RiskGuard stage.
        assert_eq!(
            count(&events, |e| matches!(e, Event::ApprovalRequested { .. })),
            0
        );
    }

    #[tokio::test]
    async fn pre_tool_use_hook_block_refuses_and_fires() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let registry = ToolRegistry::with_builtins();
        let hooks = HookRegistry {
            specs: vec![astrid_core::HookSpec {
                event: HookEvent::PreToolUse,
                // Exit-code contract: stdout carries the block reason.
                command: "echo 'writes are off'; exit 2".to_string(),
                matcher: None,
                timeout_ms: Some(5_000),
            }],
        };
        let err = registry
            .dispatch(
                &ctx,
                "fs_write",
                json!({"path": "x", "content": "y"}),
                &hooks,
                5_000,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, Error::HookBlocked(reason) if reason.contains("writes are off")));
        let events = drain(&mut rx).await;
        assert_eq!(
            count(
                &events,
                |e| matches!(e, Event::HookFired { decision, .. } if decision == "block")
            ),
            1
        );
        assert_eq!(
            count(&events, |e| matches!(e, Event::ToolRefused { .. })),
            1
        );
    }

    #[tokio::test]
    async fn post_tool_use_hook_warns_without_blocking() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let registry = ToolRegistry::with_builtins();
        let hooks = HookRegistry {
            specs: vec![
                astrid_core::HookSpec {
                    event: HookEvent::PostToolUse,
                    command: "exit 7".to_string(), // warn, never blocks
                    matcher: None,
                    timeout_ms: Some(5_000),
                },
                astrid_core::HookSpec {
                    event: HookEvent::PostToolUseFailure,
                    command: "true".to_string(),
                    matcher: None,
                    timeout_ms: Some(5_000),
                },
            ],
        };
        let out = registry
            .dispatch(
                &ctx,
                "fs_write",
                json!({"path": "x.txt", "content": "y"}),
                &hooks,
                5_000,
            )
            .await
            .unwrap();
        assert!(out.content.contains("wrote"));
        let events = drain(&mut rx).await;
        assert_eq!(
            count(
                &events,
                |e| matches!(e, Event::HookFired { decision, .. } if decision == "warn")
            ),
            1
        );
        assert_eq!(
            count(&events, |e| matches!(e, Event::ToolCompleted { .. })),
            1
        );
    }

    #[tokio::test]
    async fn tool_failure_emits_failed_receipt_and_propagates() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let registry = ToolRegistry::with_builtins();
        let err = registry
            .dispatch(
                &ctx,
                "fs_read",
                json!({"path": "missing.txt"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Io(_)));
        let events = drain(&mut rx).await;
        assert_eq!(
            count(&events, |e| matches!(e, Event::ToolStarted { .. })),
            1
        );
        assert_eq!(count(&events, |e| matches!(e, Event::ToolFailed { .. })), 1);
    }

    #[tokio::test]
    async fn registry_exposes_names_definitions_and_redaction() {
        let registry = ToolRegistry::with_builtins();
        let names = registry.names();
        assert_eq!(names.len(), 28, "28 builtins registered: {names:?}");
        for expected in [
            "fs_read",
            "fs_write",
            "fs_edit",
            "fs_ls",
            "fs_grep",
            "shell_run",
            "mem_remember",
            "mem_recall",
            "mem_forget",
            "skills_list",
            "skills_load",
            "github_pr_view",
            "github_pr_files",
            "github_pr_review",
            "github_pr_update",
            "github_pr_merge",
            "web_fetch",
            "agent_delegate",
            "capability_report",
        ] {
            assert!(names.iter().any(|n| n == expected), "missing {expected}");
            let tool = registry.get(expected).expect("get returns the tool");
            assert_eq!(tool.name(), expected);
        }
        assert!(registry.get("definitely-not-a-tool").is_none());

        let defs = registry.definitions();
        assert_eq!(defs.len(), 28);
        for def in &defs {
            assert!(def.description.len() > 10, "{def:?}");
            assert_eq!(def.parameters_json_schema["type"], "object");
        }
    }

    #[tokio::test]
    async fn risky_args_are_redacted_on_receipts() {
        let (ctx, mut rx, _root) = make_ctx().await;
        let registry = ToolRegistry::with_builtins();
        // auto profile + Medium tool → runs; api_key field must be redacted.
        registry
            .dispatch(
                &ctx,
                "fs_write",
                json!({"path": "a.txt", "content": "x", "api_key": "sk-super-secret"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap();
        let events = drain(&mut rx).await;
        let started = events
            .iter()
            .find_map(|e| match e {
                Event::ToolStarted { receipt } => Some(receipt.clone()),
                _ => None,
            })
            .unwrap();
        assert!(
            started.args_json.contains("[REDACTED]"),
            "got: {}",
            started.args_json
        );
        assert!(!started.args_json.contains("sk-super-secret"));
        std::fs::remove_dir_all(_root).ok();
    }

    #[tokio::test]
    async fn delegate_and_report_flow_through_ctx() {
        let (ctx, _rx, _root) = make_ctx().await;
        let registry = ToolRegistry::with_builtins();

        let out = registry
            .dispatch(
                &ctx,
                "agent_delegate",
                json!({"agent_id": "scribe-01", "task": "summarize"}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap();
        assert_eq!(out.content, "delegated task completed");

        let report = registry
            .dispatch(
                &ctx,
                "capability_report",
                json!({}),
                &HookRegistry::default(),
                1_000,
            )
            .await
            .unwrap();
        assert!(
            report.content.contains("Tools (28)"),
            "got: {}",
            report.content
        );
        assert!(report.content.contains("test provider (mock"));
        assert!(report.content.contains("Staff agents: 12"));
        let _ = StubDelegateSink::new(""); // silence unused-import lint if any
        std::fs::remove_dir_all(_root).ok();
    }

    #[test]
    fn temp_roots_are_unique() {
        let a = temp_root("u1");
        let b = temp_root("u2");
        assert_ne!(a, b);
        std::fs::remove_dir_all(a).ok();
        std::fs::remove_dir_all(b).ok();
    }
}
