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
# ENV VAR NAMES, never the values:
session_api_key_env = "OPENHANDS_SESSION_API_KEY"
llm_api_key_env = "LLM_API_KEY"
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

Keys are read from the environment at runtime. `openhands.session_api_key_env`
names the agent-server session key (`X-Session-API-Key`); `llm_api_key_env`
names the LLM key sent to the server. Neither is accepted inline in
`config.toml`.

Skills are read client-side: the frontmatter `name` (or the directory name)
plus the body are sent as `{name, content, source, is_agentskills_format}`.
A missing `SKILL.md` fails the turn instead of being silently skipped. Plugins
are sent as `[{source}]`.

## Running a server

```bash
SESSION_API_KEY=... openhands-agent-server --port 3000
export OPENHANDS_SESSION_API_KEY=...
export LLM_API_KEY=...
astrid
```

`astrid doctor` probes `GET /server_info` with the session key and reports the
server version, or the missing env var. `/providers`, `/tools`, `/skills`,
`/mcp` and `/plugins` say that OpenHands owns those surfaces.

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
