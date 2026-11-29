# Astrid Android build plan — Build 2 (v0.2.2, versionCode 2020)

> **Provenance note (honest):** the original `ASTRID_ANDROID_BUILD_PLAN.md`
> was never committed (it was one of the files lost in the Build 1 sandbox
> rollback — see `docs/audit.md` header and STATE.md history). This file
> RECONSTRUCTS the Build 2 scope from the surviving sources: the user's
> directive ("Build 2: streaming core and providers"), the capability
> radar's streaming sections (§26 Streaming modes, §27 Narration, §28
> Thinking stream, §29 Stream lifecycle), `docs/audit.md` row 16's
> documented caveat (doc ahead of code on `delta.reasoning`), and
> `docs/radar/decisions.md` A.20's named gap ("time-to-first-token and
> per-rung latency … could record — usage channel"). From now on the plan
> lives in-tree and survives rollbacks.

## Scope (four features, each with tests)

1. **Reasoning-stream parser parity** (audit row 16 caveat, radar §28).
   The OpenAI-compatible pump accepted only `delta.reasoning_content`
   (DeepSeek style). Providers that send `delta.reasoning` lost their
   thinking stream entirely. Both keys now feed the Thinking channel.

2. **Usage/token telemetry on the stream** (radar §26 "usage/token
   telemetry streaming", §29 `usage.updated`, decisions A.20 gap).
   - `openai.rs` parses per-chunk `usage` objects (the
     `stream_options.include_usage` chunk has an empty `choices` array and
     previously fell through the early `continue`) and the non-streaming
     body's `usage`.
   - `ChatResponse` carries it (`usage: Option<Usage>`); the offline agent
     reports None (it runs no model).
   - The session folds it into the turn receipt: the completion narration
     grows `· first token in N ms · M tok`, and `TurnReport`/FFI
     `TurnReply` expose `ttft_ms` + `usage` so callers get the numbers,
     not just prose.

3. **Per-rung health surfaced** (radar §15 routing health, decisions A.20).
   The ladder's internal `RungHealth` (consecutive failures, armed
   cooldown, last error) becomes observable: `ladder.health_snapshot()`,
   FFI `rung_health()`, and the Settings › Providers screen renders a
   health line per rung (failures / cooldown / last error) next to the
   rung description. A cooling rung says WHY it would be skipped.

4. **Version & evidence**: VERSION `0.2.2`, versionCode `2020` (gradle
   formula unchanged: minor·1000 + phase·10 + fix), CHANGELOG entry,
   audit.md rows 16 (caveat resolved) and 37-39 (new Build 2 features).

## Non-goals this build

- Structured-output / JSON-argument streaming, multimodal and audio
  streams (radar §26) — no provider in the current ladder sends them.
- Interrupt acknowledgment events (`interrupt.acknowledged`) — the cancel
  path already narrates "cancelled by user"; formal lifecycle events stay
  with the envelope taxonomy from Build 1.
- Cross-device streaming — out of scope (radar §24).

## Verification gate

Rust: openai usage/reasoning tests, ladder usage test, health snapshot
cooldown test, session receipt test (ttft + tok in the completion line).
Kotlin: bindings regenerated, BridgeJvmTest health check, TurnStreamTest
usage-chunk narration check. Full suite before APK; failures listed
honestly if any remain.
