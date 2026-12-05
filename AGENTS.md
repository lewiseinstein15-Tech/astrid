# AGENTS.md

## Build & test

- Rust: `cargo test --workspace`. One FFI test is network-bound
  (`send_with_files_ingests_links_and_dedupes`, ~3 min); skip it with
  `cargo test -p astrid-ffi --lib -- --skip send_with_files_ingests_links_and_dedupes`.
- Single crate: `cargo test -p astrid-tools` (fast, hermetic).
- Android: `cd android && ./gradlew testDebugUnitTest` — needs an Android SDK,
  which this container does not have. Kotlin changes are reviewed manually here.
- `cargo fmt` and `cargo clippy` components are not installed; do not assume them.

## Layout

- `crates/astrid-core` — events/taxonomy, hooks, config, capability registry, envelope.
- `crates/astrid-tools` — tool registry, `gate.rs` (risk + shell guard), `confinement.rs`, builtins.
- `crates/astrid-providers` — provider ladder, OpenAI-compatible SSE.
- `crates/astrid-memory` — markdown memory kernel (five verbs).
- `crates/astrid-mcp` — MCP stdio client.
- `crates/astrid-openhands` — REST bridge to an OpenHands agent server; used
  when `agent.backend = "openhands"` (see `docs/OPENHANDS-BACKEND.md`).
- `crates/astrid-ffi` — UniFFI `Bridge` consumed by Android.
- `android/` — Jetpack Compose app.

## Conventions and invariants

- Provider keys are runtime-only (`ProviderConfig.key`, `#[serde(skip)]`,
  redacted `Debug`). Never write a key to `config.toml` or the process env.
- External code (plugins, MCP tools) risk is floored at High; config may raise it.
- Shell commands run with cwd inside the sandbox. `gate::shell_sandbox_guard`
  rejects absolute/`..`/`~`/`$PWD`/substitution escapes and resolves symlinks.
- The hook catalog has 9 wired events (`HOOK_EVENT_COUNT`); docs must match.
- FFI UI getters read caches, never the core mutex. Anything that can block
  (core attach, `setProvider`, `resolveShell`) runs off the Android main thread.
