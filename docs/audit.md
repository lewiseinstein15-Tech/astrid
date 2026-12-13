# Astrid capability audit — Build 1

Audited base: `main` @ 8f7b931 (VERSION `0.1.6.2`) plus the Build 1 capability surface (radar-Q event envelope, radar-K capability registry, Capabilities screen). This audit is the source of truth for `docs/radar/decisions.md` and for the statuses the capability registry ships (`build_registry`) — the app prints statuses from here, so nothing here may be aspirational.

Rules used:
- A feature is listed only if its code path exists in this tree; file paths are cited.
- TESTED names executable tests (Rust `#[test]` fn names / Kotlin test methods) or direct code-path evidence.
- Where documentation and code disagree, the caveat is stated on the row and the code is what counts.
- Nothing was copied from README claims without a code check. The README status section is stale (still says v0.1.0 with "MCP client" on the roadmap); MCP shipped in 0.1.6.x. This audit reflects the tree, not the README.

## Core protocols (astrid-core)

1. **Frozen 14-event receipt taxonomy** — `crates/astrid-core/src/events.rs` (`EVENT_TAXONOMY_VERSION = "1.0"`; SessionStarted, SessionEnded, TurnStarted, MessageDelta, ThinkingDelta, NarrationLine, ToolStarted, ToolCompleted, ToolFailed, ToolRefused, ApprovalRequested, ApprovalResolved, HookFired, TurnCompleted). TESTED: `event_roundtrips_with_type_tag`.
2. **Receipt redaction** — same file: strings truncated to 200 chars; any key whose name matches `(?i)(key|token|secret|password|authorization)` is blanked. Contract frozen in `docs/PROTOCOLS.md` §2. TESTED: `redaction_blanks_keys_and_truncates`.
3. **Kernel intent gate** — `crates/astrid-core/src/kernel.rs`: deterministic intent lanes (SmallTalk, CapabilityQuestion, Identity, Task) so greetings, identity and capability questions cost zero provider calls; capability answers are built ONLY from live state handed in by the caller, never hardcoded counts. TESTED: `classification_routes_correctly`, `identity_routes_correctly`, `identity_reply_names_the_agent_and_ladder`.
4. **Hook contract, 9 events** — `crates/astrid-core/src/hooks.rs` (`HOOK_EVENT_COUNT = 9`, wire names `session_start`…`turn_completed`): exit 0 allow / 2 block (stdout = reason) / other warn; spawn failure fails open; env `ASTRID_EVENT`, `ASTRID_SESSION_ID`; registry read from `<data_dir>/hooks.toml`. TESTED: `matcher_semantics`, `exit_code_contract`, `spawn_failure_fails_open`; frozen in `docs/PROTOCOLS.md` §3.
5. **Config with keyRef discipline** — `crates/astrid-core/src/config.rs`: permission profiles ReadOnly/Auto/Full; `key_ref` must be an environment-variable NAME (never the key); `validate()` rejects inline keys; `BUILTIN_LADDER = ["kilo-auto/free", "pollinations", "llm7", "ovhcloud"]`. TESTED: `default_config_roundtrips`, `key_ref_validation_rejects_inline_keys`.
6. **Typed identifiers** — `crates/astrid-core/src/ids.rs`: prefixed unique ids and timestamps. TESTED: `ids_are_prefixed_and_unique`, `timestamp_parses`.

## Memory (astrid-memory)

7. **Five-verb memory protocol** — `crates/astrid-memory/src/protocol.rs` (`PROTOCOL_VERSION = "1.0"`): Remember / Recall / Entity / Synthesize / Forget with envelope errors `E_UNKNOWN_VERB`, `E_BAD_ARG`, `E_NOT_FOUND`, `E_CONFINEMENT`. TESTED: 2 protocol tests.
8. **Markdown store with tombstones + sync ledger** — `crates/astrid-memory/src/store.rs` (pages under `notes/|entities/|summaries/`, frontmatter, `forget` tombstones — content is never deleted) and `manifest.rs` (sha256 sync manifest). TESTED: 4 store tests + 4 manifest tests.
9. **Hybrid retrieval** — `crates/astrid-memory/src/search.rs`: BM25-lite + recency + exact-phrase retrieval fused with RRF; per-stage scores are exposed, not hidden. TESTED: 6 tests.
10. **MemoryKernel as the only door** — `crates/astrid-memory/src/lib.rs`: open / remember / recall / entity / synthesize / forget / verify / page_count / list_pages; nothing else touches the store. TESTED: 11 lib tests.

