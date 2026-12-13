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
3. Subscribe to the WebSocket event stream `GET /sockets/events/{id}` —
   the official live path. The auth frame
   `{"type":"auth","session_api_key":...}` goes first when a key is
   configured. `StreamingDeltaEvent.content` maps to live `MessageDelta`
   deltas and `reasoning_content` to live `ThinkingDelta`; the complete
   `MessageEvent` that follows is **not re-emitted** when the deltas
   already delivered its text, and a stream that dies mid-message gets
   only the missing suffix from the sweep. An action the server holds for
   confirmation (`ActionEvent` with `UNCONFIRMED`) surfaces as
   `approval.requested` — the same TUI row / Android popup that answers
   native tools — and the decision is POSTed back in one
   `respond_to_confirmation` round-trip with the official payload
   `{"accept": bool, "reason": str}` (one round-trip covers the pending
   batch; a headless caller is denied rather than hanging; our own refusal
   dedupes the server's `UserRejectObservation` so a denial renders
   `tool.refused` exactly once).
4. The REST `events/search` sweep (`GET /api/conversations/{id}` for
   status) remains the floor, deduplicating by event id — older agent
   servers without a stream keep working. Stop after two
   `idle`/`finished` polls or on `error`.

   | OpenHands | Astrid |
   |---|---|
   | `StreamingDeltaEvent` | live `MessageDelta` / `ThinkingDelta` |
   | `MessageEvent` (`llm_message.role = assistant`) | `MessageDelta` (deduped against the stream) |
   | `ActionEvent` | `ToolStarted` (risk from the server's `security_risk`: LOW→safe, MEDIUM→medium, HIGH/absent→high; redacted args) |
   | `ActionEvent` (held, `UNCONFIRMED`) | `approval.requested` → `respond_to_confirmation` |
   | `ObservationEvent` | `ToolCompleted` / `ToolFailed` |
   | `UserRejectObservation` | `ToolRefused` (once) |
   | `AgentErrorEvent` | `ToolFailed` |
   | `ConversationErrorEvent` | failed turn |

5. Stop after two `idle`/`finished` polls (catches trailing events) or on
   `error`; `Ctrl+C` pauses the conversation via `POST .../pause`.

`model_calls` is the number of distinct `llm_response_id`s in the turn.

## Approvals, streaming, failures

- **Approvals**: held `ActionEvent`s surface through Astrid's approval UI
  (TUI row / Android popup) and the decision flows back with the official
  `{"accept": bool, "reason": str}` payload. One round-trip covers the
  pending batch. A headless caller is denied rather than hanging; a denial
  renders `tool.refused` exactly once (our refusal dedupes the server's
  `UserRejectObservation`).
- **Streaming**: the WebSocket event stream delivers token-level deltas;
  the complete message is deduped against them, and the REST sweep is the
  floor for servers without a stream. Failures are honest at three
  levels: a dead server fails naming `openhands`, a 500-ing server's
  error text carries the HTTP status, and the whole `Session` fails with
  `Failed(reason)`, provider `openhands`, a receipted `TurnCompleted` and
  no invented answer.

## Gaps

- **Hooks** — Astrid's `UserPromptSubmit` and `TurnCompleted` hooks still
  fire; `PreToolUse`/`PostToolUse` cannot see tools that run on the server.
- **ask_user question cards** — the server's question prompts surface as
  plain events, not an interactive card.
- **Usage** — per-turn token/cost telemetry from `conversation.stats` is not
  mapped yet.
- **Mid-turn stream reconnects** — a stream that dies mid-turn is healed by
  the polling sweep (the missing suffix is appended), not by resubscribing
  mid-turn.
- **wss (TLS)** — the live by-hand WebSocket path is plain TCP (`http`
  base URLs); an `https`-only agent server answers through the polling
  sweep.

## Tests

`crates/astrid-openhands/tests/mock_server.rs` runs the whole create → send →
poll → map path against a local HTTP mock; no LLM is involved.
`tests/ws_stub_server.rs` (#7) is a raw-TCP stub exercising the real REST
surface *and* a by-hand RFC 6455 WebSocket handshake (SHA-1 accept token,
masked auth frame swallowed, live frames pushed, close): six hermetic
integration tests — the streamed turn (deltas live, complete message deduped,
create payload carries agent/workspace/skills/plugins), bridged approval
approved (decision reaches the server, observation completes the tool),
denied (one refusal, honest `DENIED` answer), dead server, 500-ing server,
and headless denial of a held action — plus the session-level honest-failure
test in `crates/astrid/src/session.rs`. No network egress beyond loopback. The create
payload was also validated against a real OpenHands agent-server 1.66.0
(`201 Created`).
