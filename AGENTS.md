# AGENTS.md

## Build & test

- Rust: `cargo test --workspace`. One FFI test is network-bound
  (`send_with_files_ingests_links_and_dedupes`, ~3 min); skip it with
  `cargo test -p astrid-ffi --lib -- --skip send_with_files_ingests_links_and_dedupes`.
- Single crate: `cargo test -p astrid-tools` (fast, hermetic).
- Android: `cd android && ./gradlew testDebugUnitTest` with
  `JAVA_HOME=/usr/lib/jvm/java-21-openjdk-amd64 ANDROID_HOME=/opt/android-sdk`.
  Robolectric loads the host cdylib through JNA: copy
  `target/release/libastrid_ffi.so` to `android/app/src/test/natives/` first.
  The suite forks a JVM per test class (`forkEvery = 1`): the bridge is a
  process-wide singleton holding a real core (SQLite, Tokio threads, a 120 s
  approval wait), and one class leaving a turn pending poisoned the next.
  Tests that switch the ladder must hand `offline` back in `@After`; the
  cold-start matrix deletes `astrid.db` between variants for the same reason.
  Compose state must be folded on the main thread — poll the ring on
  `Dispatchers.IO`, then `foldTurnStream` on Main (folding on a worker threw
  `CalledFromWrongThreadException` from Robolectric's view root).
- `shell_run` gates on the command, not the tool: `RiskGuard::effective_risk`
  drops a strictly read-only line (`ls`, `cat`, `git status`, `find` without
  `-delete`/`-exec`) to `Safe`. Keep the classifier strict — any operator
  (`;`, `&&`, `|`, `>`, `$(`, backtick) means it asks.
- A command whose program is not on PATH is named before spawn
  (`missing_program`): Android has no python, and exit 127 reads as a broken
  tool.
- `resolve_within` strips one layer of matching quotes, because models quote
  paths the way a shell would.
- A turn writes `diagnostics/turn-in-flight.txt` (`Diagnostics.markTurnStart`)
  and deletes it when it ends; the marker is how the app knows the process
  died mid-turn. `InterruptedTurnTest` composes `ChatScreen` with
  `createComposeRule()` — `MainActivity` already called `setContent`, so the
  android-compose rule cannot.
- Compose tests must not wait for transient streaming states: a fake
  provider that answers in tens of milliseconds can start and finish a turn
  between two frames, so `waitUntil { tagExists("chat/live-turn") }` races the
  renderer. Wait for the answer text, then assert the end state.
- The device-flow token needs an explicit `scope=repo`; a missing scope means
  a token that can read public repos only.
- A builtin tool is not shipped until it is in `ToolRegistry::with_builtins`
  *and* re-exported from `builtin/mod.rs`: the code compiles and the tests
  pass either way, but the linker drops an unregistered tool and the model
  never sees it. `registry::tests::the_github_tools_are_actually_registered`
  guards the GitHub set; check the shipped `.so` for the tool name strings
  before publishing.
- The GitHub connector has a live proof, not just fakes:
  `ASTRID_LIVE_REPO=owner/name cargo test -p astrid-tools --lib live_pr_loop -- --ignored`
  drives branch → file → PR → view → files → review → edit → merge through
  `api.github.com` with the tools themselves, merges into a throwaway base
  branch and deletes both branches. It leaves one closed PR as its receipt.
  Run it after touching `builtin/github*.rs`; the unit tests only prove the
  request shape.
- Two flake shapes cost a release cycle, both worth knowing:
  a fake server must read the body (`Content-Length`) before deciding what it
  saw — stopping at `\r\n\r\n` made `spawn_two_phase_sse` replay phase 1
  whenever TCP split the body off; and any test that orders by `created`
  must break same-second ties explicitly, because `ids::now_iso` is
  second-precision and the keeper then falls to an id coin flip.
- CI (`.github/workflows/ci.yml`) runs both suites on push. Do not use
  `android-actions/setup-android`: it still installs the retired `tools`
  package and fails before any test. The runner image ships the SDK; install
  only `platforms;android-36` and `build-tools;36.0.0` with its `sdkmanager`.
  The `.so` files are gitignored, so CI builds the host core for Robolectric
  first. The network-bound FFI test is skipped by name in CI.
- The builtin count lives in three places that must agree: `ToolRegistry::
  with_builtins` (28 entries), the `registry_exposes_names_definitions_and_
  redaction` assertions (`names.len()`, `defs.len()`), and
  `builtin/meta.rs`'s capability report (`Tools (28)`).
- The browser group is the one exception: `with_builtins_and_browser(host)`
  adds `browser_open/observe/act/screenshot/close` only when a `BrowserHost`
  is attached. A test in `registry.rs` pins both counts and the five risk
  classes. Session::new_with_browser is the constructor the FFI uses; plain
  `Session::new` stays host-free.
- The FFI passes the host to the session only when `browser.tools_enabled`
  (kv) is true — attaching is not consent. The flag defaults off because a
  WebView that fails takes the process down natively; Settings → Browser runs
  `browser_probe()` (the P0 device check) and only then offers the toggle.
  `tool_names()` on the bridge is the honest count (28 vs 33).

- Native lib + bindings: the release profile sets `strip = true`, which also
  strips UniFFI metadata. Generate Kotlin bindings from an unstripped build:
  `CARGO_PROFILE_RELEASE_STRIP=false cargo build -p astrid-ffi --release`,
  then `cargo run -p astrid-ffi --bin uniffi-bindgen -- generate --library
  target/release/libastrid_ffi.so --language kotlin --out-dir
  android/app/src/main/kotlin --no-format`.
- Android arm64 lib: set
  `CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=/opt/android-sdk/ndk/<ver>/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android35-clang`
  and put an `aarch64-linux-android-clang` symlink on `PATH` (ring's build
  script looks for the unversioned name); then
  `cargo build --release --target aarch64-linux-android -p astrid-ffi` and copy
  into `android/app/src/main/jniLibs/arm64-v8a/`.
- NDK 29 (`ndk;29.0.14206865`) is installed; `rustup target add
  aarch64-linux-android` is needed once per toolchain. `/workspace` is tight:
  `target/debug` passes 20 GB, so delete it before an arm64 build. The arm64
  build bakes in `VERSION` via `build.rs` — bump the file, rebuild, then
  `assembleDebug`, or the Chat card and the APK disagree.
- `cargo fmt` and `cargo clippy` components are not installed; do not assume them.
- Browser sandbox (docs/browser-sandbox/ARCHITECTURE.md, §12 for status):
  `astrid_core::browser::BrowserHost` is the seam; Kotlin implements it as the
  UniFFI callback `BrowserHostCallback` in
  `android/app/src/main/kotlin/ai/astrid/app/browser/`. Regenerating the
  bindings is now mandatory after touching `crates/astrid-ffi/src/browser.rs`
  (the callback interface changes the generated Kotlin). Generate from the
  **debug** `.so` (`target/debug/libastrid_ffi.so`) — it carries the UniFFI
  metadata and skips the release build. The engine is exercised without a
  device by `FakeDevtools` (a loopback DevTools server) in
  `app/src/test/kotlin/.../browser/`; the only device-only part is the WebView
  itself (`WebViewHost`) and `BrowserEngineDeviceTest`.
- P0 runs the WebView in the app process on purpose: the devtools socket is
  per-process and the callback lives in the main process. Do not "fix" this by
  moving the runtime to `:browser` before P5 — a cross-process runtime needs a
  Binder transport that does not exist yet, and the trait would not change.


### Cutting a release (do not skip step 2)

1. `echo <version> > VERSION` — the format is **`major.minor.phase[.fix]`**, so
   a fix release of 0.6.0 is `0.6.0.1` (code 60001), NOT `0.6.1`: that means
   "phase 1 of minor 6" and burns the next feature phase. `0.6.1` would have
   shipped code 60100.
2. **Rebuild both cores** — `cargo build --release -p astrid-ffi` (host, for the
   JVM tests) and the arm64 cross-build above; copy into
   `android/app/src/main/jniLibs/arm64-v8a/` and
   `android/app/src/test/natives/`. `assembleRelease` does **not** do this.
   0.3.0 shipped an 8 Dec core and reported itself as 0.2.9 because of it.
3. `./gradlew testDebugUnitTest assembleRelease` — the version tests
   (`BridgeJvmTest.coreAnswersThroughGeneratedBindings`,
   `AstridUiTest.versionIsIdenticalInApkCoreAndChatCard`) exist to catch a
   stale core. Treat their failure as a blocker, not a flake.
4. `aapt2 dump badging` the APK and confirm `versionCode` rose. Codes are
   `major*10M + minor*10k + phase*100 + fix`.
5. Publish the release with the APK asset and the `sha256:` line in the body
   (the updater parses it), then download the asset back and compare digests.


## On-device prompt and memory (learned the hard way in 0.6.4)

`LocalEngine::generate_stream` prefills in 64-token slices. Do not "optimise"
that back into one pass: candle allocates `[heads, seq, kv_seq]` f32 twice per
forward (scores, softmax), so a 3k-token prompt asks for ~1.5 GB of transient
on top of the weights and the phone's lmkd ends the process mid-turn. A phone
report of "the app crashed when I pressed send" with `LOW MEMORY` exits is
this, not a segfault.

`prompt_for` sizes the whole prompt — system, tool menu, transcript — to
`prompt_budget(n_ctx, max_tokens)` (3 chars/token, 24k ceiling). The 28
builtins are ~10k characters of JSON, so on a 4k context the menu is trimmed
from the last tool down and may be dropped entirely. Keep the question: the
engine trims tokens from the front when a prompt overflows, which eats the
system prompt first.

`LocalProvider::unload()` (FFI `unload_local_model`) is called from
`MainActivity.onTrimMemory` at `RUNNING_CRITICAL`; the next turn reloads.

The arm64 cross-build needs three things that are easy to lose between
sessions: `PATH=/workspace/toolchain/shim:$PATH`, a `clang` symlink in that
shim (its wrapper scripts exec `$bin_dir/clang`), and
`CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=/workspace/toolchain/shim/aarch64-linux-android-clang`.
Without the linker variable rustc falls back to the host `ld` and fails with
"Relocations in generic ELF (EM: 183)".

## Layout

- `crates/astrid-core` — events/taxonomy, hooks, config, capability registry, envelope.
- `crates/astrid-tools` — tool registry, `gate.rs` (risk + shell guard), `confinement.rs`, builtins.
- `crates/astrid-providers` — provider ladder, OpenAI-compatible SSE.
- `crates/astrid-memory` — markdown memory kernel (five verbs).
- `crates/astrid-mcp` — MCP stdio client.
- `crates/astrid-openhands` — REST bridge to an OpenHands agent server; used
  when `agent.backend = "openhands"` (see `docs/OPENHANDS-BACKEND.md`).
- `crates/astrid-local-llm` — on-device GGUF inference (candle, pure Rust, no
  C++ toolchain). Catalog + ChatML prompts + streaming decode.
- `crates/astrid-ffi` — UniFFI `Bridge` consumed by Android.
- `android/` — Jetpack Compose app.

**The mobile core must not depend on the TUI.** `astrid-ffi` depends on the
`astrid` library with `default-features = false`, and the TUI is the `tui`
feature (on by default, required by the `astrid` binary). Shared plumbing goes
in `astrid-core` — `ApprovalBridge` moved there from `astrid-tui` for exactly
this reason. Adding `astrid-tui` back to `astrid-ffi`, or using a TUI type from
the session's library path, re-links ratatui + crossterm into every Android
build. Check with `cargo tree -p astrid-ffi | grep -E 'ratatui|crossterm'`
(expect no output).

## Conventions and invariants

- Provider keys are runtime-only (`ProviderConfig.key`, `#[serde(skip)]`,
  redacted `Debug`). Never write a key to `config.toml` or the process env.
- External code (plugins, MCP tools) risk is floored at High; config may raise it.
- Shell commands run with cwd inside the sandbox. `gate::shell_sandbox_guard`
  rejects absolute/`..`/`~`/`$PWD`/substitution escapes and resolves symlinks.
- The hook catalog has 9 wired events (`HOOK_EVENT_COUNT`); docs must match.
- On-device models: `[providers.local]` in `config.toml` (`model_path`,
  `tokenizer_path`, `n_ctx`, `max_tokens`, `temperature`). Unset paths must be
  `skip_serializing_if = "Option::is_none"` — TOML has no null, and a written
  `None` makes `AstridConfig::save()` fail, which stops the app from booting.
- The `on-device` rung is prepended by `ProviderLadder::from_config` when both
  files exist; the loop over `cfg.ladder` must skip that id or a placeholder
  duplicate appears. It uses the TEXT tool protocol.
- The ladder commits on a rung's FIRST stream item within
  `first_token_timeout_secs`, so the local rung streams deltas
  (`TextGen::generate_stream`) instead of returning one late `Final`.
  In-process rungs use `local_first_token_secs` instead, selected by
  `Provider::is_on_device` — NOT `is_local`, which also covers a llama.cpp or
  Ollama on loopback that answers as fast as any server. Judging a GGUF load
  by the 30 s network budget is what made every phone turn slide to a remote
  rung. The loaded engine is shared per model path (`shared_engine`), so
  `warmLocalModel()` warms the same engine the ladder will use.
- A backend switch probes the address first (`probe_backend`); an unreachable
  server is refused and the previous runtime keeps answering. The Providers
  card must render the probe result, never assume "answering".
- Tool protocol is chosen per model: `CatalogEntry.kind == Agent` (Hammer,
  Qwen3) → `RungProtocol::Hermes` (tools in the prompt as Qwen `<tools>`
  lines, reply parsed from `<tool_call>` blocks, bare call objects accepted
  too); `Chat` or a hand-pointed GGUF → `Text`. `local.model_id` records
  which catalog entry is installed and is what the ladder reads.
- Chat transcript rules: one lock owns the stream cursor (two coroutines
  used to drain the same cursor and fold the same events twice); a turn's
  trace rides only the assistant message that turn created (compare ids
  before/after, never "the last assistant row"); the user's own row is shown
  optimistically and dropped when the store confirms it, so a long turn is
  not an answer with no question above it.
- In-app updater (`android/.../Updater.kt`): checks
  `releases/latest` for `lewiseinstein15-Tech/astrid`, offers only a
  strictly newer tag, downloads the `*.apk` asset into `cacheDir/updates`,
  verifies a `sha256: <hex>` line in the release body when present, and
  hands the file to the system installer via FileProvider. A 404 means the
  repo publishes no release yet — say that, do not call it up to date.
- Memory has a dream cycle (`MemoryKernel::dream`, tool `mem_dream`):
  merges exact duplicates into the oldest copy (tombstone + `superseded_by`
  edge) and links pages whose titles share two significant words. It is
  deterministic and idempotent — a second run reports "nothing to
  consolidate". Never make it destructive; tombstones are the contract.
- Connectors are allowlisted, never generic: the GitHub tools hit
  `api.github.com` paths built from a validated `owner/name`, with the token
  from `GITHUB_TOKEN` or `<data_dir>/secrets/github_token`.
- Background turns must announce themselves: `AppVisibility` is set from
  MainActivity's start/stop, and `TurnNotifier.done` posts only when the app
  is not visible. A notification failure is caught — it must never fail a
  turn. The Live trace groups receipts by calendar day (`groupEventsByDay`).
- The sampler's repetition window must hold ONLY generated tokens. Seeding it
  with the tail of the prompt suppresses the identifiers a tool call has to
  copy out of the prompt — it made Hammer answer `[{"name": "", ""}]` and look
  like a model too small to use tools. Generated-only is the invariant.
- Prefer the GGUF's own `tokenizer.chat_template` (`chat_template` +
  `render_chat`, minijinja) over any hand-written prompt: it carries the
  model's tool syntax, and Hammer's asks for a bare JSON list of calls, not
  `<tool_call>` blocks. Pass `none`, not `[]`, when a turn has no tools, or
  every prompt renders as a tool-calling turn.