## Workforce (astrid-workforce)

11. **Curated roster** — `crates/astrid-workforce/src/roster.rs`: 12 agents across 5 divisions bundled via `assets/roster.toml`; lookup by id and by capability. TESTED: `bundled_roster_shape_is_12_agents_5_divisions` (+2).
12. **Skills index with progressive disclosure** — `crates/astrid-workforce/src/skills.rs`: 8 skills compiled into the binary; a project may add `<data_dir>/skills/<name>/SKILL.md`, which overrides a bundled skill of the same name (project rank 100 beats bundled rank 600); `list()` returns metadata, `body()` loads on demand. TESTED: 5 tests.

## Providers (astrid-providers)

13. **Provider ladder** — `crates/astrid-providers/src/ladder.rs` (`ProviderLadder::from_config`): user rungs in config order between the built-in keyless rungs and a permanent trailing offline rung; `rung_summary()` is honest (`configured | unconfigured | local-only-blocked`); `set_ladder` accepts only a hermetic offline-only order. TESTED: 18 ladder tests.
14. **First-token timeout slide** — a rung that hangs slides to the next after `first_token_timeout_secs` (default 30 s; FFI `with_core_timeout`). TESTED: `first_token_timeout_slides_to_the_next_rung`.
15. **Health cooldown + Retry-After** — after 3 failures a rung cools down 30 s (`COOLDOWN_AFTER_FAILURES`, `COOLDOWN_SECS`); `Retry-After` parsed from error text. TESTED: ladder cooldown/slide tests.
16. **SSE streaming with thinking** — `crates/astrid-providers/src/openai.rs`: `stream=true` + `accept: text/event-stream`, pre-flight status check, `data:` pump; `delta.reasoning_content` → Thinking, `delta.content` → Delta; terminal `Final`/`Failed`; providers without SSE keep working via the default `chat_stream` wrapper. TESTED: 10 openai tests incl. `sse_stream_emits_deltas_then_final_with_assembled_tool_calls`, `keyless_lane_omits_authorization_header`. **Build 2: the row-16 caveat is RESOLVED** — the pump reads `delta.reasoning` alongside `delta.reasoning_content` (the doc promised both keys since 0.1.6.2; TESTED: `thinking_falls_back_to_the_reasoning_key`).
17. **Tool-call fragment reassembly** — same file: streamed `delta.tool_calls` fragments re-assembled by index (`BTreeMap<usize, …>`) into complete calls. TESTED: the assembled-tool-calls test above.
18. **Text tool protocol for rungs without native tools** — `crates/astrid-providers/src/protocol.rs`: teaching prompt replaces native tools; exactly one fenced JSON command per reply, must carry a `command` key; `parse_text_tool_call` accepts the last fenced block or a bare trailing object. TESTED: 4 tests + ladder test `text_protocol_rung_gets_the_teaching_prompt_and_no_native_tools`.
19. **Offline agent as a first-class rung** — `crates/astrid-providers/src/offline.rs`: exact-pattern planners (file write, reversed write, read, memory, web search, url fetch, explicit shell) + per-tool answer composer; every receipt it serves is honestly labeled `provider: offline`. TESTED: 14 tests.
20. **Stream pre-commit proof** — the ladder commits to a rung only after the stream proves itself (first item is not `Failed`). TESTED: ladder streaming tests.

## Tools (astrid-tools)

21. **15 builtins behind one registry** — `crates/astrid-tools/src/builtin/`: `fs_read, fs_write, fs_edit, fs_ls, fs_grep` (fs), `shell_run` (shell), `mem_remember, mem_recall, mem_forget` (memory), `agent_delegate, capability_report` (meta), `skills_list, skills_load` (skills), `web_fetch, web_search` (web — the ONLY egress tools, risk External). TESTED per module: fs 9, shell 5, memory 3, meta 2, skills 3, web 8.
22. **One eight-stage pipeline for everything** — `crates/astrid-tools/src/registry.rs` `dispatch()`: unknown check → started receipt → RiskGuard → PreToolUse hooks → permission gate → approval → execute → terminal receipt; builtins, plugins and MCP adapters all flow through it; terminal receipts always paired with started receipts. TESTED: 13 registry tests incl. `receipt_pairing_invariant_over_success_and_denial`, `approval_ask_then_approve_runs_the_tool`, `pre_tool_use_hook_block_refuses_and_fires`.
23. **Risk ladder × permission profiles** — `crates/astrid-tools/src/gate.rs`: profile (ReadOnly/Auto/Full) × risk (Safe/Medium/High/External) matrix; `GateDecision{Allow, Ask, Deny}` with labels; deny-by-default. TESTED: 8 gate tests incl. `the_five_approval_patterns_ask_first`.
24. **RiskGuard argument refinement** — same file: argument-level deny/ask on top of the risk class (e.g. `shell_sandbox_guard`); an Ask from the RiskGuard wins over the profile's blanket Allow. TESTED: gate tests.
25. **Path confinement** — `crates/astrid-tools/src/confinement.rs` `resolve_within`: canonicalize, refuse `..` escape, resolve symlinks, handle missing targets via the deepest existing ancestor. TESTED: 8 tests.
26. **Manifest plugins through the same pipeline** — `crates/astrid-tools/src/plugin.rs`: `plugin.toml` manifests scanned under `<data_dir>`; 15 s timeout; same receipts and risk controls as builtins. TESTED: 4 tests; example at `examples/plugins/wordcount/plugin.toml`.

