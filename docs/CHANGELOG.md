# Changelog

## 0.6.4.2 (versionCode 60402) — the unload wins against a zombie generation

The 0.6.4.1 device run ended with the unload never firing: the UI hid
mid-prefill, `onStop` called it, and it queued behind the engine lock to wait
for the in-flight generation — a turn nobody was watching anymore, minutes
from finishing on a phone. lmkd took the process while the weights were
still resident: the exact death 0.6.4.1 was written to stop.

- **The abort flag goes up first.** `unload_all_engines()` raises each
  engine slot's abort flag BEFORE waiting for its mutex. A live generation
  polls its sink at every 64-token prefill-chunk boundary and every decoded
  token, so it steps out at the next boundary instead of running to the
  end. The weights go back promptly, and the process survives to serve the
  next turn.
- **An abandoned receiver stops the engine on its own.** The sink now
  returns whether to continue (`on_delta` on `TextGen` returns a bool): a
  closed channel — the ladder's first-token timeout drops the receiver and
  slides on — reads as "stop" with no unload involved. The slot is free the
  moment the UI hides.
- **Verified on device** (evidence run on an API-35 emulator, build 60402):
  HOME pressed mid-prefill → the zombie aborted at its next chunk boundary →
  `local.model.unloaded ("ui hidden")` in the Live trace → PSS 543 MB →
  89 MB → the process stayed alive at +30 s/+90 s/+270 s and after
  relaunch, and answered the next turn.
- Verified: Rust workspace 366/0 — the 0.6.4.1 wait-behind-the-lock
  guarantee is retired and replaced by the two 0.6.4.2 contract tests
  (unload aborts a live generation and takes the weights back; an abandoned
  receiver stops the generation on its own). Android JVM 195/0 (the policy
  layer is untouched).
- Release automation: a `Release` workflow cuts the release when VERSION
  changes on main — tags the version, builds the arm64 release APK (stable
  rust + a selective NDK r27c extract + gradle, the same path the
  field-test APKs used), and publishes it with the notes from
  `docs/RELEASE-<version>.md` and the APK's sha256.

## 0.6.4.1 (versionCode 60401) — the weights go back when the phone looks away

The 0.6.4 field report (real phone, build 60400) had no crash and no ANR — but
4 of the last 5 exits were still lmkd taking memory back. The process outlived
the user's swipe by five minutes with the on-device model resident, and died
to the killer as a cached app holding 270 MB–1.1 GB nobody was using.

- **onStop releases the weights.** The trim callback is a courtesy the killer
  does not always pay a cached process; the lifecycle is guaranteed. A live
  turn finishes first (each engine drops under its own mutex), the next local
  turn reloads (~10 s once), and a backgrounded Astrid costs nothing.
- **Every resident engine, not just the configured path.** Switching models
  used to strand the replaced rung's weights in the process-wide engine map
  for the life of the process. `unload_all_engines()` clears the whole map;
  `install_local_model` / `remove_local_model` call it the moment the config
  points elsewhere.
- **The drop is an event.** `local.model.unloaded` + the reason ("ui hidden",
  "memory complete", …) lands in the Live trace, so the next field report
  shows the release with a timestamp.
- **The policy is one testable place.** `LocalModelMemoryPolicy` (foreground:
  desperate trim levels only; hidden UI: always) is pinned by JVM tests, and
  `unload_local_model()` with nothing resident is a verified no-op that never
  throws — it now fires on every backgrounding.
- Verified: Rust workspace 365/0 (two new provider tests: the stranded-rung
  regression, the unload-waits-for-a-live-turn guarantee; one new ffi test),
  Android JVM 195/0 (three policy tests, one bridge smoke test).

## 0.6.4 (versionCode 60400) — the on-device turn stops killing the process

The report from the phone said `LOW MEMORY`, four times, not a crash. The
model was fine: the *prompt* was the problem. A chat turn handed the engine a
3,000-token prompt, and one forward pass over it asks candle for the whole
attention matrix — `[heads, seq, kv_seq]` in f32, twice (scores, then softmax)
— which on a 1.5B model is well over a gigabyte of transient on top of the
1.6 GB of weights. The low-memory killer ends the process; the user sees a
dead phone. The "Test this model" button never showed it because its prompt is
twenty tokens.

