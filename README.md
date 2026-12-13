# Astrid

**An agent operating system in Rust — one core, three surfaces, a receipt for every action.**

Astrid plans, acts, remembers, and proves. A single Rust runtime drives a
keyboard-driven terminal, a native Android app, and a headless CLI. Every tool
call passes the same eight gates and leaves the same receipt, so what the agent
claims can be checked against what it did.

## Screenshots

Rendered from the real Compose UI and the real Rust core (v0.6.4) — not
mockups:

<p align="center">
  <img src="docs/assets/screenshots/chat.png" width="270" alt="Chat: a streamed answer, phase rail, tool receipt and the offline agent saying so">
  <img src="docs/assets/screenshots/settings.png" width="270" alt="Settings: agent runtime, approvals, capabilities, permission profile, providers">
  <img src="docs/assets/screenshots/backend.png" width="270" alt="Backend: point the turn loop at an OpenHands agent server">
</p>

## Principles

1. **One live path.** Everything in the tree is wired into the running binary.
   No museum modules, no second-generation stacks, no registry nothing loads.
2. **Honest by construction.** No canned passes. A capability that is
   unavailable reports `unavailable` with the reason. Without a provider,
   Astrid runs the deterministic fallback and says that is what you are
   talking to.
3. **Receipts for everything.** Every tool call emits `tool.started` /
   `tool.completed` / `tool.failed` with redacted arguments, a result preview,
   duration, and risk — persisted to an append-only event log.
4. **Deny by default, but never cry wolf.** Tools are risk-classified (safe /
   medium / high / external). The daily loop — build, test, run your own
   scripts, commit — runs without a tap; only genuinely dangerous commands
   (`rm -rf`, `git push`, `git reset --hard`, `curl|sh`, …) need explicit
   approval, and a granted approval is remembered for the session. Filesystem
   tools are confined to the session root, and the browser refuses the phone's
   own network.
5. **Frozen small protocols.** Five-verb memory v1, 14-event receipt taxonomy
   v1, 9-event hook catalog v1 — each versioned, each fully wired. Astrid does
   not ship contract events it does not fire.

## Surfaces

| Surface | What it is |
|---|---|
| **TUI** | The default `astrid` binary: a "ready for work" welcome pane with the live runtime facts (provider, backend, memory, tools, skills, profile) and starter prompts (press 1-3 to fill), then the themed transcript, narration, receipt cards, approval rows, `/theme`, `/tools`, `/skills`, `/mcp`. |
| **Android** | Jetpack Compose over UniFFI: chat, live turn, tool cards, approvals, memory, skills, scheduler, settings, on-device models. |
| **Headless** | `astrid ask "…"`, `astrid eval --tasks eval/tasks.json`, `astrid doctor`, `astrid env` (the toolchain probe) — same runtime, no TTY. |

## Crates

| Crate | What it is |
|---|---|
| `astrid-core` | Receipts, config, errors, kernel intent gate, hook contract, browser vocabulary and policy |
| `astrid-memory` | Five-verb memory protocol, markdown store, BM25-lite hybrid search |
| `astrid-workforce` | Curated agent roster, divisions, `SKILL.md` discovery |
| `astrid-providers` | Provider ladder with SSE streaming, OpenAI-compatible client, deterministic offline fallback |
| `astrid-local-llm` | GGUF models in-process (candle, pure Rust) — phone-ready, no C++ toolchain |
| `astrid-tools` | Tool registry, risk ladder, permission gate, path confinement, 28 builtins, manifest plugins |
| `astrid-mcp` | MCP stdio client: handshake, discovery, adapters behind the receipt pipeline |
| `astrid-openhands` | REST bridge to an OpenHands agent server (backend replacement) |
| `astrid-tui` | Themed ratatui surface: streaming transcript, receipt cards, narration, approvals |
| `astrid-ffi` | UniFFI `Bridge` — the only crate the Android app touches |
| `astrid` | The binary: composition root, turn loop, eval harness |

## Capabilities

* **Streaming** — token deltas from any OpenAI-compatible endpoint (SSE, tool-call
  fragments re-assembled). Without a provider the offline agent streams paced
  reveals, so the transcript always types.
* **Narration** — every phase of a turn speaks: ack, acting, progress, completion.
* **MCP** — stdio servers join the same registry and receipt pipeline as builtins;
  their tools default to **High** risk.
* **Plugins** — `plugins/<name>/plugin.toml` loads at startup as first-class
  tools, with no shell interpolation of model content.
* **Web** — `web_search` (DuckDuckGo → Wikipedia) and `web_fetch` as the egress
  pair: real results, approval-gated, honest failures.
