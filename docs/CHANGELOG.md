# Changelog

## 0.2.1 (versionCode 2010) — Build 1: capability radar integration

The radar master (§Q normalized event envelope, §K capability registry) becomes code, and the project gains an honest self-report.

- **radar-Q envelope (astrid-core `envelope.rs`)**: the 15-field normalized envelope (event_id, sequence, run_id, task_id, agent_id, parent_agent_id, step_id, timestamp, provider, model, event_type, channel, visibility, payload, terminal) with all 14 radar channels (answer, status, activity, narration, reasoning_summary, tool, audio, transcript, media, source, usage, state, error, custom); `redact_text` / `redact_payload` reuse the receipt redaction rule (200-char truncation, secret keys blanked).
- **radar-K registry (astrid-core `registry.rs`)**: `build_registry()` emits capability entries with TRUE statuses taken from `docs/audit.md`; fields the code cannot measure are left empty, never invented.
- **Persistence (astrid-ffi `store.rs`)**: `envelope_events` + `capabilities` tables; `append_envelope` redacts at rest; `replay_from` resumes from an arbitrary sequence.
- **Bridge (astrid-ffi `lib.rs`)**: envelopes are stamped with `current_run` and written by both audit drains and `append_event`; new FFI surface `capabilities()`, `replayEnvelopes(since)`, `envelopeCount()`; registry synced from core at boot.
- **Android**: Capabilities screen (drawer → Settings group) renders the live registry: what is built, what is partial, what is absent — the app reports itself honestly.
- **Versioning**: `versionCode = minor*1000 + build*10 + fix` (0.2.1 → 2010); versionName stays verbatim from the VERSION file.
- **Docs**: `docs/audit.md` (36 evidence-backed features), `docs/radar/decisions.md` (radar A.1–A.25 mapped; 18 agent protocols, 23 Linux/desktop, 24 cross-device mapped from the real radar master after the lost draft had to flag them UNMAPPED), `docs/radar/assessments/TEMPLATE.md`, and the radar master itself committed in-tree at `docs/AGENTIC_OS_CAPABILITY_RADAR_MASTER.md` (sha256 b35574e2…, byte-identical to the source).
- **Rollback**: `docs/ROLLBACK-0.2.1.md`.

## 0.1.x line (summary — details in git history and docs/)

- **0.1.6.2** — the turn streams to the screen (TurnStream: THINKING block, tool cards, narration, never-wait-blind status line) + four hermetic-infrastructure test fixes.
- **0.1.6.1** — safe rebuild after the 0.1.6.0 rejection: Diagnostics (crash files, watchdog, exit info), cold-start matrix on old configs.
- **0.1.6.0** — MCP server management end to end (rejected by the user's device; lives on the `phase6-mcp` branch, re-landed safely in 0.1.6.x line via main).
- **0.1.5.1** — lock-free approval surface (approval readable/answerable mid-turn), notification rationale asked once, foreground-service crash hardening.
- **0.1.5** — first streaming build (SSE, thinking deltas, paced reveal).
- **0.1.4–0.1.4.2** — identity lane, gate labels, foreground TurnService, audit drain discipline.
- **0.1.0–0.1.3** — core runtime: 14-event taxonomy, five-verb memory, provider ladder, tools pipeline, hooks, workforce, TUI (see `docs/PORT-MAP.md` for what was deliberately cut).