## MCP (astrid-mcp)

27. **MCP stdio client** — `crates/astrid-mcp/src/lib.rs`: spawn server, `initialize` handshake → `notifications/initialized`, `tools/list`, `tools/call`; honest request timeouts. TESTED: 5 mcp tests incl. `handshake_lists_and_calls`, `request_timeout_is_honest`.
28. **MCP adapters + runtime server management** — `McpToolAdapter` registered into the same ToolRegistry (risk defaults High: external code is untrusted; name collisions skip registration); FFI surface `mcp_servers / add_mcp_server / remove_mcp_server / set_mcp_server_enabled / mcp_probe` backed by the `[mcp]` section of `<data_dir>/config.toml`. TESTED: `adapter_names_and_risk_flow_through` + a REAL probe handshake against `crates/astrid-ffi/tests/fake_mcp_server.py`.

## Agent runtime (astrid binary + astrid-tui)

29. **Composition root + turn loop** — `crates/astrid/src/session.rs`: wires memory, skills, roster, hooks, registry + plugins, MCP clients, ladder, EventPump, approval sink, delegate flow, cancellation flag; slash commands; kernel lanes; `agent_turn()` streams deltas and runs every tool through the registry. TESTED: 4 session tests (`text_protocol_model_still_runs_ls_and_shows_output`, `native_tool_calls_run_and_complete`, `approval_wait_is_visible_as_an_event`, `cancel_during_a_slow_stream_ends_the_turn`).
30. **Narration engine** — `crates/astrid/src/session.rs` `narrate()`: five narration kinds (Ack ✦, Decision ➤, Progress », Finding ◈, Completion ✓) emitted as `NarrationLine`; word-paced reveal (`stream_paced`, ~14 ms, max 150 chunks) for non-SSE answers. Evidence: session.rs + docs/M5-AGENT-OS.md.
31. **Honest evaluation + doctor** — `crates/astrid/src/eval.rs` (`EvalCheck{AnswerRegex, FileContains, ToolUsed}`, report only counts what ran) and `doctor.rs` (live health report: config, memory, tools, skills, providers, hooks). Evidence: eval.rs/doctor.rs + session tests.
32. **Event persistence on desktop** — `crates/astrid/src/eventlog.rs`: appends `.astrid/events.jsonl` and broadcasts to live surfaces.

## Bridge + store (astrid-ffi)

33. **Lock-free approval + direct shell surface** — `crates/astrid-ffi/src/lib.rs`: `approval_pending / approval_request / resolve_approval` answer while the turn loop holds the core mutex (120 s BridgeApproval timeout denies instead of hanging); `shell_command / resolve_shell` classify, ask, deny or run inside `<data_dir>/agent-sandbox` (30 s kill-on-timeout). TESTED: `approval_reads_answer_while_the_turn_holds_the_core_mutex`, `the_shell_surface_asks_denies_runs_and_refuses_outside_paths`.
34. **Stream ring + audit store** — `StreamRing` (cap 800, 1-based seq, drop-oldest + `truncated_before`, deltas coalesced ≤100 ms / 4096 chars, lag emits `stream.lagged`); SQLite `events` audit table (WAL) fed by `event_row` (taxonomy → dotted kinds) and drained by `drain_audit` / `drain_audit_quick`; `.astrid/events.jsonl` on desktop. TESTED: 3 ring tests + `a_turns_audit_rows_are_visible_the_moment_send_returns`.

