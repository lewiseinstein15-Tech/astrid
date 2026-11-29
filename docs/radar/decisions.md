# Capability radar decisions — Build 1

**Radar source:** `docs/AGENTIC_OS_CAPABILITY_RADAR_MASTER.md` (v1.1), committed in-tree this build. This file maps every radar taxonomy section (A.1–A.25) onto the audited tree. It replaces the lost Build 1 draft, in which sections 18, 23 and 24 were flagged UNMAPPED because the radar master was absent from the sandbox — they are now mapped from the real file, not from memory.

**Mapped against:** `main` @ 8f7b931 (VERSION `0.1.6.2`) plus the Build 1 additions (radar-Q envelope, radar-K registry, Capabilities screen). Evidence lives in `docs/audit.md` (36 features, file paths + test names). Statuses here are the same statuses `build_registry` ships — the app reports itself from this file's vocabulary.

**Status vocabulary:**
- **BUILT** — production code path with executable tests.
- **PARTIAL** — real implementation with documented gaps.
- **MINIMAL** — the smallest honest version exists; the radar's broader ask does not.
- **ABSENT** — not built. Where the cut was deliberate, `docs/PORT-MAP.md` is cited; where it simply hasn't been built yet, that is said plainly.
- **BUILD 1** — this build added the piece.

Operating rule taken from the radar itself (§ Operating principles): "Distinguish research claims, vendor claims, independent benchmarks, and locally measured results." Everything below is locally measured or code-cited.

---

## A.1 Agent architectures and orchestration
**Radar ask:** single agent → multi-agent, hierarchical, supervisor/worker, swarms, debate, event-driven, long-horizon, self-improving (governed).
**Astrid status: MINIMAL (single agent).** One agent turn loop (`crates/astrid/src/session.rs::agent_turn`, bounded by `max_turn_steps = 8`), with a deterministic kernel gate ahead of model calls (`crates/astrid-core/src/kernel.rs`). The workforce roster (12 agents / 5 divisions) is descriptive metadata + a `agent_delegate` flow, not a multi-agent execution engine. TESTED: 4 session tests, 3 kernel tests.
**Gap/next:** hierarchical orchestration and event-driven/proactive agents are unbuilt; the 14-event taxonomy and hook contract are the substrate they would hang on.

## A.2 Subagents
**Radar ask:** spawn/terminate, contracts, parallel execution, nested delegation, budgets, streaming to UI.
**Astrid status: PARTIAL.** `agent_delegate` builtin with `DelegateSink` / `DelegateFlow` (`crates/astrid-tools/src/registry.rs`, `crates/astrid/src/session.rs`); delegation flows through the same receipt pipeline, so tool calls are attributed and auditable. No parallel execution, no nested delegation, no budgets/quotas.
**Gap/next:** parallel workers and per-agent streaming (radar B.32) would ride the existing ring + narration channels.

## A.3 Planning and workflow engines
**Radar ask:** goal decomposition, DAGs, state machines, replanning, durable workflows, human-approval nodes.
**Astrid status: MINIMAL.** The bounded tool loop is the only engine; human-approval nodes exist inside the tool pipeline (`ApprovalRequested` → gate → resume), which is the honest kernel of the ask. No plan generation/critique/replanning, no DAGs, no durable workflow state.
**Gap/next:** plan critique would need a second model lane; approval nodes are already event-typed.

## A.4 Loop systems and loop transforms
**Radar ask:** reasoning/verification/repair loops, loop transforms, adaptive compute, convergence detection.
**Astrid status: MINIMAL.** One agent loop + one adaptive routing loop: the provider ladder slides rungs on first-token timeout and failure (BUILT, `ladder.rs`, 18 tests) — that is loop *scheduling* in the radar's sense, not reasoning transforms. The radar's own warning (§A.4: transforms on execution graphs vs prompts vs inference vs weights are different mechanisms) is acknowledged; Astrid touches only the first two (alias bridge rewrites prompts/tools; ladder rewrites execution order).
**Gap/next:** no convergence/stagnation detection beyond cooldown; no reflection loops.