- **Prefill is chunked.** The prompt is fed 64 tokens at a time; the KV cache
  carries the state across slices, so the logits are identical and the peak
  memory is a few tens of MB instead of gigabytes. This is the fix for the
  kill.
- **The prompt is sized to the model's context, tools included.** The budget
  used to account for the system prompt only, then append the tool menu on
  top; 28 builtins serialise to ~10k characters (~2.5k tokens), which is most
  of a 4k context before a single turn is in it. The engine then trimmed the
  front of the tokens — the system prompt and half a JSON schema. Now one
  budget covers system + menu + transcript, the menu is trimmed from the last
  tool down (and dropped entirely when it cannot fit), and the user's question
  always survives. A 4k context gets ~10.7k characters, capped at 24k.
- **The weights are given back when memory is tight.** `onTrimMemory` at
  `RUNNING_CRITICAL` or above unloads the model on a worker thread; the next
  turn pays the load. Being killed while the user is in another app is worse
  than a slow first token.
- **The test reports the rate.** "2 tokens in 14.9s (0.1 tok/s) · too slow for
  chat on this phone" says what the number means. A 1.5B model on a phone is
  ~1 tok/s, so a 150-token answer is minutes; the 360M model is the one to
  chat with.


## 0.6.3 (versionCode 60300) — the browser tools become opt-in

- **The five `browser_*` tools are no longer in the tool list by default.**
  0.6.2 put them in front of every model on every phone at boot. A device where
  the WebView misbehaves can take the process with it, and five tools are not
  worth a crash mid-chat. The group is now off until Settings → Browser runs
  the device check (create the WebView, open the devtools socket, answer a CDP
  command) and the user turns it on. Everything else — 28 builtins, the same
  prompt as 0.6.1 — is unchanged.
- **`browserToolsEnabled` / `setBrowserToolsEnabled` / `toolNames` on the
  bridge.** The flag lives in the `kv` table (`browser.tools_enabled`), is read
  when the session is built, and a toggle rebuilds the core so the menu
  matches without a relaunch.
- **A failed attach can no longer kill the app.** `BrowserRuntime.attach` and
  the boot call site are wrapped: a device that cannot register the callback
  keeps its 28 builtins and records why in `lastError`, which the new Settings
  row shows.
- **Settings → Browser** shows the tool count, the engine state, the last
  engine error, and the probe result (CDP, WebView version, domains). "Turn
  browser tools on" refuses until the probe has answered.


## 0.6.2 (versionCode 60200) — the browser becomes a tool

- **Five browser tools, through the same pipeline as every other tool.**
  `browser_open` (External, allowed), `browser_observe` (Safe, allowed),
  `browser_screenshot` (Medium, allowed), `browser_act` (Write, **asks**) and
  `browser_close` (Medium, allowed). Each one gets the eight gates, a receipt
  pair, the audit log and a risk class the gate can read.
- **Two verbs joined the seam.** `observe` reads the open page without
  reloading (a reload can resubmit a form) and `close` drops the session's
  cookies, storage and page. Both crossed `BrowserHost`, the UniFFI callback
  interface and the Kotlin runtime; the Kotlin bindings were regenerated.
- **The browser group is registered only when an engine is attached.** A build
  with no WebView — the TUI, or a phone whose WebView refused the debug socket
  — still reports 28 tools instead of advertising a capability it cannot
  serve. The Android app reports 33.
- **Boot stays cheap.** Attaching the host stores a context and a callback; the
  WebView is created by the first browser call, so a device that never browses
  never pays for one.
- **A turn can answer from a page.** The acceptance test runs a real turn
  against a mocked model: the model calls `browser_open`, the engine is asked
  for exactly the URL it named, the page text reaches the tool result, and the
  receipt says `External`. Eleven new `astrid-tools` tests cover rendering,
  the refusal of loopback targets before the engine is touched, the single
  approval a click raises, and the denial that never reaches the engine.
- **`browser_act` asks on every click** until perception carries a trustworthy
  accessible name (P2). One extra tap, not a wrong one.


## 0.6.1 (versionCode 60100) — the smoothness pass, and the browser's foundation

- **Streaming stopped being quadratic.** The answer is no longer re-parsed as
  markdown on every delta (`MarkdownStream` reuses the blocks a blank line has
  closed and parses only the tail); deltas are collected per envelope and
  written once; and only the section that changed recomposes, not the whole
  live bubble.
