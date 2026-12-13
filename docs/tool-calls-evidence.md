# Native tool-call support of the free rungs — raw evidence (2026-11-28)

Question: which built-in free rungs return native OpenAI `tool_calls` for the
prompt "run ls" with a `tools` parameter? Method: raw curl from this sandbox,
no API key (both rungs are keyless).

## kilo-auto/free — NATIVE TOOL CALLS: YES

`POST https://ai-gateway.kilo.ai/api/v1/chat/completions`, non-streaming
(`HTTP 200`, `2.22 s`), raw response (excerpt, unmodified):

```json
{"id":"gen-1795885766-dVk5vkfVgaI5FKCaTKRP","object":"chat.completion",
 "model":"nvidia/nemotron-3-ultra-550b-a55b:free","provider":"Nvidia",
 "choices":[{"index":0,"finish_reason":"tool_calls","native_finish_reason":"tool_calls",
  "message":{"role":"assistant","content":null,
   "reasoning":"The user wants me to run the `ls` command to list the contents of the current directory.",
   "tool_calls":[{"type":"function","index":0,"id":"call-d0594c86-2e99-4b66-84cb-7d338b221d25",
    "function":{"name":"shell","arguments":"{\"command\":\"ls\"}"}}]}}]}
```

Streaming (`"stream":true`) — 10 SSE chunks, tool call arrives as standard
`delta.tool_calls` fragments and closes with `finish_reason:"tool_calls"`:

```
data: {"choices":[{"delta":{"reasoning":"The", "reasoning_details":[{"type":"reasoning.text","text":"The","format":"unknown","index":0}]}}]}
data: {"choices":[{"delta":{"reasoning":" user wants me to run the"}}]}
...
data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-5eefbb13-…","type":"function","function":{"name":"shell","arguments":""}}]}}]}
data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"command\":\"ls\"}"}}]}}]}
data: {"choices":[{"delta":{"content":"","role":"assistant"},"finish_reason":"tool_calls"}]}
```

**Field-name caveat (real bug found by this test):** kilo streams reasoning as
`delta.reasoning` (OpenRouter/OpenRouter-style gateways), while our SSE parser
only read `delta.reasoning_content` (DeepSeek-style). 0.1.6.2 reads both.

## pollinations — UNPROVABLE TODAY (quota), text-protocol rung

`POST https://text.pollinations.ai/openai`, raw response (`HTTP 402`, 0.55 s):

```json
{"status":402,"success":false,"error":{"code":"FREE_LIMIT",
 "message":"Free limit reached: 100 replies a day per IP. It resets at 00:00 UTC, in 7 hours.",
 "timestamp":"2026-11-28T17:10:02.126Z"}}
```

The sandbox IP exhausted the anonymous 100/day quota (resets 00:00 UTC), so
native tool support cannot be proven today. Decision: `pollinations` is a
**text tool protocol** rung (the prompt teaches the model to emit one JSON
tool block; the core parses and runs it). If a later probe proves native
`tool_calls`, flip the rung to `native`.

## llm7 / ovhcloud — keyless chat proven, native tool call quota-blocked (2026-12-13)

Both rungs answered a plain chat request with HTTP 200 and no account:

```
POST https://api.llm7.io/v1/chat/completions
Authorization: Bearer unused
{"model":"gpt-oss:20b", ...}                       → HTTP 200

POST https://oai.endpoints.kepler.ai.cloud.ovh.net/v1/chat/completions
(no Authorization header)
{"model":"Mistral-Small-3.2-24B-Instruct-2506", ...} → HTTP 200
```

A follow-up tool-call probe hit the per-IP free budget instead of the model:
LLM7 returned `429 insufficient_quota` (free allowance spent) and OVHcloud
returned `429 API rate limit exceeded` (2 requests/minute per model per IP).
So native `tool_calls` are **advertised by both models but not yet proven
live**; both rungs use `native`, which is the OpenAI-compatible default and
degrades to a plain answer if the model ignores the `tools` array. A config
override can force `protocol = "text"` if a model misbehaves.

## Decisions encoded in 0.1.6.2

- `kilo-auto/free` → **native** tool protocol (proven above, stream + non-stream).
- `pollinations` → **text** tool protocol (unproven; falls back gracefully).
- `llm7` / `ovhcloud` → **native** tool protocol (chat proven; tool call
  unproven because the free budget was spent before the probe).
- Any rung that fails to answer its FIRST token within 30 s (configurable
  `first_token_timeout_secs`) is narrated as failed and the ladder slides.