## A.5 Skills and instruction packages
**Radar ask:** manifests, install/update/remove, versioning, sandboxing, marketplaces, progressive disclosure.
**Astrid status: PARTIAL (progressive disclosure BUILT).** `SkillIndex` (`crates/astrid-workforce/src/skills.rs`): 8 bundled SKILL.md, project override by rank, `list()` metadata vs `body()` on-demand load — progressive disclosure is real. `skills_list` / `skills_load` builtins expose it to the model. No install/remove lifecycle, no signing, no marketplace.
**Gap/next:** install/update and integrity (radar asks signatures/trust levels) are the natural next step; the manifest format already exists.

## A.6 MCP (Model Context Protocol)
**Radar ask:** client/server, transports, negotiation, discovery, sampling, elicitation, auth, registries.
**Astrid status: PARTIAL (client, stdio).** `crates/astrid-mcp`: JSON-RPC over stdio, `initialize` handshake → `tools/list` → `tools/call`, honest timeouts (TESTED: 5 tests incl. real probe against `fake_mcp_server.py`). Runtime management BUILT in 0.1.6.x: FFI `mcp_servers/add/remove/enable/probe`, `[mcp]` config store, McpServers screen. Adapters enter the same 8-stage pipeline with risk default High. Server role, HTTP transports, sampling, elicitation, OAuth: not built. Radar's own rule — verify protocol revision against the official spec before coding — is why the client stays minimal.
**Gap/next:** the client is the P1 roadmap item (§M) and it is the one protocol Astrid touches.

## A.7 Plugins, extensions and capability packages
**Radar ask:** manifests, registries, signing, lifecycle, hot-loading, trust scoring.
**Astrid status: PARTIAL.** `PluginTool::scan` (`crates/astrid-tools/src/plugin.rs`): `plugin.toml` manifests (name, description, risk, run, args_schema), 15 s timeout, same receipts as builtins, gated by `cfg.plugins.enabled`. No registry/marketplace, no signing, no hot reload (scan happens at session start).
**Gap/next:** signing/trust scoring is the security-sensitive half; deferrable while plugins are local files.

## A.8 Tool calling and tool runtime
**Radar ask:** registries, schema validation, chaining, parallel calls, retries, authorization, sandboxing, audit.
**Astrid status: BUILT (the core of the product).** 15 builtins behind one 8-stage pipeline (`crates/astrid-tools/src/registry.rs`): receipts pair always (invariant test), RiskGuard argument refinement, hooks can block, permission gate deny-by-default, approval await with 120 s timeout, execution, terminal receipt. Risk ladder + confinement + sandbox shell. Two wire protocols: native tool_calls and the text tool protocol for rungs without native support. TESTED: 13 registry + 8 gate + 8 confinement tests, plus end-to-end session tests. Not built: parallel tool calls, dependency graphs, circuit breakers.
**Gap/next:** parallel calls are the biggest functional gap vs the radar ask; the receipt pipeline is already concurrency-ready (ring + audit are lock-free).

## A.9 Workers, jobs and execution
**Radar ask:** persistent workers, queues, leases, DLQ, durable execution.
**Astrid status: MINIMAL.** Android: `TaskWorker` (WorkManager CoroutineWorker) fires scheduled tasks and writes audit rows (TESTED via AstridUiTest scheduler case). Desktop: tasks table + `add_task` FFI. No queues, leases, backoff, DLQ.
**Gap/next:** durable execution would need checkpointing; today the honest claim is "scheduled one-shots with audit".

## A.10 Hooks, events, triggers, automation
**Radar ask:** before/after hooks everywhere, event bus, persistence/replay, correlation.
**Astrid status: BUILT (contract) / PARTIAL (automation).** The 10-event hook contract (`crates/astrid-core/src/hooks.rs`, TESTED 3) with exit-code semantics and fail-open; the frozen 14-event taxonomy as the internal event bus; persistence = `events` audit table + `.astrid/events.jsonl`; replay exists as the Build 1 envelope replay (BUILD 1: `replay_from`). Scheduled triggers = tasks. Condition/file/device triggers: not built.
**Gap/next:** hook coverage is at the 10 contract events by design ("Astrid does not ship contract events it does not fire" — README principle 5).