- **The transcript follows the stream** and stops following when you scroll up.
- **Narration fades in**, the thinking block follows its newest line and hugs
  its content, and the status clock ticks without a state change.
- **The poller idles at 180 ms** when no events arrive, 60 ms when they do.
- **Browser sandbox P0**: `BrowserHost` seam, WebView/CDP engine, navigation and
  irreversible-action policies, device test. No browser tool in the pipeline
  yet — see `docs/RELEASE-0.6.1.md`.

## 0.6.0.1 (versionCode 60001) — the audit, run on the code

- **The audit log is bounded.** `events` and `envelope_events` keep their
  newest `EVENT_CAP` / `ENVELOPE_CAP` rows, pruned on the same connection every
  `PRUNE_EVERY` writes. A phone that runs for a year no longer grows its
  database without limit.
- **The database is not backed up to the cloud.** `allowBackup="false"` plus
  data-extraction rules that exclude every domain from `cloud-backup`
  (device-to-device transfer is kept). Provider keys are stored in plaintext
  in the SQLite `kv` table — with Android's default, that file was going to
  Google Drive.
- **Four known vulnerabilities removed.** serde_json 1.0.154 → 1.0.157 (stack
  overflow parsing untrusted JSON — every provider response and tool argument
  goes through it), url 2.5.8 → 2.5.9, and the yanked serde 1.0.229 /
  pin-project-lite 0.2.17 are gone. `cargo audit` now runs in CI.
- **The mobile core stopped depending on a terminal UI.** `ApprovalBridge`
  lives in `astrid-core` now; the TUI is an optional feature of the `astrid`
  crate and `astrid-ffi` builds it with `default-features = false`. ratatui,
  crossterm and lru (two unsoundness advisories) leave the phone's dependency
  graph.
- **Tests: 292 Rust, 167 Kotlin, 0 failures.**

## 0.6.0 (versionCode 60000) — the GitHub write path, run for real

- **Five pull request tools.** `github_pr_view`, `github_pr_files`,
  `github_pr_review`, `github_pr_update`, `github_pr_merge`. Reads are
  External; the three writes are Write, so the approval gate asks every time.
  A review event is limited to APPROVE / REQUEST_CHANGES / COMMENT and a
  non-approval review needs a body. A merge GitHub declines is reported as
  "was not merged: <its message>", not as success. The registry is 28 builtins.
- **The loop ran against api.github.com.** `live_pr_loop_works_end_to_end`
  (ignored by default) created branches, wrote a file, opened a PR, read it,
  listed its files, reviewed it, edited it and merged it in 11 s, then deleted
  both branches. The default branch was never touched.
- **Two flakes fixed.** The session fake stopped reading at the headers and
  replayed phase 1 whenever TCP split the body off; it now reads the declared
  body. The dream dedupe test now pins the planted page one second later
  instead of relying on a second-precision tie-break.
- **Retry on the interrupted-turn banner** — the request the dead turn was
  running is offered back, explicitly, beside Dismiss.
- **CI** — `.github/workflows/ci.yml` runs both suites on every push and PR.

## 0.5.0 (versionCode 50000) — the field report, answered