- Benchmark the engine with
  `cargo run -q --release --example local_bench -- <gguf> <tokenizer.json> [text|hermes]`.
  It prints load, TTFT, tokens/s and whether the tool prompt parsed. Numbers
  in release notes must come from it, not from a guess.
- The local decoder applies a repetition penalty (`REPEAT_WINDOW` 96,
  `REPEAT_PENALTY` 1.15) to a copy of the logits before sampling. Without it a
  360M model re-emits the same paragraph until `max_tokens`. Removing it is a
  quality regression, not a cleanup.
- The header status is a face, not a chip: `ui/Avatar.kt` holds an
  `AvatarState` -> target-parameter map, a machine that eases the live
  parameters toward the target (exponential, frame-rate independent, so no
  transition cuts), and a pure renderer that paints a 24x24 ARGB buffer. Never
  give the eyes or the mouth a hard switch on a continuous value: the eased
  value would snap mid-transition. The word beside the face comes from
  `avatarWord`; `SUCCESS` deliberately keeps the word "Ready" so the status
  text stays honest while the face celebrates. The frame clock is
  `withInfiniteAnimationFrameNanos` and it is off under Robolectric
  (`Build.FINGERPRINT == "robolectric"`), because an endless frame loop never
  lets `waitForIdle` settle — tests drive `AvatarMachine.tick` directly.