## A.11 Scheduling
**Radar ask:** cron, timezone-aware, persistent schedules, missed-run recovery.
**Astrid status: MINIMAL.** `tasks(name, every_minutes)` table + `TaskWorker`; interval-only, no cron syntax, no timezone handling, no missed-run recovery. TESTED: scheduler UI + worker audit row.
**Gap/next:** cron/timezone would be a straightforward extension of the tasks table.

## A.12 Reasoning and problem solving
**Radar ask:** adaptive effort, tree search, self-consistency, verification.
**Astrid status: MINIMAL.** Reasoning is streamed, not orchestrated: `ThinkingDelta` → THINKING block with live seconds counter (BUILD proven in 0.1.6.2's TurnStream). The kernel gate routes deterministic lanes away from the model. No best-of-N, no critic/verifier, no uncertainty calibration. The radar's caution (§ Operating principles: do not assume raw hidden chain-of-thought is available) is respected — Astrid only surfaces provider-supplied `reasoning_content`.
**Gap/next:** verification would start as post-turn checks in the eval harness.

## A.13 Memory and knowledge
**Radar ask:** episodic/semantic/procedural, vector/graph, RAG, decay, export/delete, permissions.
**Astrid status: BUILT (text core).** Five-verb protocol (frozen v1), markdown store with tombstones (forget never deletes content), sha256 manifest, BM25-lite + recency + phrase fused with RRF and per-stage scores. TESTED: 11 + 6 + 4 + 4 + 2 tests. Not built: vector/graph stores, cross-device sync, encryption at rest.
**Gap/next:** export/delete exists morally (tombstones + markdown files are the export); vector retrieval would be the first real dependency-heavy addition.

## A.14 Context engineering
**Radar ask:** budgets, compaction, prompt caching, retrieval-aware assembly.
**Astrid status: MINIMAL.** Redaction + 200-char previews at receipt boundaries; turn input preview; bounded tool loop. No context budgets, no compaction, no cache-aware routing.
**Gap/next:** honest token accounting per provider is a prerequisite the radar names (§14 "provider-specific token accounting") and Astrid does not have yet.

## A.15 Model/provider routing and cooperation
**Radar ask:** model registry, capability profiles, routing, fallback, health, budget controls, version pinning.
**Astrid status: BUILT (ladder).** `ProviderLadder`: config-ordered rungs between builtins and trailing offline; per-rung protocol negotiation (Native vs Text); first-token timeout slide; failure cooldown + Retry-After; honest rung summary; `net_selftest` per rung; `set_ladder` hermetic mode for tests. TESTED: 18 ladder + 10 openai + 14 offline tests. Not built: quality/cost routing, ensembles, judge roles.
**Gap/next:** cost/latency per rung would slot into `rung_summary` and the usage channel.

## A.16 Computer use, GUI and environment interaction
**Radar ask:** screen observation, GUI action loops, vision grounding.
**Astrid status: ABSENT (deliberate).** No screen/GUI surface anywhere; `shell_run` in a sandboxed directory is the only environment action. The cut is recorded in `docs/PORT-MAP.md` (computer use in the Cut table). Radar §22's own warning about automation projects' permissions/licensing applies.
**Gap/next:** none scheduled; revisit only with an explicit Android accessibility-service decision.

## A.17 Multimodal intelligence
**Radar ask:** image/audio/video understanding and generation.
**Astrid status: MINIMAL (files, not understanding).** Upload ingestion with sha256 dedupe, photo records, `send_message_with_files` (TESTED: BridgeJvmTest 6 incl. dedupe). No vision, no audio, no TTS/ASR.
**Gap/next:** the radar's own sequencing (§M P3) matches — multimodal is later than streaming/registry work.

## A.18 Agent protocols and interop *(mapped from the in-tree radar master)*
**Radar ask:** MCP; A2A; ACP; AG-UI; A2UI; UCP; AP2 — with the radar's explicit warning: "Verify each protocol's official status, scope, version, and overlaps; don't assume all are equivalent or mature," and §G's warning about acronym collisions (e.g. ACP names two different projects).
**Astrid status: PARTIAL — MCP only.**
- **MCP: BUILT as a client** (see A.6). This is the one protocol Astrid speaks, chosen because it is the one the product actually needs (tools from local servers).
- **A2A, ACP, AG-UI, A2UI, UCP, AP2: ABSENT.** Verified: zero code, no schema, no stubs (grep across the tree). No decision was smuggled in: nothing in the tree pretends to speak these. The AG-UI-shaped need (agent-to-frontend event stream) is already served internally by the radar-Q envelope + StreamRing rather than by adopting a wire protocol.
- **UCP/AP2 are out of scope by product identity** (no commerce surface), and AP2's radar note ("high-risk domain, investigate security and governance") matches the deny-by-default posture: payments would be External risk + approval, which the gate supports but nothing uses.
**Gap/next:** next protocol candidate is AG-UI *or* exposing Astrid's own tools over MCP server role — both would ride the existing envelope; neither is started.

## A.19 Security, trust and governance
**Radar ask:** least privilege, approval gates, injection defense, secret vault, sandboxing, audit, kill switch, retention.
**Astrid status: BUILT (the strongest axis).** Deny-by-default permission matrix; RiskGuard argument refinement; path confinement with symlink resolution; hooks that can block before execution; approvals with 120 s denial timeout and notification path; shell sandbox with kill-on-timeout; keyRef (keys live in env vars, `validate()` rejects inline keys; keyless lane omits the Authorization header — TESTED); receipt redaction (200 chars + secret-key blanking) applied at every receipt boundary and now at envelope persistence (BUILD 1: redact at rest). Audit trail: events table + jsonl + LiveTrace. Kill switch equivalent: `stop_turn()` + cancellation flag (TESTED `cancel_during_a_slow_stream_ends_the_turn`).
**Gap/next:** prompt-injection defense is implicit (tool outputs are data; text protocol parses only fenced JSON) but not systematic; the radar's red-team item is unstarted.

## A.20 Evaluation and observability
**Radar ask:** benchmarks, traces, metrics, reproducibility, replay, contamination checks.
**Astrid status: BUILT (local).** `eval` harness (AnswerRegex/FileContains/ToolUsed, honest reporting), `doctor` live health report, `net_selftest` per rung, receipts + audit table + LiveTrace screen, Diagnostics (crash files, watchdog, exit info) on Android, event replay (BUILD 1). The Rust+Kotlin suites are themselves the regression layer: 56 Kotlin tests + every Rust crate tested (counts per audit rows). Not built: dashboards, distributed tracing, benchmark-contamination checks.
**Gap/next:** time-to-first-token and per-rung latency are the two observability metrics the ladder already touches and could record (usage channel).

## A.21 Self-improvement and adaptation
**Radar ask:** self-critique, optimization loops, staged rollout — "keep changes gated and independently tested."
**Astrid status: ABSENT (deliberate posture, not an oversight).** No self-modifying path exists; the closest mechanism is the skills/project-override rank, which is human-authored. Given deny-by-default governance, adding self-improvement would require the radar's own gating (sandbox + staged rollout + rollback) to exist first. Rollback runbooks exist for releases (`ROLLBACK-0.2.1.md`), which is the substrate such gating would need.

## A.22 Android-specific systems
**Radar ask:** services, WorkManager, lifecycle recovery, notifications, accessibility, on-device inference.
**Astrid status: PARTIAL (service/notifications/diagnostics BUILT).** Foreground TurnService with declared specialUse subtype (TESTED manifest assertion), START_NOT_STICKY, approval notifications answerable from the shade, WorkManager TaskWorker, Diagnostics (crash + watchdog + exit info), offline agent as the on-device fallback lane. Not built: accessibility service, MediaProjection, on-device model inference (LiteRT/MediaPipe/ML Kit — none present), camera/mic.
**Gap/next:** on-device inference would enter as a local rung (`is_local() = true`) — the ladder already models it.

## A.23 Linux/Desktop systems *(mapped from the in-tree radar master)*
**Radar ask:** desktop agents, GUI automation, file/terminal agents, process management, desktop notifications, environment adapters.
**Astrid status: PARTIAL — the desktop surface is the TUI/CLI, not a GUI agent.**
- **BUILT:** the Rust workspace IS the Linux/desktop product: `astrid` binary (TUI default; `ask`, `eval`, `doctor` headless), themed ratatui transcript with receipt cards, streaming deltas and approval flow (`astrid-tui`, 7 palettes), hooks as real processes (10-event contract), `.astrid/events.jsonl` persistence, filesystem/terminal tool surface with confinement. All of it runs headless on Linux — this build's release cdylib, bindgen and full test suites execute on Linux in a sandbox.
- **MINIMAL:** desktop notifications — the TUI surface renders narration/approvals in-band; there is no freedesktop notification daemon integration.
- **ABSENT:** GUI/window/accessibility automation, browser automation, package/process management, X11/Wayland adapters. Same deliberate cut as A.16 (`docs/PORT-MAP.md` Cut table).
**Gap/next:** the honest reading of the radar ask for this project is "desktop *agent* runtime" — which is built — not "desktop *automation*" — which is cut.

## A.24 Cross-device and distributed agents *(mapped from the in-tree radar master)*
**Radar ask:** device/agent discovery, auth, capability negotiation, shared registry/memory, task delegation, state sync, revocation.
**Astrid status: ABSENT.** Verified: no discovery, no network agent protocol, no shared registry, no sync layer. Each device's state is local (Android: SQLite `astrid.db`; desktop: markdown memory + SQLite + jsonl). The only cross-surface channel today is the shared git history and the identical Rust core compiled for both targets — "same brain, two bodies, no spine between them." The radar places this at P4 (§M) and Astrid's own roadmap agrees: nothing here is pretended.
**Gap/next:** if ever started, the radar-Q envelope's `run_id`/`agent_id`/`parent_agent_id` fields and the replay API are the natural wire vocabulary — that is exactly why they were made device-neutral in Build 1.

## A.25 Cloud, edge and local inference
**Radar ask:** local runtimes, hybrid routing, quantization, model serving.
**Astrid status: PARTIAL (hybrid routing without a local runtime).** The ladder models local vs cloud rungs (`is_local()`, `local_only` config, `local-only-blocked` honest summary), and the offline agent keeps the system useful with zero network — but the offline lane is pattern-composed, not a local LLM. No Ollama/llama.cpp/LiteRT integration; no quantization concerns.
**Gap/next:** a local OpenAI-compatible rung (e.g. a localhost endpoint) would be config, not code — `set_provider` already accepts any base_url.

---

## Radar-K and radar-Q — implemented this build

- **§Q normalized event envelope → BUILD 1.** The radar's 15-field envelope (event_id, sequence, run_id, task_id, agent_id, parent_agent_id, step_id, timestamp, provider, model, event_type, channel, visibility, payload, terminal) and its 14 channels (answer, status, activity, narration, reasoning_summary, tool, audio, transcript, media, source, usage, state, error, custom) are now a real type: `astrid-core::envelope::RadarEnvelope` + `Channel`. Astrid's 14-event taxonomy events are folded into envelopes at the two audit drains and at `append_event`, persisted in `envelope_events` (redacted at rest — §Q's "enforce permission and redaction before persistence"), stamped with `current_run`, and replayable via `replayFrom`. Multimodal channels (audio/transcript/media/source) exist in the type because §Q defines them; nothing emits them yet — the type is the honest scaffold, not a claim.
- **§K capability registry schema → BUILD 1.** `astrid-core::registry::build_registry()` produces entries carrying the radar-K fields Astrid can fill truthfully (id/name/category/description, implementation module and entrypoint, platform, permissions/risk classification, local/offline behavior, availability/health state, enabled state, update timestamp, tests) and leaves the fields it cannot measure honestly empty rather than invented. Statuses come verbatim from `docs/audit.md`. Exposed end-to-end: `capabilities()` FFI + the Capabilities screen.

## Sections of the radar not restated here

Radar B.26–36 (streaming), C (model radar), D (framework scouting), E/F (platform checklists), G (protocol radar), H/P (source directories), I/J (templates), L (pipeline), M (roadmap), N (operating procedure), O (objective) are research programs, not claims about this codebase. Two touchpoints worth fixing in place: **B.26–36** map onto the existing stream surface (ring, envelope, TurnStream folding — see A.10/A.20 and audit rows 34/36), and **M P0** ("Unified capability registry", "Normalized stream event envelope") is exactly what Build 1 delivered.
