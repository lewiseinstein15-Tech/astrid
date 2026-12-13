//! The session: composition root for one running Astrid. Owns the turn loop,
//! the approval and delegation flows, and the slash commands.

use crate::eventlog::EventPump;
use astrid_core::{
    capability_reply, classify, identity_reply, new_id, now_iso, run_hook, SmallTalkFacts,
    SmallTalkPicker,
    AgentBackend, Event, HookDecision, HookEvent, HookRegistry, Intent, NarrationKind, Profile,
    TurnOutcome,
};
use astrid_mcp::McpClient;
use astrid_memory::MemoryKernel;
use astrid_providers::{
    parse_hermes_tool_calls, parse_text_tool_call, ChatMessage, ChatRequest, LadderStream,
    ProviderLadder, Role,
    RungProtocol, StreamItem, ToolCall, ToolSpec,
};
use astrid_tools::{ApprovalSink, DelegateSink, PluginTool, Tool, ToolCtx, ToolOutput, ToolRegistry};
use astrid_core::approvals::ApprovalBridge;
use astrid_workforce::{Roster, SkillIndex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use tokio::sync::{broadcast, mpsc, oneshot};

pub struct TurnReport {
    pub turn_id: String,
    pub outcome: TurnOutcome,
    pub answer: Option<String>,
    pub provider: String,
    pub ladder_slid: usize,
    pub model_calls: usize,
    /// Why the answer came from a non-first ladder rung (rung errors and
    /// skips, verbatim). `None` when the first rung served. The UI shows
    /// this honestly instead of hiding the slide.
    pub fallback_reason: Option<String>,
    /// Build 2 (radar §26 usage telemetry): what the winning rung reported
    /// for the whole turn, when it reports usage at all.
    pub usage: Option<astrid_providers::Usage>,
    /// Build 2 (decisions A.20 gap): time to the first token of the winning
    /// model call — the observability metric the ladder already touches.
    pub ttft_ms: Option<u64>,
}

fn outcome_name(outcome: &TurnOutcome) -> String {
    match outcome {
        TurnOutcome::Completed => "completed".into(),
        TurnOutcome::CompletedFastPath => "completed_fast_path".into(),
        TurnOutcome::Cancelled => "cancelled".into(),
        TurnOutcome::Failed(r) => format!("failed: {r}"),
        TurnOutcome::Unverified => "unverified".into(),
    }
}

/// Headless approval policy (TUI mode uses the live bridge instead).
#[derive(Clone, Copy)]
pub enum HeadlessApproval {
    Deny,
    Approve,
}

pub struct Session {
    pub cfg: astrid_core::AstridConfig,
    pub session_id: String,
    pub memory: Arc<MemoryKernel>,
    pub skills: Arc<SkillIndex>,
    pub roster: Roster,
    pub registry: Arc<ToolRegistry>,
    pub hooks: Arc<HookRegistry>,
    pub ladder: Arc<ProviderLadder>,
    pub provider_desc: String,
    /// OpenHands backend: owns the loop, tools, skills, MCP and plugins.
    pub openhands: Option<tokio::sync::Mutex<astrid_openhands::OpenHandsClient>>,
    pub openhands_workspace: std::path::PathBuf,
    /// Live MCP server clients (kept alive for the session; adapters hold Arcs).
    pub mcp_clients: Vec<Arc<McpClient>>,
    /// One line per MCP server: connection outcome, shown by /mcp and the TUI.
    pub mcp_report: Vec<String>,
    /// Plugin tool names loaded from `plugins/*/plugin.toml`.
    pub plugin_names: Vec<String>,
    /// Plugin manifests that failed to load — visible, never silent.
    pub plugin_problems: Vec<String>,
    /// Live approval bridge (TUI mode answers y/n; headless modes ignore it).
    pub approval_bridge: Arc<ApprovalBridge>,
    /// #5: the deterministic small-talk pool, rotating so consecutive
    /// greetings never repeat.
    small_talk: SmallTalkPicker,
    /// #2: this session's (input, answer) pairs, capped, used to auto-
    /// synthesize a conversation digest page into memory at session end.
    turns_log: Mutex<Vec<(String, String)>>,
    events: mpsc::Sender<Event>,
    /// 0.1.6.2: the pump's broadcast sender — surfaces subscribe for their
    /// own live cursor (tokio 1.54 Receivers are not Clone; subscribe() is
    /// the only cursor source).
    stream_btx: broadcast::Sender<Event>,
    approval_flow: Arc<dyn ApprovalSink>,
    delegate: RwLock<Option<Arc<dyn DelegateSink>>>,
    pub cancel: Arc<AtomicBool>,
    confinement_root: std::path::PathBuf,
}

impl Session {
    /// Build and wire a session. Returns the session and a broadcast receiver
    /// that already carries `session.started`.
    pub async fn new(
        cfg: astrid_core::AstridConfig,
        confinement_root: std::path::PathBuf,
        headless: Option<HeadlessApproval>,
    ) -> astrid_core::Result<(Arc<Self>, broadcast::Receiver<Event>)> {
        Self::new_with_browser(cfg, confinement_root, headless, None).await
    }

    /// Build a session whose tool registry includes the browser group when an
    /// engine is attached. Without a host the five `browser_*` tools are not
    /// registered at all: a capability that cannot be served must not appear
    /// in the tool list (docs/browser-sandbox/ARCHITECTURE.md §9, P1).
    pub async fn new_with_browser(
        cfg: astrid_core::AstridConfig,
        confinement_root: std::path::PathBuf,
        headless: Option<HeadlessApproval>,
        browser: Option<Arc<dyn astrid_core::browser::BrowserHost>>,
    ) -> astrid_core::Result<(Arc<Self>, broadcast::Receiver<Event>)> {
        let data_dir = cfg.effective_data_dir();
        std::fs::create_dir_all(&data_dir)?;
        let session_id = new_id("sess");

        let memory = Arc::new(MemoryKernel::open(&data_dir.join("memory"))?);
        let skills = if cfg.agent.backend == AgentBackend::Openhands {
            // OpenHands owns skills; do not scan Astrid's project skill dir.
            Arc::new(SkillIndex::load(None)?)
        } else {
            Arc::new(SkillIndex::load(Some(&data_dir.join("skills")))?)
        };
        let roster = Roster::bundled();
        let hooks = Arc::new(HookRegistry::load(&data_dir)?);

        let mut registry = Arc::new(ToolRegistry::with_builtins_and_browser(browser));
        // Safety: single-threaded construction before the registry is shared.
        let reg_mut = Arc::get_mut(&mut registry)
            .expect("registry not yet shared");
        reg_mut.gate = astrid_tools::PermissionGate { profile: cfg.permissions };

        // OpenHands owns the agentic layer: its tools, skills, MCP servers and
        // plugins replace the local registry wiring below.
        let openhands_mode = cfg.agent.backend == AgentBackend::Openhands;
        let openhands_workspace = cfg
            .openhands
            .workspace
            .clone()
            .unwrap_or_else(|| confinement_root.clone());

        // ---- plugins: manifest tools wired into the same registry ----
        let mut plugin_names = Vec::new();
        let mut plugin_problems = Vec::new();
        if cfg.plugins.enabled && !openhands_mode {
            let (plugin_tools, problems) = PluginTool::scan(&data_dir);
            for tool in plugin_tools {
                plugin_names.push(tool.name().to_string());
                reg_mut.register(Arc::new(tool));
            }
            plugin_problems = problems;
        }

        // ---- MCP servers: spawn, handshake, adapt tools into the registry ----
        let mut mcp_clients = Vec::new();
        let mut mcp_report = Vec::new();
        if openhands_mode {
            mcp_report.push("OpenHands (agent.mcp_config)".to_string());
        } else if cfg.mcp.enabled {
            for server_cfg in &cfg.mcp.servers {
                let name = &server_cfg.name;
                if !server_cfg.enabled {
                    mcp_report.push(format!("{name}: disabled in config"));
                    continue;
                }
                match astrid_mcp::connect_and_adapt(server_cfg, cfg.mcp.timeout_ms).await {
                    Ok((client, adapters)) => {
                        let count = adapters.len();
                        for adapter in adapters {
                            if reg_mut.get(adapter.name()).is_some() {
                                mcp_report.push(format!(
                                    "{name}: tool {} skipped (name collision)",
                                    adapter.name()
                                ));
                                continue;
                            }
                            reg_mut.register(Arc::new(adapter));
                        }
                        let info = client.server_info();
                        let server_name = info
                            .get("name")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or(name);
                        let version = info
                            .get("version")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("?");
                        mcp_report.push(format!(
                            "{name}: ✓ {server_name} v{version} · {count} tools"
                        ));
                        mcp_clients.push(client);
                    }
                    Err(e) => {
                        tracing::warn!(server = %name, error = %e, "mcp server failed to connect");
                        mcp_report.push(format!("{name}: ✗ {e}"));
                    }
                }
            }
        }

        let ladder = Arc::new(ProviderLadder::from_config(&cfg.providers));
        let provider_desc = if openhands_mode {
            format!("openhands @ {}", cfg.openhands.base_url)
        } else {
            ladder
                .rung_summary()
                .first()
                .cloned()
                .unwrap_or_else(|| "offline".to_string())
        };
        let openhands = if openhands_mode {
            Some(tokio::sync::Mutex::new(
                astrid_openhands::OpenHandsClient::new(cfg.openhands.clone())?,
            ))
        } else {
            None
        };

        let session_started = Event::SessionStarted {
            session_id: session_id.clone(),
            config_fingerprint: format!(
                "backend={} profile={} providers={} mcp={} plugins={}",
                if openhands_mode { "openhands" } else { "native" },
                cfg.permissions.as_str(),
                cfg.providers.ladder.join(","),
                mcp_clients.len(),
                plugin_names.len(),
            ),
        };
        let (pump, rx) = EventPump::start(data_dir.join("events.jsonl"), session_started);

        let bridge = ApprovalBridge::new();
        let session = Arc::new(Self {
            cfg: cfg.clone(),
            session_id: session_id.clone(),
            memory: memory.clone(),
            skills: skills.clone(),
            roster,
            registry,
            hooks,
            ladder,
            provider_desc,
            openhands,
            openhands_workspace,
            mcp_clients,
            mcp_report,
            plugin_names,
            plugin_problems,
            approval_bridge: bridge.clone(),
            small_talk: SmallTalkPicker::new(),
            turns_log: Mutex::new(Vec::new()),
            events: pump.tx.clone(),
            stream_btx: pump.btx.clone(),
            approval_flow: match headless {
                Some(HeadlessApproval::Deny) => Arc::new(DenyApproval) as Arc<dyn ApprovalSink>,
                Some(HeadlessApproval::Approve) => {
                    Arc::new(AlwaysApprove) as Arc<dyn ApprovalSink>
                }
                None => {
                    Arc::new(BridgeApproval { bridge: bridge.clone() }) as Arc<dyn ApprovalSink>
                }
            },
            delegate: RwLock::new(None),
            cancel: Arc::new(AtomicBool::new(false)),
            confinement_root,
        });

        let flow = Arc::new(DelegateFlow {
            session: Arc::downgrade(&session),
        });
        *session.delegate.write().expect("delegate lock") = Some(flow as Arc<dyn DelegateSink>);

        // SessionStart hooks run once the whole graph is wired; a Block
        // aborts the session instead of pretending it started cleanly.
        let start_payload = serde_json::json!({
            "session_id": session.session_id,
            "data_dir": data_dir.display().to_string(),
            "profile": cfg.permissions.as_str(),
            "provider": session.provider_desc,
            "tools": session.registry.names(),
        });
        if let Some(reason) = session
            .run_event_hooks(HookEvent::SessionStart, &start_payload)
            .await
        {
            return Err(astrid_core::Error::HookBlocked(reason));
        }

        Ok((session, rx))
    }

    pub async fn emit(&self, ev: Event) {
        let _ = self.events.send(ev).await;
    }

    /// 0.1.6.2: a fresh broadcast cursor for a live-stream surface (the
    /// Android stream pump). Events replay from subscribe time only.
    pub fn subscribe_stream(&self) -> broadcast::Receiver<Event> {
        self.stream_btx.subscribe()
    }

    /// End the session: synthesizes the conversation digest into memory
    /// (#2), fires the `session_end` hook, then emits `session.ended`; the
    /// pump stops once all senders drop.
    pub async fn end(&self) {
        self.auto_synthesize_conversation().await;
        let payload = serde_json::json!({ "session_id": self.session_id });
        let _ = self.run_event_hooks(HookEvent::SessionEnd, &payload).await;
        self.emit(Event::SessionEnded {
            session_id: self.session_id.clone(),
        })
        .await;
    }

    /// #2: at session end, the conversation itself becomes memory — a
    /// digest page written through the `synthesize` verb (summaries/), the
    /// session id in `sources:` and in the body, so later questions like
    /// "what did we talk about yesterday" resolve via `recall`. Never
    /// deletes or rewrites anything: forget still tombstones, history stays.
    async fn auto_synthesize_conversation(&self) {
        let turns = self
            .turns_log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if turns.is_empty() {
            return;
        }
        let headline = turns
            .first()
            .map(|(input, _)| input.clone())
            .unwrap_or_default();
        let mut body = String::new();
        if !headline.trim().is_empty() {
            body.push_str(&format!("{}\n\n", headline));
        }
        for (input, answer) in &turns {
            body.push_str(&format!("- user: {}\n", input));
            body.push_str(&format!("- {}: {}\n", self.cfg.agent_name, answer));
        }
        body.push_str(&format!(
            "session_id: {} · date: {} · turns: {}\n",
            self.session_id,
            now_iso(),
            turns.len()
        ));
        // The headline rides in the TITLE (not just the body): recall
        // renders hit titles, so a later "what did we talk about" sees the
        // subject without opening the page.
        let title_head: String = headline.chars().take(60).collect();
        let topic = format!("conversation digest: {title_head}");
        match self
            .memory
            .synthesize(&topic, std::slice::from_ref(&self.session_id), &body)
        {
            Ok(page_id) => {
                self.emit(Event::NarrationLine {
                    turn_id: self.session_id.clone(),
                    kind: NarrationKind::Progress,
                    text: format!(
                        "memory: synthesized conversation digest {page_id} from {} turns",
                        turns.len()
                    ),
                })
                .await;
            }
            Err(e) => {
                tracing::warn!("conversation digest synthesis failed: {e}");
            }
        }
    }

    /// Run one user input through the turn pipeline. The (input, answer)
    /// pair is appended to the session transcript (#2) so the end-of-session
    /// synthesis has the raw material, whatever lane answered.
    pub async fn turn(&self, input: &str) -> astrid_core::Result<TurnReport> {
        let report = self.turn_inner(input).await?;
        if let Some(answer) = report.answer.as_ref() {
            if !answer.trim().is_empty() && !input.trim().is_empty() {
                let mut log = self.turns_log.lock().unwrap_or_else(|e| e.into_inner());
                const CAP_CHARS: usize = 400;
                let clip = |t: &str| -> String {
                    t.chars().take(CAP_CHARS).collect::<String>()
                };
                log.push((clip(input), clip(answer)));
                let len = log.len();
                if len > 40 {
                    log.drain(0..len - 40);
                }
            }
        }
        Ok(report)
    }

    async fn turn_inner(&self, input: &str) -> astrid_core::Result<TurnReport> {
        let turn_id = new_id("turn");
        let preview: String = input.chars().take(120).collect();
        self.emit(Event::TurnStarted {
            turn_id: turn_id.clone(),
            input_preview: preview.clone(),
        })
        .await;
        self.cancel.store(false, Ordering::SeqCst);

        // UserPromptSubmit hooks can block the turn before any work happens.
        let submit_payload = serde_json::json!({
            "session_id": self.session_id,
            "turn_id": turn_id,
            "prompt": input,
        });
        if let Some(reason) = self
            .run_event_hooks(HookEvent::UserPromptSubmit, &submit_payload)
            .await
        {
            self.narrate(
                &turn_id,
                NarrationKind::Decision,
                format!("blocked by user_prompt_submit hook: {reason}"),
            )
            .await;
            let report = self
                .close_turn(
                    &turn_id,
                    TurnOutcome::Failed(reason.clone()),
                    Some(format!("blocked by hook: {reason}")),
                    0,
                )
                .await;
            self.fire_turn_completed_hook(&report).await;
            return Ok(report);
        }

        let report = if let Some(reply) = self.slash_command(input, &turn_id).await {
            self.close_turn(&turn_id, TurnOutcome::CompletedFastPath, Some(reply), 0)
                .await
        } else if self.openhands.is_some() {
            self.openhands_turn(input, &turn_id).await?
        } else {
            match classify(input) {
                Intent::SmallTalk => {
                    // #5: greetings vary. When a real rung can serve, one
                    // budgeted model call answers with the model's own
                    // voice; offline (or a slow/failed call) falls back to the
                    // deterministic pool. Both paths report honestly.
                    let (reply, model_calls, provider, slid) = self.small_talk_turn(input).await;
                    self.stream_paced(&turn_id, &reply).await;
                    self.close_turn_with_provider(
                        &turn_id,
                        TurnOutcome::CompletedFastPath,
                        Some(reply),
                        model_calls,
                        provider,
                        slid,
                    )
                    .await
                }
                Intent::CapabilityQuestion => {
                    let reply = self.capability_answer();
                    self.stream_paced(&turn_id, &reply).await;
                    self.close_turn(&turn_id, TurnOutcome::CompletedFastPath, Some(reply), 0)
                        .await
                }
                Intent::Identity => {
                    // Identity costs zero model calls: the agent says who it is
                    // from live state, never by "thinking".
                    let reply = identity_reply(&self.cfg.agent_name, &self.provider_desc);
                    self.narrate(&turn_id, NarrationKind::Ack, "identity question — answering from live state")
                        .await;
                    self.stream_paced(&turn_id, &reply).await;
                    self.close_turn(&turn_id, TurnOutcome::CompletedFastPath, Some(reply), 0)
                        .await
                }
                Intent::Task => self.agent_turn(input, &turn_id).await?,
            }
        };
        self.fire_turn_completed_hook(&report).await;
        Ok(report)
    }

    /// Fire every hook registered for a lifecycle event (matcher ignored) and
    /// return the first Block reason. Each decision is a `hook.fired` receipt.
    async fn run_event_hooks(
        &self,
        event: HookEvent,
        payload: &serde_json::Value,
    ) -> Option<String> {
        let mut block = None;
        for mut spec in self.hooks.specs_for_event(&event) {
            if spec.timeout_ms.is_none() {
                spec.timeout_ms = Some(self.cfg.hooks.timeout_ms);
            }
            let decision = run_hook(&spec, payload, Some(&self.session_id)).await;
            let label = match &decision {
                HookDecision::Allow => "allow",
                HookDecision::Block { .. } => "block",
                HookDecision::Warn { .. } => "warn",
                HookDecision::FailOpen { .. } => "fail-open",
            };
            self.emit(Event::HookFired {
                event: event.as_str().to_string(),
                script: spec.command.clone(),
                decision: label.to_string(),
            })
            .await;
            if block.is_none() {
                if let HookDecision::Block { reason } = decision {
                    block = Some(reason);
                }
            }
        }
        block
    }

    async fn fire_turn_completed_hook(&self, report: &TurnReport) {
        let payload = serde_json::json!({
            "session_id": self.session_id,
            "turn_id": report.turn_id,
            "outcome": outcome_name(&report.outcome),
            "provider": report.provider,
            "ladder_slid": report.ladder_slid,
            "model_calls": report.model_calls,
            "answer_preview": report
                .answer
                .as_deref()
                .map(|a| a.chars().take(200).collect::<String>()),
        });
        let _ = self.run_event_hooks(HookEvent::TurnCompleted, &payload).await;
    }

    /// Word-boundary paced streaming: emit the text as MessageDelta chunks so
    /// the TUI visibly types it out. Bounded: a long answer never stalls the
    /// turn loop (cap on chunk count), and cancel stops the reveal.
    async fn stream_paced(&self, turn_id: &str, text: &str) {
        const CHUNK_MIN_CHARS: usize = 18;
        const PACE_MS: u64 = 14;
        const MAX_CHUNKS: usize = 150;
        let mut buf = String::new();
        let mut chunks = 0usize;
        for ch in text.chars() {
            buf.push(ch);
            let long_enough = buf.chars().count() >= CHUNK_MIN_CHARS;
            if long_enough && (ch == ' ' || ch == '\n') {
                self.emit(Event::MessageDelta {
                    turn_id: turn_id.to_string(),
                    text: buf.clone(),
                })
                .await;
                buf.clear();
                chunks += 1;
                if chunks >= MAX_CHUNKS {
                    continue; // drain the rest without pacing
                }
                tokio::time::sleep(std::time::Duration::from_millis(PACE_MS)).await;
                if self.cancel.load(Ordering::SeqCst) {
                    return;
                }
            }
        }
        if !buf.is_empty() {
            self.emit(Event::MessageDelta {
                turn_id: turn_id.to_string(),
                text: buf,
            })
            .await;
        }
    }

    async fn narrate(&self, turn_id: &str, kind: NarrationKind, text: impl Into<String>) {
        self.emit(Event::NarrationLine {
            turn_id: turn_id.to_string(),
            kind,
            text: text.into(),
        })
        .await;
    }

    /// One turn through the OpenHands agent server. The server owns the loop,
    /// tools, skills, MCP servers and plugins; we only forward the message and
    /// map its event log onto Astrid's events.
    async fn openhands_turn(
        &self,
        input: &str,
        turn_id: &str,
    ) -> astrid_core::Result<TurnReport> {
        let client = self
            .openhands
            .as_ref()
            .expect("openhands_turn called without a backend");
        let mut guard = client.lock().await;
        // #7: the server's action confirmations surface through Astrid's
        // approval UI — the same sink the registry uses, so the TUI row and
        // the Android popup answer OpenHands confirmations too, and the
        // decision flows back to the server.
        let sink = self.approval_flow.clone();
        let approvals: astrid_openhands::ConfirmationHook = std::sync::Arc::new(
            move |tool: &str, details: &str| {
                let sink = sink.clone();
                let tool = tool.to_string();
                let details = details.to_string();
                Box::pin(async move {
                    sink.request(&tool, &details).await
                })
            },
        );
        let result = guard
            .run_turn(
                input,
                turn_id,
                &self.openhands_workspace,
                &self.events,
                &self.cancel,
                Some(approvals),
            )
            .await;
        drop(guard);

        let (outcome, answer, model_calls) = match result {
            Ok(turn) if turn.cancelled => {
                (TurnOutcome::Cancelled, turn.answer, turn.model_calls)
            }
            Ok(turn) => match turn.error {
                Some(error) => (TurnOutcome::Failed(error), turn.answer, turn.model_calls),
                None => (TurnOutcome::Completed, turn.answer, turn.model_calls),
            },
            Err(error) => (TurnOutcome::Failed(error.to_string()), None, 0),
        };
        let provider = "openhands".to_string();
        self.emit(Event::TurnCompleted {
            turn_id: turn_id.to_string(),
            outcome: outcome.clone(),
            provider: provider.clone(),
            ladder_slid: 0,
            model_calls,
        })
        .await;
        Ok(TurnReport {
            turn_id: turn_id.to_string(),
            outcome,
            answer,
            provider,
            ladder_slid: 0,
            model_calls,
            fallback_reason: None,
            usage: None,
            ttft_ms: None,
        })
    }

    /// The small-talk lane. Returns `(reply, model_calls, provider, slid)` —
    /// the facts make the deterministic pool feel alive, and the model call
    /// (when a real rung serves) is budget-capped so a cold provider can
    /// never make "hi" take seconds: the pool answers instead.
    async fn small_talk_turn(&self, input: &str) -> (String, usize, String, usize) {
        if self.ladder.has_serving_rung() {
            const SMALL_TALK_BUDGET_MS: u64 = 2_500;
            // 192 tokens: reasoning-style models spend part of the budget
            // thinking before the one-sentence answer (64 proved too tight
            // for kilo-auto, which returned finish_reason=length with no
            // content — the pool then answered, correctly).
            let req = ChatRequest {
                system: format!(
                    "You are {}, a local Rust agent OS. Reply to small talk in ONE short \
                     sentence (under 25 words) — warm, varied, plain text, no questions back \
                     unless natural, no JSON, no tool calls.",
                    self.cfg.agent_name
                ),
                messages: vec![ChatMessage::user(input.to_string())],
                tools: Vec::new(),
                temperature: 0.9,
                max_tokens: Some(192),
            };
            match tokio::time::timeout(
                std::time::Duration::from_millis(SMALL_TALK_BUDGET_MS),
                self.ladder.chat(&req),
            )
            .await
            {
                Ok(Ok(out)) if out.provider_id != "offline" => {
                    if let Some(content) = out
                        .response
                        .content
                        .as_ref()
                        .map(|c| c.trim().to_string())
                        .filter(|c| !c.is_empty())
                    {
                        return (content, out.model_calls, out.provider_id, out.ladder_slid);
                    }
                }
                _ => {
                    // Budget blown or every rung failed: the pool answers.
                }
            }
        }
        let facts = SmallTalkFacts {
            agent_name: &self.cfg.agent_name,
            provider_desc: &self.provider_desc,
            memory_pages: self.memory.page_count(),
            hour: Some(chrono::Local::now().format("%H").to_string().parse().unwrap_or(12)),
        };
        (
            self.small_talk.reply(input, &facts),
            0,
            "local (no model)".to_string(),
            0,
        )
    }

    /// [`close_turn`] with an honest provider identity — used by the
    /// small-talk lane when a real rung served the reply: the receipt must
    /// name the rung that answered and count the model call.
    async fn close_turn_with_provider(
        &self,
        turn_id: &str,
        outcome: TurnOutcome,
        answer: Option<String>,
        model_calls: usize,
        provider: String,
        ladder_slid: usize,
    ) -> TurnReport {
        self.emit(Event::TurnCompleted {
            turn_id: turn_id.to_string(),
            outcome: outcome.clone(),
            provider: provider.clone(),
            ladder_slid,
            model_calls,
        })
        .await;
        TurnReport {
            turn_id: turn_id.to_string(),
            outcome,
            answer,
            provider,
            ladder_slid,
            model_calls,
            fallback_reason: None,
            usage: None,
            ttft_ms: None,
        }
    }

    async fn close_turn(
        &self,
        turn_id: &str,
        outcome: TurnOutcome,
        answer: Option<String>,
        model_calls: usize,
    ) -> TurnReport {
        // Fast-path lanes (small talk, capability, identity, slash commands)
        // never call a model — the receipt says so instead of borrowing the
        // ladder's provider description.
        let provider = "local (no model)".to_string();
        self.emit(Event::TurnCompleted {
            turn_id: turn_id.to_string(),
            outcome: outcome.clone(),
            provider: provider.clone(),
            ladder_slid: 0,
            model_calls,
        })
        .await;
        TurnReport {
            turn_id: turn_id.to_string(),
            outcome,
            answer,
            provider,
            ladder_slid: 0,
            model_calls,
            fallback_reason: None,
            usage: None,
            ttft_ms: None,
        }
    }

    fn capability_answer(&self) -> String {
        let tools = self.registry.names();
        let skills: Vec<String> = self.skills.list().into_iter().map(|s| s.name).collect();
        capability_reply(
            &tools,
            &skills,
            self.roster.agents().len(),
            &self.provider_desc,
            self.memory.page_count(),
        )
    }

    // ---- slash commands -------------------------------------------------

    async fn slash_command(&self, input: &str, turn_id: &str) -> Option<String> {
        let cmd = input.trim();
        let text = match cmd {
            "/help" => Some(
                "commands: /tools, /skills, /memory, /providers, /mcp, /plugins, /hooks, \
                 /theme <name>, /clear (tui), /quit — anything else goes to the agent"
                    .to_string(),
            ),
            "/tools" => Some(if self.openhands.is_some() {
                format!(
                    "tools: managed by OpenHands ({})",
                    self.cfg.openhands.tools.join(", ")
                )
            } else {
                format!("tools: {}", self.registry.names().join(", "))
            }),
            "/skills" => Some(if self.openhands.is_some() {
                "skills: managed by OpenHands (agent_context.skills + ~/.openhands/skills)"
                    .to_string()
            } else {
                format!(
                    "skills: {}",
                    self.skills
                        .list()
                        .into_iter()
                        .map(|s| s.name)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }),
            "/memory" => Some(format!(
                "memory: {} pages (five-verb protocol v1: recall, remember, entity, synthesize, forget)",
                self.memory.page_count()
            )),
            "/providers" => Some(if self.openhands.is_some() {
                format!("provider: openhands @ {}", self.cfg.openhands.base_url)
            } else {
                format!("ladder: {}", self.ladder.rung_summary().join(" | "))
            }),
            "/mcp" => Some(if self.openhands.is_some() {
                format!("mcp: {}", self.mcp_report.join(" | "))
            } else if self.mcp_report.is_empty() {
                "mcp: no servers configured ([mcp.servers] in .astrid/config.toml)".to_string()
            } else {
                format!(
                    "mcp: {} client(s) live — {}",
                    self.mcp_clients.len(),
                    self.mcp_report.join(" | ")
                )
            }),
            "/plugins" => {
                if self.openhands.is_some() {
                    Some("plugins: managed by OpenHands (conversation `plugins`)".to_string())
                } else {
                    let mut out = if self.plugin_names.is_empty() {
                        "plugins: none loaded (plugins/<name>/plugin.toml)".to_string()
                    } else {
                        format!("plugins: {}", self.plugin_names.join(", "))
                    };
                    for p in &self.plugin_problems {
                        out.push_str(&format!(" | plugin problem: {p}"));
                    }
                    Some(out)
                }
            }
            "/hooks" => Some(if self.hooks.is_empty() {
                "hooks: none registered (.astrid/hooks.toml)".to_string()
            } else {
                format!("hooks: {} registered", self.hooks.specs.len())
            }),
            _ => None,
        };
        if let Some(t) = text {
            self.emit(Event::NarrationLine {
                turn_id: turn_id.to_string(),
                kind: NarrationKind::Finding,
                text: t.clone(),
            })
            .await;
            if cmd == "/quit" {
                self.end().await;
            }
            return Some(t);
        }
        None
    }

    // ---- the agent turn loop --------------------------------------------

    async fn agent_turn(&self, input: &str, turn_id: &str) -> astrid_core::Result<TurnReport> {
        let max_steps = self.cfg.max_turn_steps;
        let mut model_calls = 0usize;
        let mut tools_used = 0usize;
        // Build 2: the winning call's time-to-first-token and usage. Reset
        // per model call; the last call's values are what the receipt keeps.
        let mut ttft_ms: Option<u64> = None;
        let mut usage: Option<astrid_providers::Usage> = None;
        let mut streamed_deltas;
        let mut answer: Option<String> = None;
        let mut provider_seen: Option<String> = None;
        let mut ladder_slid = 0usize;
        let mut fallback_reason: Option<String> = None;
        let mut outcome = TurnOutcome::Unverified;

        let mut messages = vec![ChatMessage::user(input.to_string())];
        let tool_specs = self.tool_specs();

        // #2: the memory recall that feeds the system prompt is RECEIPTED —
        // the transcript shows the recall happened, not silently injected.
        let memory_hits = self.memory.recall(input, 5).unwrap_or_default();
        if !memory_hits.is_empty() {
            let digest_hits = memory_hits
                .iter()
                .filter(|h| h.title.contains("conversation digest"))
                .count();
            let digest_note = if digest_hits > 0 {
                format!(
                    " ({} from earlier conversations)",
                    digest_hits
                )
            } else {
                String::new()
            };
            self.narrate(
                turn_id,
                NarrationKind::Progress,
                format!(
                    "memory recall: {} page(s) hit{digest_note} — injected into the prompt",
                    memory_hits.len()
                ),
            )
            .await;
        }

        self.narrate(
            turn_id,
            NarrationKind::Ack,
            format!("taking the task ({max_steps}-step budget)"),
        )
        .await;

        for step in 0..max_steps {
            if self.cancel.load(Ordering::SeqCst) {
                outcome = TurnOutcome::Cancelled;
                break;
            }
            // The flag describes THIS call: a later step served by a
            // non-streaming rung must still emit its final answer.
            streamed_deltas = false;
            if step > 0 {
                let observations = messages.iter().filter(|m| m.role == Role::Tool).count();
                self.narrate(
                    turn_id,
                    NarrationKind::Progress,
                    format!(
                        "step {}/{max_steps} — reasoning over {observations} tool result(s)",
                        step + 1
                    ),
                )
                .await;
            }

            let req = ChatRequest {
                system: self.system_prompt(&memory_hits),
                messages: messages.clone(),
                tools: tool_specs.clone(),
                temperature: 0.2,
                max_tokens: Some(2048),
            };
            let LadderStream {
                mut rx,
                provider_id,
                ladder_slid: slid,
                attempts,
                protocol,
                ttft_ms: call_ttft_ms,
                ..
            } = match self.ladder.chat_stream(&req).await {
                Ok(r) => r,
                Err(e) => {
                    self.narrate(
                        turn_id,
                        NarrationKind::Decision,
                        format!("turn failed: {e}"),
                    )
                    .await;
                    outcome = TurnOutcome::Failed(e.to_string());
                    break;
                }
            };
            // Build 2 (A.20): the ladder measured the real ttft — its proof
            // consumed the first token before the session's fold even began.
            ttft_ms = Some(call_ttft_ms);
            model_calls += 1;
            if provider_seen.is_none() {
                provider_seen = Some(provider_id.clone());
                ladder_slid = slid;
                // Rung errors are narrated, never silent: every rung that was
                // skipped or attempted-and-failed before the winner served.
                let mut slide_notes: Vec<String> = Vec::new();
                for att in &attempts {
                    if let Some(err) = &att.error {
                        slide_notes.push(format!("{} failed ({err})", att.provider));
                        self.narrate(
                            turn_id,
                            NarrationKind::Decision,
                            format!(
                                "rung {} failed: {err} — sliding to {provider_id}",
                                att.provider
                            ),
                        )
                        .await;
                    } else if let Some(reason) = &att.skipped_reason {
                        slide_notes.push(format!("{} skipped ({reason})", att.provider));
                    }
                }
                if slid > 0 {
                    self.narrate(
                        turn_id,
                        NarrationKind::Decision,
                        format!(
                            "provider {provider_id} serving after {slid} skipped rung(s)"
                        ),
                    )
                    .await;
                    fallback_reason = Some(format!(
                        "served by {provider_id} after: {}",
                        slide_notes.join("; ")
                    ));
                }
                // 0.1.6.2: log WHICH tool protocol the serving rung picked
                // (the user asked for exactly this visibility).
                self.narrate(
                    turn_id,
                    NarrationKind::Progress,
                    format!(
                        "provider {provider_id} serving ({} tool protocol)",
                        protocol.as_str()
                    ),
                )
                .await;
            }

            // consume the stream: deltas forward live, Final closes the call
            let response = loop {
                match rx.recv().await {
                    Some(StreamItem::Delta(t)) => {
                        if self.cancel.load(Ordering::SeqCst) {
                            self.narrate(turn_id, NarrationKind::Progress, "cancelled by user")
                                .await;
                            outcome = TurnOutcome::Cancelled;
                            break None;
                        }
                        streamed_deltas = true;
                        self.emit(Event::MessageDelta {
                            turn_id: turn_id.to_string(),
                            text: t,
                        })
                        .await;
                    }
                    Some(StreamItem::Thinking(t)) => {
                        if self.cancel.load(Ordering::SeqCst) {
                            self.narrate(turn_id, NarrationKind::Progress, "cancelled by user")
                                .await;
                            outcome = TurnOutcome::Cancelled;
                            break None;
                        }
                        self.emit(Event::ThinkingDelta {
                            turn_id: turn_id.to_string(),
                            text: t,
                        })
                        .await;
                    }
                    Some(StreamItem::Failed(e)) => {
                        let msg = format!("stream failed: {e}");
                        self.narrate(turn_id, NarrationKind::Decision, msg.clone())
                            .await;
                        outcome = TurnOutcome::Failed(msg);
                        break None;
                    }
                    Some(StreamItem::Final(resp)) => {
                        usage = resp.usage.clone();
                        break Some(resp);
                    }
                    None => {
                        let msg = "stream closed without a final response".to_string();
                        self.narrate(turn_id, NarrationKind::Decision, msg.clone())
                            .await;
                        outcome = TurnOutcome::Failed(msg);
                        break None;
                    }
                }
            };
            let Some(response) = response else {
                break;
            };

            // 0.1.6.2: TEXT-protocol rungs never return native tool_calls —
            // the model writes ONE JSON block instead. Parse it here so the
            // SAME dispatch/approval path executes it (weak models still run
            // commands).
            let mut effective_calls = response.tool_calls.clone();
            if effective_calls.is_empty() && protocol == RungProtocol::Text {
                if let Some(text) = response.content.as_deref() {
                    if let Some((name, args_json)) = parse_text_tool_call(text) {
                        self.narrate(
                            turn_id,
                            NarrationKind::Decision,
                            format!("text tool protocol: {name}({})", truncate(&args_json, 120)),
                        )
                        .await;
                        effective_calls.push(ToolCall {
                            id: format!("textproto-{model_calls}"),
                            name,
                            arguments_json: args_json,
                        });
                    }
                }
            }
            if effective_calls.is_empty() && protocol == RungProtocol::Hermes {
                if let Some(text) = response.content.as_deref() {
                    for (i, (name, args_json)) in
                        parse_hermes_tool_calls(text).into_iter().enumerate()
                    {
                        self.narrate(
                            turn_id,
                            NarrationKind::Decision,
                            format!("hermes tool call: {name}({})", truncate(&args_json, 120)),
                        )
                        .await;
                        effective_calls.push(ToolCall {
                            id: format!("hermes-{model_calls}-{i}"),
                            name,
                            arguments_json: args_json,
                        });
                    }
                }
            }
            if effective_calls.is_empty() {
                answer = response.content.clone();
                if let Some(a) = &answer {
                    // Providers without SSE support (offline included) hand
                    // over the full text at once; pace it so the transcript
                    // still streams.
                    if !streamed_deltas {
                        self.stream_paced(turn_id, a).await;
                    }
                }
                outcome = if tools_used > 0 {
                    TurnOutcome::Completed
                } else {
                    TurnOutcome::Unverified
                };
                if answer.is_some() {
                    // Build 2: the receipt also states ttft + tokens — the
                    // observability metrics A.20 names, in the narration the
                    // user already watches.
                    let mut line = format!(
                        "answered after {} model call(s), {tools_used} tool call(s)",
                        model_calls
                    );
                    if let Some(ms) = ttft_ms {
                        line.push_str(&format!(" · first token in {ms} ms"));
                    }
                    if let Some(u) = &usage {
                        line.push_str(&format!(" · {} tok", u.total_tokens));
                    }
                    self.narrate(turn_id, NarrationKind::Completion, line)
                        .await;
                }
                break;
            }

            // observe tool calls (alias-bridged), then continue the loop
            messages.push(ChatMessage {
                role: Role::Assistant,
                content: response.content.clone().unwrap_or_default(),
                tool_call_id: None,
                tool_calls: effective_calls.clone(),
            });
            for call in &effective_calls {
                let (name, parsed_args) = self.resolve_tool_call(&call.name, &call.arguments_json);
                let args_value = match parsed_args {
                    Ok(v) => v,
                    Err(err) => {
                        self.narrate(
                            turn_id,
                            NarrationKind::Decision,
                            format!("malformed arguments for {name}: {err} — skipping"),
                        )
                        .await;
                        messages.push(ChatMessage::tool_result(
                            call.id.clone(),
                            format!("ERROR: malformed arguments: {err}"),
                        ));
                        continue;
                    }
                };
                self.narrate(
                    turn_id,
                    NarrationKind::Decision,
                    format!(
                        "acting: {name}({})",
                        truncate(&args_value.to_string(), 120)
                    ),
                )
                .await;
                let ctx = self.turn_ctx(turn_id);
                match self
                    .registry
                    .dispatch(
                        &ctx,
                        &name,
                        args_value,
                        &self.hooks,
                        self.cfg.hooks.timeout_ms,
                    )
                    .await
                {
                    Ok(out) => {
                        tools_used += 1;
                        messages.push(ChatMessage::tool_result(call.id.clone(), out.content));
                    }
                    Err(e) => {
                        messages.push(ChatMessage::tool_result(
                            call.id.clone(),
                            format!("ERROR: {e}"),
                        ));
                    }
                }
                if self.cancel.load(Ordering::SeqCst) {
                    outcome = TurnOutcome::Cancelled;
                    break;
                }
            }
            if matches!(outcome, TurnOutcome::Cancelled) {
                self.narrate(turn_id, NarrationKind::Progress, "cancelled by user")
                    .await;
                break;
            }
        }

        if matches!(outcome, TurnOutcome::Unverified) && answer.is_none() && model_calls > 0 {
            outcome = TurnOutcome::Unverified;
        }

        let provider = provider_seen.unwrap_or_else(|| "none".to_string());
        self.emit(Event::TurnCompleted {
            turn_id: turn_id.to_string(),
            outcome: outcome.clone(),
            provider: provider.clone(),
            ladder_slid,
            model_calls,
        })
        .await;
        Ok(TurnReport {
            turn_id: turn_id.to_string(),
            outcome,
            answer,
            provider,
            ladder_slid,
            model_calls,
            fallback_reason,
            usage,
            ttft_ms,
        })
    }

    /// Alias bridge (Jexi M19 lesson): common names map onto real tools, but
    /// only when the real tool is actually offered — recovery can never grow
    /// the menu.
    fn resolve_tool_call(
        &self,
        name: &str,
        args_json: &str,
    ) -> (String, astrid_core::Result<serde_json::Value>) {
        const ALIASES: &[(&str, &str)] = &[
            ("write_file", "fs_write"),
            ("code_write", "fs_write"),
            ("read_file", "fs_read"),
            ("list_files", "fs_ls"),
            ("search_files", "fs_grep"),
            ("bash", "shell_run"),
            ("shell", "shell_run"),
            ("term_execute", "shell_run"),
            ("terminal_send", "shell_run"),
            ("memory_store", "mem_remember"),
            ("mem_store", "mem_remember"),
            ("memory_recall", "mem_recall"),
            ("memory_forget", "mem_forget"),
            ("load_skill", "skills_load"),
            ("list_skills", "skills_list"),
            ("fetch_url", "web_fetch"),
            ("web_get", "web_fetch"),
        ];
        let names = self.registry.names();
        let resolved = ALIASES
            .iter()
            .find(|(from, _)| *from == name)
            .map(|(_, to)| *to)
            .filter(|to| names.iter().any(|n| n == to))
            .unwrap_or(name);
        (resolved.to_string(), serde_json::from_str(args_json).map_err(astrid_core::Error::Json))
    }

    fn tool_specs(&self) -> Vec<ToolSpec> {
        self.registry
            .definitions()
            .into_iter()
            .map(|d| ToolSpec {
                name: d.name,
                description: d.description,
                parameters_json_schema: d.parameters_json_schema,
            })
            .collect()
    }

    fn turn_ctx(&self, turn_id: &str) -> ToolCtx {
        ToolCtx {
            session_id: self.session_id.clone(),
            turn_id: turn_id.to_string(),
            data_dir: self.cfg.effective_data_dir(),
            confinement_root: self.confinement_root.clone(),
            memory: self.memory.clone(),
            skills: self.skills.clone(),
            events: self.events.clone(),
            approval: self.approval_flow.clone(),
            delegate: self
                .delegate
                .read()
                .expect("delegate lock")
                .clone()
                .expect("delegate flow set at construction"),
            provider_desc: self.provider_desc.clone(),
            agent_count: self.roster.agents().len(),
        }
    }

    fn system_prompt(&self, memory_hits: &[astrid_memory::protocol::RecallHit]) -> String {
        let mut p = String::new();
        p.push_str(&format!(
            "You are {}, a TUI-native agent operating system. \
             Today is {date}. Working directory: {cwd}.\n",
            self.cfg.agent_name,
            date = now_iso(),
            cwd = self.confinement_root.display(),
        ));
        p.push_str("Behavior contract: use tools for anything that touches the machine; \
             never claim a tool ran unless you called it; if you cannot complete the \
             task, say exactly what stopped you.\n");
        p.push_str("Tools:\n");
        for d in self.registry.definitions() {
            p.push_str(&format!("- {} — {}\n", d.name, d.description));
        }
        // #10: the environment capability card — the model sees exactly
        // which toolchains exist on THIS device (and which common ones do
        // not), so it stops assuming availability or claiming absence.
        p.push_str(&format!("\n{}\n", astrid_tools::env::capability_card()));
        if !memory_hits.is_empty() {
            p.push_str("\nRelevant memory (five-verb protocol):\n");
            for h in memory_hits {
                p.push_str(&format!("- [{}] {}\n", h.id, truncate(&h.snippet, 200)));
            }
        }
        // #2: the last few conversations, digested into summary pages, so
        // the model knows what was discussed before — time-aware, bounded.
        let digests: Vec<astrid_memory::protocol::PageSummary> = self
            .memory
            .list_pages()
            .into_iter()
            .filter(|page| page.kind == "summary" && !page.forgotten)
            .take(3)
            .collect();
        if !digests.is_empty() {
            p.push_str("\nRecent conversations (auto-digested at session end):\n");
            for page in &digests {
                p.push_str(&format!(
                    "- [{}] {}\n",
                    truncate(&page.updated_at, 10),
                    truncate(&page.title, 90)
                ));
            }
        }
        let skills: Vec<String> = self
            .skills
            .list()
            .into_iter()
            .map(|s| s.name)
            .collect();
        p.push_str(&format!(
            "\nSkills available via skills_load: {}\n",
            skills.join(", ")
        ));
        p
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}…")
    }
}

// ---- approval flows ------------------------------------------------------

struct DenyApproval;
#[async_trait::async_trait]
impl ApprovalSink for DenyApproval {
    async fn request(&self, _tool: &str, details: &str) -> bool {
        tracing::warn!("headless denial: {details}");
        false
    }
}

struct AlwaysApprove;
#[async_trait::async_trait]
impl ApprovalSink for AlwaysApprove {
    async fn request(&self, _tool: &str, _details: &str) -> bool {
        true
    }
}

struct BridgeApproval {
    bridge: Arc<ApprovalBridge>,
}
#[async_trait::async_trait]
impl ApprovalSink for BridgeApproval {
    async fn request(&self, _tool: &str, details: &str) -> bool {
        let (tx, rx) = oneshot::channel();
        if !self.bridge.register("turn", details, tx) {
            return false; // another approval pending — deny, never queue silently
        }
        // details were already emitted as approval.requested by the registry.
        // Phase 5: if nobody answers within 120s (app killed, notification
        // missed), the turn is denied instead of hanging forever.
        match tokio::time::timeout(std::time::Duration::from_secs(120), rx).await {
            Ok(Ok(decision)) => decision,
            _ => false,
        }
    }
}

// ---- delegation ----------------------------------------------------------

struct DelegateFlow {
    session: Weak<Session>,
}

#[async_trait::async_trait]
impl DelegateSink for DelegateFlow {
    async fn delegate(&self, agent_id: &str, task: &str) -> astrid_core::Result<String> {
        let session = self
            .session
            .upgrade()
            .ok_or_else(|| astrid_core::Error::Other("session gone".into()))?;
        let agent = session.roster.find(agent_id).ok_or_else(|| {
            astrid_core::Error::Other(format!(
                "unknown agent: {agent_id} (roster: {})",
                session
                    .roster
                    .agents()
                    .iter()
                    .map(|a| a.id.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;
        let agent_prompt = agent.system_prompt.clone();
        let agent_name = agent.name.clone();

        let _ = session
            .events
            .send(Event::NarrationLine {
                turn_id: new_id("sub"),
                kind: NarrationKind::Ack,
                text: format!("delegating to {agent_name} ({agent_id})"),
            })
            .await;

        // Read-only sub-turn: restricted gate, deny-all approvals, no nested
        // delegation, 3-step budget.
        let mut sub_registry = ToolRegistry::with_builtins();
        sub_registry.gate = astrid_tools::PermissionGate {
            profile: Profile::ReadOnly,
        };
        let sub_registry = Arc::new(sub_registry);

        let mut messages = vec![ChatMessage::user(task.to_string())];
        let sub_ctx = ToolCtx {
            session_id: session.session_id.clone(),
            turn_id: new_id("sub"),
            data_dir: session.cfg.effective_data_dir(),
            confinement_root: session.confinement_root.clone(),
            memory: session.memory.clone(),
            skills: session.skills.clone(),
            events: session.events.clone(),
            approval: Arc::new(DenyApproval) as Arc<dyn ApprovalSink>,
            delegate: Arc::new(NoDelegate) as Arc<dyn DelegateSink>,
            provider_desc: session.provider_desc.clone(),
            agent_count: session.roster.agents().len(),
        };

        for _ in 0..3 {
            let req = ChatRequest {
                system: agent_prompt.clone(),
                messages: messages.clone(),
                tools: sub_registry
                    .definitions()
                    .into_iter()
                    .map(|d| ToolSpec {
                        name: d.name,
                        description: d.description,
                        parameters_json_schema: d.parameters_json_schema,
                    })
                    .collect(),
                temperature: 0.2,
                max_tokens: Some(1024),
            };
            let resp = session.ladder.chat(&req).await?;
            if resp.response.tool_calls.is_empty() {
                return Ok(resp.response.content.unwrap_or_else(|| {
                    "subagent produced no answer".to_string()
                }));
            }
            messages.push(ChatMessage {
                role: Role::Assistant,
                content: resp.response.content.unwrap_or_default(),
                tool_call_id: None,
                tool_calls: resp.response.tool_calls.clone(),
            });
            for call in &resp.response.tool_calls {
                let args: serde_json::Value = serde_json::from_str(&call.arguments_json)
                    .unwrap_or(serde_json::Value::Object(Default::default()));
                match sub_registry
                    .dispatch(
                        &sub_ctx,
                        &call.name,
                        args,
                        &session.hooks,
                        session.cfg.hooks.timeout_ms,
                    )
                    .await
                {
                    Ok(ToolOutput { content, .. }) => {
                        messages.push(ChatMessage::tool_result(call.id.clone(), content));
                    }
                    Err(e) => {
                        messages.push(ChatMessage::tool_result(
                            call.id.clone(),
                            format!("ERROR: {e}"),
                        ));
                    }
                }
            }
        }
        Ok("subagent hit its 3-step budget without a final answer".to_string())
    }
}

struct NoDelegate;
#[async_trait::async_trait]
impl DelegateSink for NoDelegate {
    async fn delegate(&self, _agent_id: &str, _task: &str) -> astrid_core::Result<String> {
        Err(astrid_core::Error::Other(
            "nested delegation is not allowed".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    // Tests build configs as "default, then set the few fields this case
    // cares about" — clearer to read than a 20-field struct literal.
    #![allow(clippy::field_reassign_with_default)]
    use super::*;
    use astrid_core::{AstridConfig, Profile};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A two-phase SSE mock: the FIRST request gets `first_reply`, every
    /// later one (after a tool result came back) gets `later_reply`. Both
    /// are raw SSE bodies (lines starting with "data: ").
    async fn spawn_two_phase_sse(first_reply: String, later_reply: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let first = first_reply.clone();
                let later = later_reply.clone();
                tokio::spawn(async move {
                    let mut stream = stream;
                    let mut buf: Vec<u8> = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                    // Read headers, then the body the headers declare. Breaking
                    // at the blank line used to leave the body unread whenever
                    // TCP split it from the headers, so the fake saw no tool
                    // result and served phase 1 forever — a bigger system prompt
                    // made that split common.
                    let mut want: Option<usize> = None;
                    loop {
                        if let Some(head_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            if want.is_none() {
                                let head = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
                                let len = head
                                    .lines()
                                    .find_map(|l| l.strip_prefix("content-length:"))
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                                    .unwrap_or(0);
                                want = Some(head_end + 4 + len);
                            }
                            if buf.len() >= want.unwrap_or(0) {
                                break;
                            }
                        }
                        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                        if remaining.is_zero() { break; }
                        match tokio::time::timeout(remaining, stream.read(&mut chunk)).await {
                            Ok(Ok(n)) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                            _ => break,
                        }
                    }
                    let seen_tool_result = String::from_utf8_lossy(&buf).contains("textproto-")
                        || String::from_utf8_lossy(&buf).contains("\"role\":\"tool\"");
                    let body_events = if seen_tool_result { later } else { first };
                    let mut out = String::from(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
                    );
                    for line in body_events.lines() {
                        if line.trim().is_empty() { continue; }
                        let body = format!("data: {}\n\n", line);
                        out.push_str(&format!("{:x}\r\n{}\r\n", body.len(), body));
                    }
                    out.push_str("0\r\n\r\n");
                    let _ = stream.write_all(out.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        format!("http://{addr}/v1")
    }

    fn sse_delta(json: impl Into<String>) -> String {
        let json = json.into();
        format!("{{\"choices\":[{{\"index\":0,\"delta\":{json},\"finish_reason\":null}}]}}")
    }

    fn sse_content(text: &str) -> String {
        sse_delta(format!("{{\"content\":{}}}", serde_json::json!(text)))
    }

    fn sse_finish(reason: &str) -> String {
        format!("{{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"{reason}\"}}]}}")
    }

    /// A browser engine that answers from memory: the turn test proves the
    /// session reaches it, not that a WebView works.
    struct TurnFakeBrowser {
        opened: std::sync::Mutex<Vec<String>>,
    }

    impl astrid_core::browser::BrowserHost for TurnFakeBrowser {
        fn open(
            &self,
            r: &astrid_core::browser::OpenRequest,
        ) -> std::result::Result<
            astrid_core::browser::PageSnapshot,
            astrid_core::browser::BrowserError,
        > {
            self.opened.lock().unwrap().push(r.url.clone());
            Ok(astrid_core::browser::PageSnapshot {
                url: r.url.clone(),
                title: "Example Domain".into(),
                text: "This domain is for use in illustrative examples.".into(),
                elements: 1,
                frame_png: None,
                control_plane: astrid_core::browser::ControlPlane::Cdp,
                settled: true,
                elapsed_ms: 80,
            })
        }
        fn observe(
            &self,
            _s: &str,
        ) -> std::result::Result<
            astrid_core::browser::PageSnapshot,
            astrid_core::browser::BrowserError,
        > {
            Err(astrid_core::browser::BrowserError::Unavailable("not opened".into()))
        }
        fn close(&self, _s: &str) -> std::result::Result<(), astrid_core::browser::BrowserError> {
            Ok(())
        }
        fn evaluate(
            &self,
            _r: &astrid_core::browser::EvalRequest,
        ) -> std::result::Result<
            astrid_core::browser::EvalOutcome,
            astrid_core::browser::BrowserError,
        > {
            Ok(astrid_core::browser::EvalOutcome {
                value: "[]".into(),
                elapsed_ms: 1,
            })
        }
        fn click(
            &self,
            _r: &astrid_core::browser::ClickRequest,
        ) -> std::result::Result<
            astrid_core::browser::ActOutcome,
            astrid_core::browser::BrowserError,
        > {
            Err(astrid_core::browser::BrowserError::Unavailable("no click".into()))
        }
        fn screenshot(
            &self,
            _r: &astrid_core::browser::ShotRequest,
        ) -> std::result::Result<astrid_core::browser::Frame, astrid_core::browser::BrowserError>
        {
            Err(astrid_core::browser::BrowserError::Unavailable("no shot".into()))
        }
        fn probe(
            &self,
        ) -> std::result::Result<
            astrid_core::browser::CapabilityMatrix,
            astrid_core::browser::BrowserError,
        > {
            Ok(astrid_core::browser::CapabilityMatrix::unavailable("test"))
        }
    }

    async fn session_with_rung(base_url: String, protocol: Option<&str>, profile: Profile)
        -> (Arc<Session>, broadcast::Receiver<Event>, tempfile::TempDir)
    {
        session_with_rung_and_browser(base_url, protocol, profile, None).await
    }

    async fn session_with_rung_and_browser(
        base_url: String,
        protocol: Option<&str>,
        profile: Profile,
        browser: Option<Arc<dyn astrid_core::browser::BrowserHost>>,
    ) -> (Arc<Session>, broadcast::Receiver<Event>, tempfile::TempDir)
    {
        let dir = tempfile::tempdir().expect("tmpdir");
        let mut cfg = AstridConfig::default();
        cfg.data_dir = dir.path().join("astrid-home");
        cfg.permissions = profile;
        cfg.providers.ladder = vec!["fake".into()];
        let mut pc = astrid_core::ProviderConfig::default();
        pc.base_url = Some(base_url);
        pc.model = Some("fake-model".into());
        pc.protocol = protocol.map(str::to_string);
        cfg.providers.providers.insert("fake".into(), pc);
        cfg.providers.first_token_timeout_secs = 5;
        let (session, rx) = Session::new_with_browser(
            cfg,
            dir.path().to_path_buf(),
            Some(HeadlessApproval::Approve),
            browser,
        )
        .await
        .expect("session");
        (session, rx, dir)
    }

    /// A usage-only SSE chunk (stream_options.include_usage): EMPTY choices.
    fn sse_usage() -> String {
        "{\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3,\"total_tokens\":10}}"
            .to_string()
    }

    /// A non-streaming JSON chat stub: answers every request with the same
    /// completion `content`. Returns the base_url.
    async fn spawn_json_chat(content: &str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let body = serde_json::json!({
            "choices": [{
                "message": {"role": "assistant", "content": content},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 5, "completion_tokens": 9, "total_tokens": 14}
        })
        .to_string();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    // Drain the request (headers + body) before answering.
                    let _ = stream.read(&mut buf).await;
                    let out = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(out.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        format!("http://{addr}/v1")
    }

    /// An offline-only session: no rungs configured, the offline floor serves.
    async fn session_offline() -> (Arc<Session>, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("tmpdir");
        let mut cfg = AstridConfig::default();
        cfg.data_dir = dir.path().join("astrid-home");
        // The default config carries built-in free rungs; strip them so ONLY
        // the offline floor remains — no network from a unit test.
        cfg.providers.ladder = Vec::new();
        cfg.providers.providers.clear();
        let (session, _rx) =
            Session::new(cfg, dir.path().to_path_buf(), Some(HeadlessApproval::Approve))
                .await
                .expect("session");
        (session, dir)
    }

    #[tokio::test]
    async fn openhands_dead_server_fails_honestly_at_the_session_level() {
        // #7 work item 4, pinned at the whole-Session level: a dead agent
        // server fails the turn — Failed(reason) naming openhands, provider
        // "openhands", a receipted TurnCompleted, and NO invented answer
        // (no silent ladder slide to another provider either).
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener); // nothing is listening there now
        let dir = tempfile::tempdir().expect("tmpdir");
        let mut cfg = AstridConfig::default();
        cfg.data_dir = dir.path().join("astrid-home");
        cfg.agent.backend = astrid_core::AgentBackend::Openhands;
        cfg.openhands.base_url = format!("http://127.0.0.1:{port}");
        cfg.openhands.timeout_secs = 5;
        cfg.openhands.poll_interval_ms = 50;
        cfg.openhands.session_api_key_env = "ASTRID_TEST_OH_DEAD_KEY".to_string();
        cfg.openhands.llm_api_key_env = "ASTRID_TEST_OH_DEAD_LLM".to_string();
        std::env::remove_var("ASTRID_TEST_OH_DEAD_KEY");
        std::env::remove_var("ASTRID_TEST_OH_DEAD_LLM");
        let (session, mut rx) =
            Session::new(cfg, dir.path().to_path_buf(), Some(HeadlessApproval::Approve))
                .await
                .expect("session");
        let report = session.turn("list the workspace files").await.expect("turn");
        match &report.outcome {
            TurnOutcome::Failed(reason) => {
                assert!(reason.contains("openhands"), "names the provider: {reason}")
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(report.provider, "openhands");
        assert!(
            report.answer.is_none(),
            "no invented answer: {:?}",
            report.answer
        );
        // The failure is receipted: a TurnCompleted event with Failed landed.
        // The pump relays mpsc -> broadcast on its own task; give it a
        // moment, then drain.
        let mut saw_failed_receipt = false;
        for _ in 0..50 {
            while let Ok(ev) = rx.try_recv() {
                if let Event::TurnCompleted {
                    outcome: TurnOutcome::Failed(_),
                    provider,
                    ..
                } = ev
                {
                    assert_eq!(provider, "openhands");
                    saw_failed_receipt = true;
                }
            }
            if saw_failed_receipt {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(saw_failed_receipt, "the failure must be receipted");
    }

    #[tokio::test]
    async fn system_prompt_carries_the_environment_capability_card() {
        // #10: the model sees exactly what exists on this device — the card
        // is probed live, never assumed.
        let dir = tempfile::tempdir().expect("tmpdir");
        let mut cfg = AstridConfig::default();
        cfg.data_dir = dir.path().join("home");
        cfg.providers.ladder = Vec::new();
        cfg.providers.providers.clear();
        let (session, _rx) =
            Session::new(cfg, dir.path().to_path_buf(), Some(HeadlessApproval::Approve))
                .await
                .expect("session");
        let prompt = session.system_prompt(&[]);
        assert!(
            prompt.contains("Environment on this device"),
            "the card must be injected: {}",
            &prompt[prompt.len().saturating_sub(300)..]
        );
        assert!(prompt.contains("probed, not assumed"));
    }

    #[tokio::test]
    async fn conversation_digests_flow_across_sessions() {
        // #2 acceptance: a fact from session 1 (said, NOT remembered) is
        // answerable in session 2 through the auto-digested memory page.
        let dir = tempfile::tempdir().expect("tmpdir");
        let data_dir = dir.path().join("home");

        // ---- session 1: says something worth remembering, then ends.
        let mut cfg = AstridConfig::default();
        cfg.data_dir = data_dir.clone();
        cfg.providers.ladder = Vec::new();
        cfg.providers.providers.clear();
        let (a, _rx_a) =
            Session::new(cfg, dir.path().to_path_buf(), Some(HeadlessApproval::Approve))
                .await
                .expect("session A");
        a.turn("my favorite editor is neovim and my deploy region is eu-central-1")
            .await
            .expect("turn A");
        a.end().await;

        // The digest page landed in memory, referencing the session id.
        let hits = a.memory.recall("favorite editor", 5).expect("recall");
        assert!(
            hits.iter().any(|h| h.snippet.contains("neovim")),
            "the digest must carry the session-1 fact: {hits:?}"
        );
        let pages = a.memory.list_pages();
        assert!(
            pages
                .iter()
                .any(|p| p.title.contains("conversation digest")),
            "a digest page must exist: {pages:?}"
        );

        // ---- session 2: a FRESH session object on the same memory root.
        let mut cfg_b = AstridConfig::default();
        cfg_b.data_dir = data_dir.clone();
        cfg_b.providers.ladder = Vec::new();
        cfg_b.providers.providers.clear();
        let (b, _rx_b) =
            Session::new(cfg_b, dir.path().to_path_buf(), Some(HeadlessApproval::Approve))
                .await
                .expect("session B");
        // (a) the system prompt knows the recent conversation.
        let hits_b = b.memory.recall("anything", 5).expect("recall B");
        let prompt = b.system_prompt(&hits_b);
        assert!(
            prompt.contains("Recent conversations"),
            "the recent-conversations block must be injected: {prompt}"
        );
        // (b) the offline agent answers session-1 facts via mem_recall.
        let report = b
            .turn("recall my memory for favorite editor")
            .await
            .expect("turn B");
        let answer = report.answer.unwrap_or_default();
        assert!(
            answer.to_lowercase().contains("neovim"),
            "session 2 must answer session 1's fact, got: {answer}"
        );
    }

    #[tokio::test]
    async fn session_end_synthesizes_and_narrates_the_digest() {
        // #2: end() writes the digest page and narrates the receipt; an
        // empty session writes nothing (no digest spam).
        let dir = tempfile::tempdir().expect("tmpdir");
        let mut cfg = AstridConfig::default();
        cfg.data_dir = dir.path().join("home");
        cfg.providers.ladder = Vec::new();
        cfg.providers.providers.clear();
        let (session, mut rx) =
            Session::new(cfg, dir.path().to_path_buf(), Some(HeadlessApproval::Approve))
                .await
                .expect("session");
        let before = session.memory.page_count();
        session
            .turn("write the file called notes.txt containing hello")
            .await
            .expect("turn");
        session.end().await;
        let after = session.memory.page_count();
        assert!(after == before + 1, "digest written: {before} -> {after}");
        // The synthesis is receipted as a narration. (The eventlog pump
        // forwards mpsc -> broadcast while the runtime is driven, so yield
        // a tick before reading the broadcast cursor.)
        tokio::time::sleep(Duration::from_millis(150)).await;
        let mut saw_digest_narration = false;
        while let Ok(ev) = rx.try_recv() {
            if let Event::NarrationLine { text, .. } = ev {
                if text.contains("synthesized conversation digest") {
                    saw_digest_narration = true;
                }
            }
        }
        assert!(saw_digest_narration, "the digest receipt must be narrated");

        // An empty session ends without writing a digest.
        let mut cfg2 = AstridConfig::default();
        cfg2.data_dir = dir.path().join("home2");
        cfg2.providers.ladder = Vec::new();
        cfg2.providers.providers.clear();
        let (empty, _rx2) =
            Session::new(cfg2, dir.path().to_path_buf(), Some(HeadlessApproval::Approve))
                .await
                .expect("empty session");
        let before2 = empty.memory.page_count();
        empty.end().await;
        assert_eq!(empty.memory.page_count(), before2, "no digest for an empty session");
    }

    #[tokio::test]
    async fn small_talk_uses_the_model_when_a_real_rung_serves() {
        // #5 work item 2: a configured provider answers small talk with its
        // own short reply, and the receipt says so honestly (1 model call,
        // provider = the rung, still CompletedFastPath).
        let base = spawn_json_chat("Hey there — ready when you are. What's the task?").await;
        let (session, rx, _dir) = session_with_rung(base, None, Profile::Auto).await;
        let report = session.turn("hello").await.expect("turn");
        assert_eq!(report.outcome, TurnOutcome::CompletedFastPath);
        assert_eq!(report.provider, "fake", "provider must be named: {}", report.provider);
        assert_eq!(report.model_calls, 1, "one budgeted model call: {} calls", report.model_calls);
        assert!(
            report.answer.unwrap_or_default().contains("Hey there"),
            "the model's own reply must surface"
        );
        // The reply streamed to the UI like any other answer.
        drop(rx);
    }

    #[tokio::test]
    async fn small_talk_offline_pool_varies_with_zero_model_calls() {
        // #5 acceptance: offline fallback still varies, no provider needed.
        let (session, _dir) = session_offline().await;
        let mut answers = Vec::new();
        for _ in 0..6 {
            let report = session.turn("hello").await.expect("turn");
            assert_eq!(report.model_calls, 0);
            assert_eq!(report.provider, "local (no model)");
            answers.push(report.answer.expect("answer"));
        }
        let distinct: std::collections::HashSet<&String> = answers.iter().collect();
        assert!(distinct.len() >= 3, "got {distinct:?}");
        // Thanks vary too, and stay honest.
        let mut thanks = std::collections::HashSet::new();
        for _ in 0..4 {
            let r = session.turn("thanks").await.expect("turn");
            thanks.insert(r.answer.expect("answer"));
        }
        assert!(thanks.len() >= 3, "thanks pool: {thanks:?}");
    }

    #[tokio::test]
    async fn small_talk_falls_back_to_the_pool_when_the_provider_is_slow() {
        // #5 guard rail: "hi" must never take seconds waiting on a cold
        // provider — the budget expires and the deterministic pool answers.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            // Accept and never answer: a hung provider.
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut buf = vec![0u8; 8192];
            let _ = stream.read(&mut buf).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let base = format!("http://{addr}/v1");
        let (session, _rx, _dir) = session_with_rung(base, None, Profile::Auto).await;
        let started = std::time::Instant::now();
        let report = session.turn("hello").await.expect("turn");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "the budget must expire long before the hung provider"
        );
        assert_eq!(report.model_calls, 0, "no model call landed: {} calls", report.model_calls);
        assert_eq!(report.provider, "local (no model)");
        assert!(!report.answer.unwrap_or_default().is_empty());
    }

    #[tokio::test]
    async fn turn_receipt_reports_ttft_and_usage() {
        // Build 2 (decisions A.20 gap): the receipt's completion narration
        // carries time-to-first-token and the token count, and TurnReport
        // exposes both for the FFI (radar §26 usage telemetry).
        let events = vec![sse_content("the answer"), sse_usage(), sse_finish("stop")];
        let base = spawn_sse_slow_paced(events, Duration::from_millis(30)).await;
        let (session, mut rx, _dir) = session_with_rung(base, None, Profile::Auto).await;
        let report = session.turn("answer me").await.unwrap();
        assert_eq!(report.provider, "fake");
        let u = report.usage.expect("usage must reach the receipt");
        assert_eq!(u.total_tokens, 10, "prompt 7 + completion 3");
        let ms = report.ttft_ms.expect("ttft must reach the receipt");
        assert!(ms > 0 && ms < 10_000, "bounded by the fake's pacing: {ms}");
        // The same numbers land in the completion narration the UI watches.
        // The eventlog pump forwards emitted events to the broadcast only
        // while the runtime polls it — yield a tick first (the FFI's
        // drain_audit drives the same pump).
        tokio::time::sleep(Duration::from_millis(80)).await;
        let mut lines = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            lines.push(format!("{ev:?}"));
        }
        let completion = lines
            .iter()
            .find(|l| l.contains("answered after"))
            .expect("completion narration");
        assert!(completion.contains("first token in"), "{completion}");
        assert!(completion.contains("10 tok"), "{completion}");
    }


    /// SSE mock that paces EACH event `pace` apart: for the cancel test the
    /// stream must still be delivering when Stop is pressed.
    async fn spawn_sse_slow(events: Vec<String>) -> String {
        spawn_sse_slow_paced(events, Duration::from_millis(40)).await
    }

    async fn spawn_sse_slow_paced(events: Vec<String>, pace: Duration) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let events = events.clone();
                tokio::spawn(async move {
                    let mut stream = stream;
                    let mut buf = [0u8; 4096];
                    loop {
                        let n = match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await {
                            Ok(Ok(n)) => n,
                            _ => 0,
                        };
                        if n == 0 { break; }
                        if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") { break; }
                    }
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
                    ).await;
                    for ev in events {
                        let body = format!("data: {ev}\n\n");
                        let _ = stream.write_all(format!("{:x}\r\n{}\r\n", body.len(), body).as_bytes()).await;
                        tokio::time::sleep(pace).await;
                    }
                    let _ = stream.write_all(b"0\r\n\r\n").await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        format!("http://{addr}/v1")
    }

    #[tokio::test]
    async fn text_protocol_model_still_runs_ls_and_shows_output() {
        // STEP 2 acceptance: a fake model WITHOUT native tool support that
        // writes the text-protocol JSON block must have its command RUN and
        // the output fed back (second phase answers "done listing").
        let phase1 = format!(
            "{}\n{}",
            sse_content("I will list the files.\n```json\n{\"tool\": \"shell_run\", \"command\": \"echo marker-42\"}\n```"),
            sse_finish("stop")
        );
        let phase2 = format!("{}\n{}", sse_content("done: marker-42 seen"), sse_finish("stop"));
        let base = spawn_two_phase_sse(phase1, phase2).await;
        let (session, _rx, _dir) = session_with_rung(base, Some("text"), Profile::Auto).await;
        let report = session.turn("run ls").await.expect("turn");
        assert_eq!(report.outcome, TurnOutcome::Completed, "outcome={:?} provider={} slid={} calls={}", report.outcome, report.provider, report.ladder_slid, report.model_calls);
        assert!(report.answer.unwrap_or_default().contains("done"), "the second phase must serve the final answer");
        assert!(report.model_calls >= 2, "a tool round-trip happened");
    }

    #[tokio::test]
    async fn native_tool_calls_run_and_complete() {
        // STEP 4 acceptance (fake model WITH native tool_calls): the shell
        // command runs through the SAME dispatch path and the output comes
        // back as a tool result.
        let phase1 = format!(
            "{}\n{}\n{}\n{}",
            sse_delta("{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"shell_run\",\"arguments\":\"\"}}]}"),
            sse_delta("{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"command\\\":\\\"echo marker-42\\\"}\"}}]}"),
            sse_finish("tool_calls"),
            "data: [DONE]"
        );
        let phase2 = format!("{}\n{}", sse_content("done: marker-42 seen"), sse_finish("stop"));
        let base = spawn_two_phase_sse(phase1, phase2).await;
        let (session, _rx, _dir) = session_with_rung(base, None, Profile::Auto).await;
        let report = session.turn("run ls").await.expect("turn");
        assert_eq!(report.outcome, TurnOutcome::Completed, "outcome={:?} provider={} slid={} calls={}", report.outcome, report.provider, report.ladder_slid, report.model_calls);
        assert!(report.model_calls >= 2);
    }

    #[tokio::test]
    async fn a_turn_asks_the_browser_and_the_page_text_reaches_the_tool_result() {
        // P1 acceptance (docs/browser-sandbox/ARCHITECTURE.md §9): a turn that
        // needs the web answers from the browser, and the receipt says so.
        let phase1 = format!(
            "{}\n{}\n{}\n{}",
            sse_delta("{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"browser_open\",\"arguments\":\"\"}}]}"),
            sse_delta("{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"url\\\":\\\"https://example.com/\\\"}\"}}]}"),
            sse_finish("tool_calls"),
            "data: [DONE]"
        );
        let phase2 = format!(
            "{}\n{}",
            sse_content("The title is Example Domain."),
            sse_finish("stop")
        );
        let base = spawn_two_phase_sse(phase1, phase2).await;
        let browser = Arc::new(TurnFakeBrowser {
            opened: std::sync::Mutex::new(Vec::new()),
        });
        let (session, mut rx, _dir) =
            session_with_rung_and_browser(base, None, Profile::Auto, Some(browser.clone())).await;
        let report = session
            .turn("what is the title of example.com")
            .await
            .expect("turn");
        assert_eq!(
            report.outcome,
            TurnOutcome::Completed,
            "outcome={:?}",
            report.outcome
        );
        assert!(report.model_calls >= 2, "a tool round-trip happened");
        assert_eq!(
            browser.opened.lock().unwrap().as_slice(),
            &["https://example.com/".to_string()],
            "the engine was asked for exactly the URL the model named"
        );

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        let started = events
            .iter()
            .find_map(|e| match e {
                Event::ToolStarted { receipt } if receipt.tool == "browser_open" => Some(receipt),
                _ => None,
            })
            .expect("a browser_open receipt");
        assert_eq!(started.risk, astrid_core::Risk::External);
        let completed = events
            .iter()
            .find_map(|e| match e {
                Event::ToolCompleted {
                    tool,
                    result_preview,
                    ..
                } if tool == "browser_open" => Some(result_preview),
                _ => None,
            })
            .expect("a completed receipt for browser_open");
        assert!(
            completed.contains("Example Domain"),
            "the page text must reach the model: {completed}"
        );
    }

    #[tokio::test]
    async fn approval_wait_is_visible_as_an_event() {
        // STEP 3 acceptance: a High-risk shell call raises ApprovalRequested
        // (the UI shows "Waiting for your approval" from this event).
        let phase1 = format!(
            "{}\n{}\n{}\n{}",
            sse_delta("{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"shell_run\",\"arguments\":\"\"}}]}"),
            sse_delta("{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"command\\\":\\\"rm -rf approval-777\\\"}\"}}]}"),
            sse_finish("tool_calls"),
            "data: [DONE]"
        );
        let phase2 = format!("{}\n{}", sse_content("approved and done"), sse_finish("stop"));
        let base = spawn_two_phase_sse(phase1, phase2).await;
        let (session, mut rx, _dir) = session_with_rung(base, None, Profile::Auto).await;
        let events = tokio::spawn(async move {
            let mut seen = Vec::new();
            while let Ok(ev) = rx.recv().await {
                let done = matches!(ev, Event::TurnCompleted { .. });
                seen.push(ev);
                if done { break; }
            }
            seen
        });
        let report = session.turn("run ls").await.expect("turn");
        assert_eq!(report.outcome, TurnOutcome::Completed);
        let seen = events.await.expect("event collector");
        assert!(
            seen.iter().any(|ev| matches!(ev, Event::ApprovalRequested { .. })),
            "the approval wait must surface as an event, saw: {} kinds",
            seen.len()
        );
    }

    #[tokio::test]
    async fn cancel_during_a_slow_stream_ends_the_turn() {
        // STEP 3 acceptance: Stop always works — a stream that keeps
        // delivering deltas is cut when cancel is set, outcome Cancelled.
        let mut events: Vec<String> = Vec::new();
        for i in 0..40 {
            events.push(sse_content(&format!("chunk {i} ")));
        }
        events.push(sse_finish("stop"));
        // The SSE mock paces chunks 40 ms apart (~1.6 s total).
        let base = spawn_sse_slow(events).await;
        let (session, _rx, _dir) = session_with_rung(base, None, Profile::Auto).await;
        let s = Arc::clone(&session);
        let turn = tokio::spawn(async move { s.turn("summarize the stream chunk by chunk").await });
        tokio::time::sleep(Duration::from_millis(200)).await;
        session.cancel.store(true, Ordering::SeqCst);
        let report = turn.await.expect("join").expect("turn");
        assert_eq!(report.outcome, TurnOutcome::Cancelled, "stop must end the turn, got {:?} answer={:?} slid={} calls={}", report.outcome, report.answer, report.ladder_slid, report.model_calls);
    }
}