- Math is rendered, not printed. `ui/Math.kt` parses the LaTeX subset models
  emit (fractions, roots, scripts, big operators with limits, `\boxed`, Greek)
  into a tree, lays it out into a display list, and draws that. `parseMarkdown`
  turns `\[..\]` / `$$..$$` into `MdBlock.Math`; `splitInlineMath` pulls
  `\(..\)` / `$..$` out of prose and `MdText` embeds each as inline content
  sized by the same layout. `parseTex` is total: a half-streamed `\frac{` must
  keep rendering, and an unknown command shows its own name rather than
  vanishing. Layout is pure (`Shaper` in, `MDraw` list out), so `MathTest`
  asserts structure and sizes without a device.
- Model answers are markdown: the transcript and the live bubble paint them
  with `ui/Markdown.kt` (`MarkdownText`), never as raw text. `parseMarkdown` /
  `inlineMarkdown` are pure and unit-tested in `MarkdownTest`.
- Kotlin downloads into `bridge.localModelsDir()` (`<data_dir>/models/<id>/`);
  that path is the core's source of truth for "installed".
- Opt-in real-model test: `ASTRID_LOCAL_GGUF=/path/model.gguf
  ASTRID_LOCAL_TOKENIZER=/path/tokenizer.json cargo test -p astrid-local-llm`.
  Candle adds ~3 min to a cold build; the first turn loads the weights.
