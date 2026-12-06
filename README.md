# Astrid

**An agent operating system in Rust — a terminal surface and a native Android shell.**

Astrid plans, acts, remembers, and proves. One Rust runtime, two surfaces: a
keyboard-driven TUI and a Jetpack Compose app that speaks to the same core over
UniFFI. Persistent markdown memory, a permission-gated tool catalog, provider
failover, and a receipt for every tool call — so what the agent claims can be
checked against what it did.

Astrid is a clean-room rebuild of the lessons learned from the Jexi OS project,
reduced to what actually runs. The port map — what was kept, cut, and
redesigned, and why — is [docs/PORT-MAP.md](docs/PORT-MAP.md).

## Screenshots

The Android app, rendered from the real Compose UI and Rust core:

<p align="center">
  <img src="docs/assets/screenshots/android-chat.png" width="270" alt="Chat: a streamed answer with narration and a receipt">
  <img src="docs/assets/screenshots/android-settings.png" width="270" alt="Settings: agent runtime, approvals, capabilities, providers">
  <img src="docs/assets/screenshots/android-backend.png" width="270" alt="Backend: switch between the native agent and an OpenHands server">
</p>

![Astrid architecture: crate layers and the eight-gate tool pipeline](docs/assets/astrid-architecture.png)

## Principles

1. **One live path.** Everything in the tree is wired into the running binary.
   No museum modules, no second-generation stacks, no registry that nothing loads.
2. **Honest by construction.** No canned passes. A capability that is unavailable
   reports `unavailable` with the reason. An unverified answer says so.
   Without a provider, Astrid runs the deterministic fallback and says that is
   what you are talking to.
3. **Receipts for everything.** Every tool call emits `tool.started` /
   `tool.completed` / `tool.failed` receipts carrying redacted args, result
   preview, duration, and risk level, persisted to an append-only event log.
4. **Deny by default.** Tools are risk-classified (safe / medium / high /
   external). High and external tools require explicit approval in the TUI or
   the phone popup. Filesystem tools are path-confined to the session root.
5. **Frozen small protocols.** Five-verb memory protocol v1, 14-event receipt
   taxonomy v1, 9-event hook catalog v1 — each versioned, each fully wired.
   Astrid does not ship contract events it does not fire.
6. **Rust core, native shells.** No web server, no browser bundle, no Electron.
   The terminal is one product; the Android app is the other, and both drive
   the same runtime.

## Surfaces

* **TUI** — the default `astrid` binary: themed transcript, narration, receipt
  cards, approval prompts, `/theme`, `/tools`, `/skills`, `/mcp`.
