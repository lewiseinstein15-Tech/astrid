# Astrid frozen protocols (v1)

Small contracts, versioned, fully wired. A protocol change bumps the version
and updates every caller in the same commit — there is no compatibility shim
layer because there is only one live path.

## 1. Memory protocol v1.0 — five verbs

Frozen in `astrid-memory::protocol`. Every memory mutation is a verb call;
tools and the agent never touch memory files directly.

| Verb | Signature | Effect |
|---|---|---|
| `remember` | `remember(topic, body, kind) -> PageId` | Writes/updates a markdown page under `notes/`, records provenance (turn, session, timestamp) |
| `recall` | `recall(query, k) -> Vec<RecallHit>` | BM25-lite + recency + phrase boost → RRF fusion; each hit carries per-stage scores |
| `entity` | `entity(name) -> Option<EntityPage>` | Typed entity page (id, kind, aliases, edges) from `entities/` |
| `synthesize` | `synthesize(topic, source_ids, body) -> PageId` | Writes a summary page under `summaries/` linking its sources |
| `forget` | `forget(id, reason) -> Tombstone` | Tombstones the page (frontmatter `forgotten: true` + reason); content never deleted |

Version: `PROTOCOL_VERSION = "1.0"`; envelope errors: `E_UNKNOWN_VERB`,
`E_BAD_ARG`, `E_NOT_FOUND`, `E_CONFINEMENT`.

## 2. Receipt / event taxonomy v1 — 14 events

Frozen in `astrid-core::events`. Every event is a serde enum variant persisted
as one JSON line in `.astrid/events.jsonl`.

| Event | Carries |
|---|---|
| `session.started` / `session.ended` | session id, config fingerprint |
| `turn.started` | turn id, input preview |
| `message.delta` | turn id, streamed text chunk |
| `thinking.delta` | turn id, reasoning chunk |
| `narration.line` | turn id, kind (`ack/finding/progress/decision/completion`), text |
| `tool.started` | call id, tool, redacted args, risk |
| `tool.completed` | call id, result preview, duration_ms |
| `tool.failed` | call id, error, duration_ms |
| `tool.refused` | call id, tool, reason (gate, approval, confinement) |
| `approval.requested` / `approval.resolved` | approval id, tool, finalized details / decision |
| `hook.fired` | hook event, script, decision |
| `turn.completed` | turn id, outcome (`completed`, `completed_fast_path`, `cancelled`, `failed`, `unverified`), provider, ladder_slid |

Redaction rule: receipt args truncate strings to 200 chars and blank any key
whose name matches `(?i)(key|token|secret|password|authorization)`.

## 3. Hook contract v1 — 9 wired events

`SessionStart, SessionEnd, UserPromptSubmit, PreToolUse, PermissionRequest,
PermissionDenied, PostToolUse, PostToolUseFailure, TurnCompleted`

- Registration: `.astrid/hooks.toml` → `{event, command, matcher?, timeout_ms?}`.
- Invocation: JSON payload on stdin; environment carries `ASTRID_EVENT`,
  `ASTRID_SESSION_ID`.
- Answer: exit `0` = allow; exit `2` = block (stdout is the reason); any other
  exit = warn (logged, never blocks).
- Fail-open on spawn error, and the fail-open itself emits a `hook.fired`
  event with `decision: "fail-open"`.
- Matcher: glob prefix on tool name (`fs_*`, `shell_run`, `*`).

## 4. Risk ladder & permission profiles v1

- Classes: `Safe` (read-only) → `Medium` (writes Astrid-owned data, and
  shell commands that only build, test, or work the local git tree) →
  `High` (code execution) → `External` (network egress).
- Profiles: `readonly` (Safe only), `auto` (default: Safe/Medium/External
  run; only genuinely dangerous commands ask — see below), `full` (everything
  runs; developer profile, warned at startup).
- The dangerous-command approval list (the user decides, every time):
  `rm -rf`, `git push` (plain or `--force`), `git reset --hard`,
  `git clean -f`, `git checkout -- .` / `git restore .` (mass discard),
  `chmod -R` / `chown -R`, `kill -9`, and `curl|sh` pipes. Never approvable:
  `sudo`, `mkfs`, `dd if=`, fork bombs, `shutdown`/`reboot`/`halt`/`poweroff`.
- Session approval memory: an approval granted once is remembered for the
  session for that exact call signature; a different command line still asks,
  and denials are never remembered. The memory lives in RAM only and clears
  with the session.
- The daily loop — `cargo build/test`, `npm test`, `make`, `go test`, running
  the user's own scripts, `git add/commit/clone/fetch` — classifies Medium and
  runs without a tap. That is deliberate: prompts that fire on every command
  train the user to tap through, which is how the one prompt that matters
  stops being read.
- Path confinement: every filesystem tool resolves through
  `confinement::resolve_within(root, path)` — canonicalized, segment-boundary
  checked, no `..` escape, symlink-resolved.
- OpenHands backend note (#7): server-side action confirmations ride these
  same approval events — `approval.requested` / `approval.resolved`
  surface the server's held actions through the same TUI row and Android
  sheet, and the decision flows back via `respond_to_confirmation`
  (`{"accept": bool, "reason": str}`, one round-trip per pending batch;
  headless callers are denied rather than hanging).

## 5. Provider ladder contract v1

- Order = config order. A rung serves only if configured (endpoint + model;
  key optional for keyless lanes). Rung failure ×3 → 30 s cooldown;
  Retry-After respected.
- `ladder_slid` (number of rungs skipped before the first serving rung) is
  reported on every turn — a silent slide is a measurement bug, not a feature.
- The offline provider is always last and always labeled `provider: offline`.