- FFI UI getters read caches, never the core mutex. Anything that can block
  (core attach, `setProvider`, `resolveShell`) runs off the Android main thread.

## Security checks

- **`cargo audit` is a CI gate** (`ci.yml`, job `audit`). Run it before a
  release; it fails on a vulnerability, not on an unmaintained crate. A
  prebuilt binary works when `cargo install` is too slow:
  `curl -sSL https://github.com/rustsec/rustsec/releases/download/cargo-audit/v0.23.0/cargo-audit-x86_64-unknown-linux-musl-v0.23.0.tgz | tar xz`.
  Old cargo-audit binaries (0.21.x) choke on CVSS 4.0 advisories — use 0.23+.
- **The database holds secrets in plaintext** (provider keys, the LLM session
  key, in the `kv` table at `filesDir/astrid.db`). That is why the app sets
  `allowBackup="false"` and excludes every domain in
  `res/xml/data_extraction_rules.xml`. Do not re-enable cloud backup without
  moving secrets to the Keystore first; `BackupPolicyTest` guards both halves.
- The audit log is bounded (`EVENT_CAP` / `ENVELOPE_CAP`, `PRUNE_EVERY` in
  `crates/astrid-ffi/src/store.rs`). Keep a prune path in any new table that
  grows with turns.