## Android app (ai.astrid.app)

35. **Foreground turn service + notifications + diagnostics** — `TurnService.kt` (foreground, `FOREGROUND_SERVICE_TYPE_SPECIAL_USE`, subtype "long-running agent turns"), `ApprovalNotifier.kt` (approvals answerable from the notification), `TaskWorker.kt` (WorkManager scheduler → audit rows), `Diagnostics.kt` (crash files, 3 s-block watchdog thread dumps, ApplicationExitInfo on start). TESTED: `TurnServiceTest` 4 incl. `manifestDeclaresSpecialUseServiceWithSubtype`; `DiagnosticsTest` 5.
36. **Live turn streaming UI + full Robolectric suite** — `ui/TurnStream.kt` folds the ring events (`reasoning.delta`, `answer.delta`, `narration_line`, `tool_started/completed/failed/refused`, `approval_requested/resolved`, `turn_completed`) into one growing bubble: THINKING block ("Thinking... N s" → "Thought for N s"), narration lines, TOOL CARDS, streamed answer, never-wait-blind status line. TESTED: `ui/TurnStreamTest` 8 (incl. fake-SSE rung timeout slide + approval popup), `ui/AstridUiTest` 24 (uploads, drawer nav, live trace, scheduler worker, version parity), `ui/InstallAndRunEvidenceTest` 1 (real-PNG evidence capture), plus `ApprovalFlowTest` 5, `BridgeJvmTest` 6, `FakeServerPathTest` 2, `ColdStartOldConfigTest` 4 — 56 Kotlin tests total on the real bridge.

## Android app — Build 2 (v0.2.2): streaming core + providers

