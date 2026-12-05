# OpenHands backend

Astrid can hand its agentic layer to an [OpenHands](https://docs.openhands.dev/sdk)
agent server. When `agent.backend = "openhands"`, the server owns the reasoning
loop, tools, AgentSkills, MCP servers and plugins; Astrid keeps the TUI, event
log, memory, hooks and receipts.

This is a replacement, not a second provider: the native ladder, roster,
`SkillIndex`, `McpClient` and manifest plugins are not used for turns in this
mode.

## What moves where

| Astrid native | OpenHands backend |
|---|---|
| `ProviderLadder` + turn loop | server-side `Agent` + `Conversation` |
| `Roster` / `agent_delegate` | OpenHands sub-agents and task tools |
| `SkillIndex` (`SKILL.md`) | `agent_context.skills` + `load_user_skills` |
| `astrid-mcp` stdio client | `agent.mcp_config` |
| `plugins/<name>/plugin.toml` | conversation `plugins` |
| approval panel | `confirmation_policy` (not bridged yet — see below) |

Astrid still writes `events.jsonl` and maps OpenHands events onto the same
`Event` taxonomy, so the TUI transcript, receipt cards and `/commands` keep
working.

## Config

```toml
[agent]
backend = "openhands"

[openhands]
base_url = "http://127.0.0.1:3000"
# Optional — only needed when the server sets OH_SESSION_API_KEYS_0.
# ENV VAR NAMES, never the values:
session_api_key_env = "OPENHANDS_SESSION_API_KEY"
llm_api_key_env = "LLM_API_KEY"
# Or point at a key file (relative paths resolve against the data dir):
# session_api_key_file = "secrets/openhands-session.key"
# llm_api_key_file = "secrets/openhands-llm.key"
model = "openhands/deepseek-v4.1-flash"
# llm_base_url = "https://llm-proxy.example/v1"
workspace = "/path/to/project"       # default: the session's cwd
tools = ["TerminalTool", "FileEditorTool", "TaskTrackerTool"]
# skills = ["/path/to/skills/demo"]  # SKILL.md or a dir holding one; read client-side
# load_user_skills = true
# plugins = ["wordcount"]
confirmation_policy = "NeverConfirm"
timeout_secs = 600
poll_interval_ms = 500
max_iterations = 100

# MCP servers are passed through verbatim as `agent.mcp_config`.
[openhands.mcp_servers.demo]
command = "python3"
args = ["examples/demo-mcp-server.py"]
```

Keys are resolved per call: the env var wins when set and non-empty, then the
key file. A configured file that cannot be read is an error (a typo must not
look like "no key"). A **missing session key is not an error**: the
`X-Session-API-Key` header is simply not sent, which is what an agent server
started without `OH_SESSION_API_KEYS_0` expects. `openhands.session_api_key_env`
names the agent-server session key; `llm_api_key_env` names the LLM key sent to
the server — they are different things. Neither is accepted inline in
`config.toml` — only a name or a path.

Skills are read client-side: the frontmatter `name` (or the directory name)
plus the body are sent as `{name, content, source, is_agentskills_format}`.
A missing `SKILL.md` fails the turn instead of being silently skipped. Plugins
are sent as `[{source}]`.

## Running a server

The agent server starts without API authentication, so a local server needs no
session key at all:

```bash
python -m openhands.agent_server --host 0.0.0.0 --port 3000
```

To require a key (do this before exposing the server to another host), export
one or more `OH_SESSION_API_KEYS_<n>` values. The key is the string you chose
here — clients send it as `X-Session-API-Key`; it is not an LLM key:

```bash
export OH_SESSION_API_KEYS_0="$(openssl rand -hex 32)"
export OH_SECRET_KEY="$(openssl rand -hex 32)"   # encrypts stored secrets; keep stable
python -m openhands.agent_server --host 0.0.0.0 --port 3000
```

For the TUI, export the names the config points at:

```bash
export OPENHANDS_SESSION_API_KEY="$OH_SESSION_API_KEYS_0"
export LLM_API_KEY=...            # the model key the server uses for turns
astrid
```

`astrid doctor` probes `GET /server_info` with the session key when one is
configured and reports the server version, or a missing env var. `/providers`,
`/tools`, `/skills`, `/mcp` and `/plugins` say that OpenHands owns those
surfaces.

## Android (Settings → Backend)

The app cannot set process env vars, so it uses key files. `Settings → Backend`
writes the same `[agent]` / `[openhands]` config to `<files>/core/config.toml`
and stores the keys in app-private files with mode `0600`:

```
<files>/core/secrets/openhands-session.key
<files>/core/secrets/openhands-llm.key
```

Saving rebuilds the core, so the switch applies without a relaunch. Point
`base_url` at the machine running the agent server (its LAN address or a
tunnel) — `127.0.0.1` is the phone itself. Leave the session key empty when the
server runs without `OH_SESSION_API_KEYS_0`; the app then sends no
`X-Session-API-Key` header. Empty key fields keep the stored keys, so re-saving
after editing the URL does not require retyping them.

Leave **Model ID** empty to run OpenHands on the model the app already uses:
the model, LLM key and endpoint are copied from the provider in
`Settings → Providers` (your own provider first, else the first built-in rung,
`kilo-auto/free`). That also sets `openhands.llm_base_url`, so the agent server
calls that endpoint instead of its own default. Typing a model id (for example
`openhands/claude-sonnet-4-5`) keeps your own model, key and the server's
endpoint routing.

Without the UI (debug build, adb):

```bash
adb push config.toml /data/local/tmp/config.toml
adb push session.key /data/local/tmp/session.key
adb shell run-as ai.astrid.app cp /data/local/tmp/config.toml files/core/config.toml
adb shell run-as ai.astrid.app mkdir -p files/core/secrets
adb shell run-as ai.astrid.app cp /data/local/tmp/session.key files/core/secrets/openhands-session.key
adb shell run-as ai.astrid.app chmod 600 files/core/secrets/openhands-session.key
```

## A turn

1. First turn: `POST /api/conversations` with the agent (LLM, tools, skills,
   `mcp_config`, plugins) and the workspace.
2. `POST /api/conversations/{id}/events` with the user message and `run: true`.
3. Poll `GET /api/conversations/{id}` and
   `GET /api/conversations/{id}/events/search?limit=200`, deduplicating by
   event id.
4. Map events:

   | OpenHands | Astrid |
   |---|---|
   | `MessageEvent` (`llm_message.role = assistant`) | `MessageDelta` |
   | `ActionEvent` | `ToolStarted` (High risk, redacted args) |
   | `ObservationEvent` | `ToolCompleted` / `ToolFailed` |
   | `AgentErrorEvent` | `ToolFailed` |
   | `ConversationErrorEvent` | failed turn |

5. Stop after two `idle`/`finished` polls (catches trailing events) or on
   `error`; `Ctrl+C` pauses the conversation via `POST .../pause`.

`model_calls` is the number of distinct `llm_response_id`s in the turn.

## Gaps

- **Approvals** — `confirmation_policy` defaults to `NeverConfirm`. OpenHands
  `AskUserForConversationAction` events are not yet mapped to Astrid's approval
  panel. Do not run this backend against an untrusted workspace until that
  bridge lands.
- **Hooks** — Astrid's `UserPromptSubmit` and `TurnCompleted` hooks still fire;
  `PreToolUse`/`PostToolUse` cannot see tools that run on the server.
- **Streaming** — events are polled, not subscribed over WebSocket, so token
  deltas arrive at poll granularity.
- **Usage** — per-turn token/cost telemetry from `conversation.stats` is not
  mapped yet.
- **Android/FFI** — `astrid-ffi` builds the same `Session`, so the backend is
  available, but the host process must supply the env vars (there is no
  Android secure-store injection yet).

## Tests

`crates/astrid-openhands/tests/mock_server.rs` runs the whole create → send →
poll → map path against a local HTTP mock; no LLM is involved. The create
payload was also validated against a real OpenHands agent-server 1.66.0
(`201 Created`).