* **On-device models** — SmolLM2 360M or Qwen2.5 0.5B inside the app: no account,
  no key, no network once installed, and it answers in markdown.
* **OpenHands backend** — hand the turn loop, tools, skills, MCP and plugins to
  an agent server; Astrid keeps the TUI, memory, hooks and receipts.
* **Browser sandbox** *(P0)* — the system WebView on a private display, driven
  over CDP: a `BrowserHost` trait in the core, per-site grants, irreversible
  actions that always ask, and a navigation policy that refuses local files and
  the phone's own network. See [docs/browser-sandbox/ARCHITECTURE.md](docs/browser-sandbox/ARCHITECTURE.md).
* **Seven palettes** — `midnight`, `nordic`, `ember`, `catppuccin`, `tokyonight`,
  `rosepine`, `everforest`; one hue per role, receipt hues pairwise-distinct in
  every theme (test-enforced).

## Quick start

Requires Rust 1.75+.

```bash
git clone https://github.com/lewiseinstein15-Tech/astrid
cd astrid
cargo build --release
./target/release/astrid            # launches the TUI
```

First run creates `./.astrid/` with config, memory pages, and the event log.

**Provider.** Any OpenAI-compatible endpoint works. Configure a ladder in
`.astrid/config.toml`:

```toml
[providers]
ladder = ["ollama", "groq", "pollinations"]   # tried in order, cooldown-aware
local_only = false

[providers.ollama]
base_url = "http://127.0.0.1:11434"
model = "llama3.2:3b"

[providers.groq]
model = "llama-3.1-8b-instant"
key_ref = "GROQ_API_KEY"        # an env var NAME — never the key itself
```

Keys are referenced by environment-variable name, or on Android by an
app-private `0600` file. With no provider at all, Astrid still runs: the
deterministic offline agent answers with narration, receipts, and a turn-end
row, and labels itself `offline`.

## Android

Targets arm64, Android 15+ (minSdk 35, targetSdk 36). The core ships as
`libastrid_ffi.so`; the Kotlin side is Compose only.

```bash
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$ANDROID_NDK/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android35-clang
cargo build --release --target aarch64-linux-android -p astrid-ffi
cp target/aarch64-linux-android/release/libastrid_ffi.so android/app/src/main/jniLibs/arm64-v8a/

cd android && ./gradlew assembleDebug
# app/build/outputs/apk/debug/app-debug.apk
```

State lives in app-private storage (`astrid.db` + `core/config.toml`).
Settings → Providers → **On-device model** downloads a quantized model and runs
it inside the app; Settings → Backend switches between the native agent and an
OpenHands server. The latest debug APK is attached to
[releases](https://github.com/lewiseinstein15-Tech/astrid/releases/latest).

## Status

**v0.6.4** — the Rust workspace is green and the Android suite runs 186 unit
tests. In the tree and wired: the eight-gate turn loop, five-verb memory, 28
builtins (33 on the phone, where the browser group is attached), provider
ladder with on-device and offline rungs, MCP, plugins, web search and fetch,
hooks, receipts and the bounded audit log, the TUI, the eval harness, the
UniFFI bridge, the Compose shell — and the browser sandbox at P1: five
`browser_*` tools through the same pipeline as `shell_run`, proven end to end
with a mocked model and a faked engine (§13 records what is proven and what is
not). The group is off until Settings → Browser proves the engine on the
device, because a WebView that misbehaves can take the process with it.

Roadmap: browser sandbox P2–P7 (perception, identity, handover, sessions,
vision, hardening), dream-cycle consolidation, multi-agent delegation, signed
release builds.

## Docs

| Document | What is in it |
|---|---|
| [ARCHITECTURE.md](ARCHITECTURE.md) | The design record: crate boundaries, the eight gates, and the diagram in `docs/assets/` |
| [docs/PROTOCOLS.md](docs/PROTOCOLS.md) | The frozen contracts: memory verbs, receipts, hooks, gates |
| [docs/audit.md](docs/audit.md) | What the audit log records, and what it does not |
| [docs/PORT-MAP.md](docs/PORT-MAP.md) | What was kept, cut and redesigned from the Jexi OS project |
| [docs/browser-sandbox/ARCHITECTURE.md](docs/browser-sandbox/ARCHITECTURE.md) | The browser sandbox: mechanism, threats, phases, status |
| [docs/M5-AGENT-OS.md](docs/M5-AGENT-OS.md) · [docs/M6-WEB-AND-ANSWERS.md](docs/M6-WEB-AND-ANSWERS.md) | Streaming, narration, MCP, plugins, web |
| [docs/OPENHANDS-BACKEND.md](docs/OPENHANDS-BACKEND.md) | Running the turn loop on an agent server |

## License

MIT — see [LICENSE](LICENSE).