37. **Usage/token telemetry on the stream** (radar §26 usage/token streaming, §29 `usage.updated`, decisions A.20's named gap) — `openai.rs` parses per-chunk `usage` (the `include_usage` chunk has an EMPTY choices array and fell through the early continue) and the non-streaming body's usage; `ChatResponse.usage: Option<Usage>`; the session folds it into `TurnReport.usage` and the completion narration states the numbers verbatim: `answered after N model call(s), M tool call(s) · first token in X ms · Y tok`. FFI `TurnReply` gains `usage: UsageRecord?` + `ttft_ms: ULong?`. Rungs that do not report usage stay None — the receipt is honest. TESTED: `usage_chunk_reaches_the_final_response` (openai), `turn_receipt_reports_ttft_and_usage` (session).
38. **Time-to-first-token measured by the ladder** — the pre-commit proof consumes the first streamed item BEFORE the session's fold begins, so only the ladder can measure ttft honestly: `LadderStream.ttft_ms` = rung start → proven first item (connect + send + pre-flight + first token); the receipt and the narration carry it. TESTED: the session receipt test asserts the pacing is real (0 < ms).
39. **Rung health surfaced** (decisions A.20 gap) — `ladder.health_snapshot()` exposes per-rung rolling health (consecutive failures, remaining cooldown, last error — both the `chat()` failure arm and the streaming `note_failure` record the error now); FFI `rung_health()` → `RungHealthRecord`; Settings › Providers renders a health line under each rung (failures / cooldown / last error) and refreshes after every self-test. A cooling rung says WHY it would be skipped. TESTED: `health_snapshot_reports_failures_cooldown_and_last_error` (via the dead-rung slide to offline).
40. **Fake-server + UI-honesty fixes from the full-suite baseline** — `MultiReplyFake` starts in its constructor (the three scripted-SSE tests never called `start()`: the request sat in the listen backlog until reqwest's 300 s timeout reported "error sending request" and the rung slid to offline); both UI `@Before`s make the hermetic offline ladder LOUD (a swallowed failure meant real network rungs and 30 s stalls); ChatScreen flips Ready when the turn ENDS, before the transcript refresh (`loadMessages` hops IO and back — the reply could land on screen while `sending` was still true for a frame, the InstallAndRun evidence race, turn 2); typingHi waits for the user bubble on the same refresh the reply got.

## v0.6.0 — the pull request loop, proven against the real API

41. **PR tools: view, files, review, edit, merge** — `crates/astrid-tools/src/builtin/github_pr.rs`: `github_pr_view` / `github_pr_files` (External), `github_pr_review` / `github_pr_update` / `github_pr_merge` (Write, so the gate asks every time). `event` is limited to APPROVE / REQUEST_CHANGES / COMMENT and a non-approval review must carry a body; `state` to open/closed; `method` to squash/merge/rebase; a merge answers honestly — a 200 with `merged:false` is reported as "was not merged: <GitHub's message>", not as success. TESTED: 4 unit tests (event, missing reason, empty update, bad method/number/repo) + `live_pr_loop_works_end_to_end` (ignored by default).
42. **The write path ran against api.github.com** — not a fake: `live_pr_loop_works_end_to_end` created two branches, wrote a file, opened a PR, read it back, listed its files, submitted a review, edited the body, merged into a throwaway base branch and deleted both branches. The default branch was never touched. Result: 1 passed in 11.21s; residue is one closed PR (#1).
43. **CI** — `.github/workflows/ci.yml`: the Rust workspace and the Android unit tests on every push and PR, with the host core built for Robolectric because the `.so` files are build outputs and not in git. The one test that fetches a live URL is skipped by name so a network hiccup never reads as a broken diff.
44. **The dead turn can be retried** — `Diagnostics.interruptedRequest` returns the request the marker recorded; the chat banner offers Retry (explicit consent — the turn may have had side effects) beside Dismiss. TESTED: `theDeadTurnsRequestComesBackSoItCanBeRetried`, `InterruptedTurnTest` asserts both buttons.

## v0.6.0.1 — the audit, run on the code

45. **The audit log is bounded** — `crates/astrid-ffi/src/store.rs`: `events`
    and `envelope_events` are pruned to `EVENT_CAP` / `ENVELOPE_CAP` rows
    (20 000 each) at open and then every `PRUNE_EVERY` (2 048) writes, on the
    same connection; the open also runs `wal_checkpoint(TRUNCATE)` so the space
    returns to the filesystem instead of sitting in the WAL. A phone that runs for a year keeps the newest rows and a database
    that stays small, instead of growing by a few MB a month forever. TESTED:
    `the_audit_log_is_bounded_and_keeps_the_newest_rows` (writes past both caps,
    then asserts the count and that the newest row survived).
46. **The database is not backed up to the cloud** — `AndroidManifest.xml`
    `android:allowBackup="false"` plus `res/xml/data_extraction_rules.xml`
    (Android 12+: every domain excluded from `cloud-backup`) and
    `res/xml/backup_rules.xml` (Android 11-). Device-to-device transfer is
    still allowed, because moving your data to your own new phone is the point
    of a transfer. The reason is concrete, not theoretical: provider keys and
    the LLM session key are stored in plaintext in the SQLite `kv` table, which
    lives in `filesDir` — with Android's default that whole file goes to the
    user's Google Drive. TESTED: `BackupPolicyTest` 5 — `cloudBackupIsOff`,
    `theMergedManifestDeclaresThePolicy` (the merged manifest, since
    `ApplicationInfo` does not expose the attribute),
    `theRulesAndroid12UsesExcludeEveryDomainFromTheCloud`,
    `theLegacyRulesSayTheSameThing`, and `theProviderKeyReallyIsInTheDatabaseFile`
    (a canary: it fails the day secrets move out of the plaintext database,
    which is the day the exclusion stops being load-bearing).
47. **No known vulnerability in the dependency tree** — `cargo audit` found
    four (serde_json 1.0.154 ×3 — stack overflow on untrusted `Value`, RawValue
    validation skip, non-UTF-8 error message; url 2.5.8 — stack overflow in
    `Url::origin()` on nested `blob:` URLs). The lockfile now pins serde_json
    1.0.157 and url 2.5.9 (plus serde 1.0.230 and pin-project-lite 0.2.19 to
    leave the yanked 1.0.229/0.2.17). The parse-from-untrusted-input advisory is
    the one that mattered: every provider response and every tool argument goes
    through serde_json. `cargo audit` now runs in CI (`.github/workflows/ci.yml`,
    job `audit`) so the next one is caught on the push that introduces it.
48. **The mobile core no longer depends on a terminal UI** — `ApprovalBridge`
    moved from `astrid-tui` to `astrid-core::approvals` (it is 90 lines of
    tokio, no ratatui), `astrid-tui` re-exports it, and `astrid-ffi` now depends
    on `astrid` with `default-features = false`. The TUI is a feature
    (`tui`, on by default) and the `astrid` binary requires it. Effect: ratatui,
    crossterm and lru (the two lru unsoundness advisories) leave the mobile
    dependency graph; the shipped `.so` was already dead-code-stripped, so the
    size change is 12 KB, but the mobile build no longer compiles ~20 desktop
    crates and the desktop UI can no longer break the phone build.