- **The problem report says whether anything crashed.** Every exit line
  carries plain English ("was reclaimed by the system under memory pressure —
  not a crash", "was swiped away by you — not a crash"), and a verdict line
  counts the real faults over the last five exits. The About screen shows it.
- **A turn killed with the process is announced.** A turn start writes
  `diagnostics/turn-in-flight.txt`, cleared when the turn ends. If the process
  dies first, the next launch says so once in the chat ("Astrid was stopped at
  00:48:36 while this turn was running. The turn did not finish.") and the
  report names it.
- **Phase 3 got its test.** `TurnNotifierTest` proves nothing is posted in the
  foreground, the channel is LOW importance, and long answers are truncated to
  one line. 0.4.0's honesty pass (read-only shell free, missing program named,
  quoted paths resolved) is listed in `docs/RELEASE-0.4.0.md`.

## 0.2.7 (versionCode 2070) — on-device model quality

- **Answers read as answers.** Model replies are markdown (`**bold**`,
  headings, lists, quotes, fenced code, links) and were painted raw, asterisks
  and hashes included. `ui/Markdown.kt` renders block structure and inline
  spans in both the transcript and the live streaming bubble; streaming
  half-written markdown degrades to literal text instead of crashing.
- **No more looping paragraphs.** Tiny models (360M–0.5B) repeated the same
  sentence until `max_tokens`. The local decoder now applies a repetition
  penalty (window 96 tokens, factor 1.15) to a copy of the logits before
  sampling, so the model's own state is untouched. A 360M model now writes a
  coherent intro and a list instead of one paragraph five times.
- **"Test this model" is honest.** Only the model the ladder will actually ask
  can be tested; the button reports the real error (missing file, unreadable
  GGUF) instead of a generic failure, and an installed-but-inactive model says
  so. Removing a model is visible, and when the OpenHands backend is answering
  the section says the on-device model is never asked and offers to switch back
  to the native agent.
- Downloads are explicit (a tap starts them, with live progress and resume),
  and the file is read in place from app-private storage.

## 0.2.6 (versionCode 2060) — on-device models

- **Tiny models that run on the phone.** Settings → Providers → *On-device
  model* downloads a quantized GGUF and runs it in-process (candle, pure Rust —
  no server, no network after install, no account):
  - **SmolLM2 360M Instruct** (Q4_K_M, 271 MB, ~600 MB RAM)
  - **Qwen2.5 0.5B Instruct** (Q4_K_M, 491 MB, ~1 GB RAM)
- The download resumes after a dropped connection (`Range` + `.part` file),
  shows live progress, and the core reads the files in place from app-private
  storage. Removing the model frees the space.
- Once installed the rung is `on-device`: tried **first** in the ladder, marked
  `ON THIS PHONE`, and it speaks the **text tool protocol** (one JSON block per
  reply), because a 360M–0.5B model cannot emit OpenAI `tool_calls`.
- The rung **streams tokens**: the ladder commits on a rung's first stream
  item, so the local engine forwards each decoded fragment instead of one late
  reply — text appears as it is generated, and a long answer no longer trips
  the first-token timeout.
- Works offline end to end: no provider key, no network permission needed for
  the turn itself. The TUI gets the same rung via `[providers.local]`
  (`model_path`, `tokenizer_path`, `n_ctx`, `max_tokens`, `temperature`).
- Honest limits: best for chat, summaries and single commands; multi-step tool
  use is unreliable at this size. Generation is CPU-bound (a few tokens per
  second on a phone).

## 0.2.5 (versionCode 2050) — OpenHands runs the app's model

- **OpenHands uses the app's provider**: leaving **Model ID** empty in
  Settings → Backend copies the model, LLM key and endpoint from
  Settings → Providers (your own provider first, else the first built-in rung)
  and sets `openhands.llm_base_url`, so the agent server calls the same model
  the app already uses. A typed model keeps your own key and the server's
  endpoint routing.
- The Android switch no longer requires a model id or an LLM key when a
  provider is configured; the error names both ways forward.

## 0.2.4 (versionCode 2040) — optional session key

- **OpenHands without a key**: an agent server started without
  `OH_SESSION_API_KEYS_0` accepts unauthenticated calls, so the session key is
  now optional end to end — config validation, the REST client (the header is
  omitted, never sent empty) and Settings → Backend. Switching with empty key
  fields succeeds; a key is still written to a `0600` file when one is given,
  and a server that does require one answers 401 with its own message.
- **Settings → Backend** says when a key is needed, and the current-runtime
  card no longer reports a missing key as a fault.

## 0.2.3 (versionCode 2030) — OpenHands backend

- **Backend switch**: `[agent] backend = "openhands"` replaces the native turn
  loop with an OpenHands agent server (`astrid-openhands` REST bridge). The
  server owns tools, skills, MCP servers and plugins; Astrid keeps the TUI,
  event log, memory, hooks and receipts. See `docs/OPENHANDS-BACKEND.md`.
- **Config**: `AgentConfig.backend` (`native` default, `openhands`), new
  `[openhands]` section (server URL, env-var names for the session and LLM
  keys, model, workspace, tools, skills, plugins, MCP pass-through, timeout,
  poll interval, max iterations, confirmation policy). `AgentConfig.skills` is
  now `Vec<PathBuf>`.
- **Event mapping**: OpenHands `MessageEvent`/`ActionEvent`/`ObservationEvent`/
  `AgentErrorEvent`/`ConversationErrorEvent` map onto Astrid events;
  `/tools`, `/skills`, `/mcp`, `/plugins` and `/providers` report that
  OpenHands owns those surfaces, and the TUI rail says so.
- **Doctor**: `astrid doctor` probes `GET /server_info` with the session key in
  OpenHands mode and reports a missing env var instead of a native MCP check.
- **TUI**: the rail names the backend and splits `agents · skills · plugins` /
  `managed by OpenHands`; the status bar carries an `OPENHANDS` badge, the
  header spinner rests when idle, and long provider/MCP lines are truncated.
- Tests: `astrid-openhands` mock-server integration (create → send → poll →
  map); full workspace green.

### Repository review fixes

- **Security**: the shell sandbox guard rejects absolute paths, `..`, `~`, `$PWD`, `$(…)` and backtick escapes, and resolves symlinks before the containment check; pipe-to-shell detection also covers python/perl/ruby/node; plugin and MCP tool risk can be raised by config but never lowered below High; provider keys are runtime-only (`serde(skip)`, redacted `Debug`) and never accepted from `config.toml`.
- **Reliability**: an SSE stream that ends without `[DONE]` fails the turn instead of returning partial text as final; MCP pending requests are dropped on EOF, send failure and timeout; `remember` upserts by topic+kind; model-supplied recall `k` is clamped to 50; web-fetch redirects are bounded to 3 hops and http/https.
- **FFI/UI**: agents, skills, plugins, MCP report, memories, rung health and the permission profile read from caches instead of the core mutex; core attach, `setProvider` and approval resolution run off the Android main thread, with a boot/retry screen instead of a frozen first frame.
- **Honesty**: `TurnOutcome::AwaitingApproval` removed (approvals surface as `ApprovalRequested`); the hook catalog is 9 wired events (`PreCompact` removed) and the docs now match.
- **TUI**: `/mcp` and `/plugins` findings are single-line (the rail wrapped `\n` into "livedemo").
- **Android build**: `AppRoot` imports `androidx.compose.material3` but the module was absent from the dependency list; the debug APK now compiles.
- **Android backend**: Settings → Backend switches between the native agent and an OpenHands agent server. The core now loads the app's `config.toml` at attach (it used to ignore it); session/LLM keys are resolved from an env var or a `0600` key file, and saving rebuilds the core so the choice applies without a relaunch.
- Tests: full Rust workspace green.

## 0.2.2 (versionCode 2020) — Build 2: streaming core + providers

Build 2 turns the streaming surface into observability and closes the audit's documented gaps. Plan: `docs/BUILD-2-PLAN.md` (reconstructed in-tree — the original was lost to the Build 1 rollback).

- **Usage/token telemetry (radar §26/§29, decisions A.20)**: the OpenAI pump parses `usage` chunks (including the `include_usage` chunk with an empty `choices` array) and non-streaming bodies; `ChatResponse`/`LadderResult`/`TurnReport`/FFI `TurnReply` carry it; the completion narration states the receipt in one line — `answered after N model call(s), M tool call(s) · first token in X ms · Y tok`. Rungs that don't report usage stay honestly None.
- **Time-to-first-token, measured by the ladder**: the pre-commit proof consumes the first streamed item, so the session cannot measure ttft — the ladder records rung start → proven first item and the receipt carries it (`TurnReply.ttftMs`).
- **Reasoning-parser parity (audit row 16 caveat RESOLVED)**: the pump accepts `delta.reasoning` alongside `delta.reasoning_content` — providers sending the bare key keep their thinking stream, exactly as `docs/tool-calls-evidence.md` promised since 0.1.6.2.
- **Rung health surfaced**: `health_snapshot()` / FFI `rung_health()` / Settings › Providers health line — consecutive failures, remaining cooldown, last error, refreshed after each self-test; a cooling rung says WHY it would be skipped.
- **Test-suite honesty fixes**: `MultiReplyFake` auto-starts (the three scripted-SSE tests never called `start()` — 300 s "error sending request" stalls), hermetic offline ladders fail loudly in both UI `@Before`s, ChatScreen flips Ready when the turn ends (not when the transcript refresh lands), typingHi waits for the user bubble like it already waited for the reply.
- Tests: astrid 5/0, providers 54/0 (three new Build 2 tests); full Kotlin suite re-run on the final tree.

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
