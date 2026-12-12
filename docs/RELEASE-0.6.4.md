# Astrid 0.6.4 — the on-device turn stops killing the process

Build 4 of minor 6. `versionCode` 60400.

APK: `astrid-0.6.4.apk` (arm64-v8a, minSdk 35)
sha256: `cec9f787b3d471f58eca079ae6c40f3a414a3779a0ef90e8c72effc297bad56a`

## What the report said

```
exit: LOW MEMORY at 16:02:32 — was killed for memory — not a crash [[lmkd subreason]]
```

Four of those, and no crash. So this was never a segfault: the system's
low-memory killer ended the process because the app asked for more RAM than
the phone had. The "Test this model" result explains why the test never showed
it — `2 tokens in 14.9s` is a twenty-token prompt. A chat turn is not.

## The two bugs

1. **One forward pass over the whole prompt.** Candle materialises the
   attention matrix for every position it is given: `[heads, seq, kv_seq]` in
   f32, and again for the softmax. At 3,000 prompt tokens on a 12-head model
   that is well over a gigabyte of transient memory, on top of the 1.6 GB of
   weights. That spike is what the killer reacts to, and it happens on the
   first send.
2. **The prompt budget ignored the tool menu.** It subtracted the system
   prompt, then appended the tool teaching on top. The 28 builtins serialise
   to ~10,060 characters (~2,500 tokens) — most of a 4,096-token context
   before the user's question is in it. The engine then trimmed tokens off the
   *front*, which is the system prompt and the first half of a JSON schema, so
   the model answered with its instructions cut in half.

## What 0.6.4 changes

- **Prefill is chunked at 64 tokens.** The KV cache carries state across
  slices, so the reply is the same and the peak is tens of MB instead of
  gigabytes.
- **One budget for the whole prompt**, derived from the model's context
  (3 chars/token, capped at 24k chars). The menu is trimmed from the last tool
  down and dropped entirely when it cannot fit; the question always survives.
  With a 4k context: ~10.7k characters, ~20 of the 28 tools, and a real
  conversation.
- **Weights are released on memory pressure.** `onTrimMemory` at
  `RUNNING_CRITICAL` or above unloads the model on a worker thread (never the
  UI thread — the engine mutex is held for a whole turn). The next turn
  reloads it. Surviving in the background matters more than a warm model.
- **The test prints the rate**: `2 tokens in 14.9s (0.1 tok/s) · too slow for
  chat on this phone`.

## About the model on this phone

Hammer 2.1 1.5B at ~0.1 tok/s is not a chat model on this hardware — a
150-token answer is 20+ minutes, and 1.6 GB of weights leaves the phone with
little room for anything else. SmallLM2 360M (~600 MB) or Qwen2.5 0.5B
(~1 GB) is what chat needs here. The download screen now says the rate after
the test instead of leaving you to work it out.

## Verified

72 `astrid-providers` (5 new: menu trimming, drop-all, template budget, budget
arithmetic, unload/reload), 97 `astrid-tools`, 36 `astrid-core`, 36
`astrid-ffi`, 186 Android.

The new tests pin the exact regressions: with 28 tools and a 4k context the
prompt stays inside the budget, keeps the user's question and the first tools,
and drops the last ones; with a 512-token context it sends the turn alone
rather than a menu the model cannot read; `unload()` returns the weights and
the next `warm()` loads them again.