* **Android** — Jetpack Compose app over UniFFI: chat, live turn, tool cards,
  approvals, memory, skills, scheduler, settings. See [Android app](#android-app).
* **Headless** — `astrid ask "…"`, `astrid eval --tasks eval/tasks.json`,
  `astrid doctor`.

## Agent OS surface (M5)

* **Streaming**: token deltas stream live from OpenAI-compatible providers
  (SSE, tool-call fragments re-assembled); without a provider the offline
  agent streams paced reveals, so the transcript always types.
* **Narration**: every phase of a turn speaks — ack, acting, progress,
  completion — with a dedicated icon and hue.
* **MCP**: stdio MCP servers wire into the same registry and receipt pipeline
  as builtins; tools default to High risk (approval before first external
  call). See [docs/M5-AGENT-OS.md](docs/M5-AGENT-OS.md).
* **Plugins**: `plugins/<name>/plugin.toml` manifests load at startup as
  first-class tools — no shell interpolation of model content.
* **Web search**: `web_search` (DuckDuckGo → Wikipedia fallback) joins
  `web_fetch` as the egress pair — real results, approval-gated, honest
  failures. See [docs/M6-WEB-AND-ANSWERS.md](docs/M6-WEB-AND-ANSWERS.md).
* **Clean answers**: finished responses render as document-style blocks —
  headings, bullets, code, inline bold and links — instead of raw tool dumps.
* **OpenHands backend**: `[agent] backend = "openhands"` hands the turn loop,
  tools, skills, MCP servers and plugins to an OpenHands agent server; Astrid
  keeps the TUI, memory, hooks and receipts. The Android app switches it from
  Settings → Backend. See [docs/OPENHANDS-BACKEND.md](docs/OPENHANDS-BACKEND.md).
* **Seven palettes**: `midnight`, `nordic`, `ember`, `catppuccin`,
  `tokyonight`, `rosepine`, `everforest` — one hue per role (user, assistant,
  narration kinds, tool families, approvals), receipt hues pairwise-distinct
  in every theme (test-enforced). `/theme <name>` switches live.

## Crates

| Crate | What it is |
|---|---|
| `astrid-core` | Events, receipts, config, errors, kernel intent gate, hook contract |
| `astrid-memory` | Five-verb memory protocol, markdown-backed store, BM25-lite hybrid search |
| `astrid-workforce` | Curated agent roster, divisions, skills discovery (`SKILL.md`) |
| `astrid-providers` | Provider ladder with SSE streaming, OpenAI-compatible client, on-device rung, deterministic offline fallback |
| `astrid-local-llm` | Tiny GGUF models run in-process (candle, pure Rust) — phone-ready, no C++ toolchain |
| `astrid-tools` | Tool registry, risk ladder, permission gate, path confinement, builtins, manifest plugins |
| `astrid-mcp` | MCP stdio client: server handshake, tool discovery, adapters behind the receipt pipeline |
| `astrid-openhands` | REST bridge to an OpenHands agent server (backend replacement) |
| `astrid-tui` | Themed ratatui surface: streaming transcript, receipt cards, narration, approvals |
| `astrid-ffi` | UniFFI `Bridge`: the API the Android app calls (core, settings, stream ring, audit) |
| `astrid` | The binary: composition root, agent turn loop, eval harness |

## Quick start

Requires Rust 1.75+ (`rustup` install is fine).

```bash
git clone https://github.com/lewiseinstein15-Tech/astrid
cd astrid
cargo build --release
./target/release/astrid            # launches the TUI
```

First run creates `./.astrid/` with config, memory pages, and the event log.

**Provider.** Astrid talks to any OpenAI-compatible endpoint. Configure a ladder
in `.astrid/config.toml`:

```toml
[providers]
ladder = ["ollama", "groq", "pollinations"]   # tried in order, cooldown-aware
local_only = false

[providers.ollama]
base_url = "http://127.0.0.1:11434"
model = "llama3.2:3b"

[providers.groq]
model = "llama-3.1-8b-instant"
key_ref = "GROQ_API_KEY"        # env var NAME — never paste the key itself
```

Keys are only ever referenced by environment-variable name (`key_ref`) or, on
Android, by an app-private `0600` key file. Without any provider, Astrid still
runs: the deterministic offline agent answers with narration, tool receipts,
and a turn-end row, and labels itself as offline.

**CLI modes** (same binary, no TTY needed):

```bash
astrid ask "what tools do you have?"   # one-shot turn, prints the transcript
astrid eval --tasks eval/tasks.json    # honest task harness, JSON report
astrid doctor                          # config, memory, providers, hooks health
```

## Android app

The app targets arm64 Android 15+ (minSdk 35, targetSdk 36) and ships the Rust
core as `libastrid_ffi.so`; the Kotlin side is Compose only.

```bash
# native core for the phone
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$ANDROID_NDK/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android35-clang
cargo build --release --target aarch64-linux-android -p astrid-ffi
cp target/aarch64-linux-android/release/libastrid_ffi.so android/app/src/main/jniLibs/arm64-v8a/

cd android && ./gradlew assembleDebug
# app/build/outputs/apk/debug/app-debug.apk
```

The core lives in app-private storage (`astrid.db` + `core/config.toml`).
Settings → Providers → **On-device model** downloads a tiny quantized model
(SmolLM2 360M, 271 MB, or Qwen2.5 0.5B, 491 MB) and runs it inside the app:
no account, no key, no network once installed. The `on-device` rung is then
tried first in the ladder and speaks the text tool protocol. Downloads resume
after a dropped connection and the core reads the files in place from
app-private storage. The decoder applies a repetition penalty, so a 360M model
answers instead of repeating itself, and answers render as markdown (headings,
lists, bold, code blocks) in the transcript and while they stream. *Test this
model* runs one real turn through the same path the ladder uses. On a laptop
the TUI uses the same rung via `[providers.local]` in `config.toml`:

```toml
[providers.local]
model_path = "/path/to/model.gguf"
tokenizer_path = "/path/to/tokenizer.json"
n_ctx = 4096
max_tokens = 512
temperature = 0.7
```

Settings → Backend switches between the native agent and an OpenHands agent
server. Leave Model ID empty to run OpenHands on the provider the app already
uses; a session key is only needed when the server sets
`OH_SESSION_API_KEYS_0`, keys are written to `0600` files, and the core is
rebuilt in place. The latest debug APK is attached to
[releases](https://github.com/lewiseinstein15-Tech/astrid/releases/latest).

## Status

v0.2.7 — MCP client, plugins, web search, the OpenHands backend, on-device
tiny models that answer in markdown, and the Android app are in the tree and wired. The Rust workspace is green: agent turn
loop, five-verb memory, curated toolset, permission gates, provider ladder,
hooks (9 wired events), receipts/event log, TUI, offline agent, eval harness,
UniFFI bridge, and the Compose shell. Roadmap: dream-cycle consolidation,
multi-agent delegation, signed release builds.

## License

MIT — see [LICENSE](LICENSE).
