# Astrid 0.6.4.2 — the unload wins against a zombie generation

Fix release of 0.6.4.1. `versionCode` 60402.

## What the 0.6.4.1 device run showed

The 0.6.4.1 field test put the fix in front of the exact death it was written
to stop — and the unload never fired. The UI hid mid-prefill of a live
on-device turn, `onStop` called the unload, and the unload sat down behind the
engine lock to wait its turn, exactly as the 0.6.4.1 tests promised it would.
The zombie generation — a turn nobody was watching anymore — held the slot for
minutes of phone-time, the weights stayed resident the whole while, and on the
0.6.4.1 phone the low-memory killer arrived first and took the process.
0.6.4.1 made the app a promise its own field report broke: the unload must
win.

## What 0.6.4.2 changes

- **The abort flag goes up first.** `unload_all_engines()` raises each engine
  slot's abort flag BEFORE waiting for its mutex. A live generation polls its
  sink at every 64-token prefill-chunk boundary and every decoded token; the
  abort makes it step out at the next boundary instead of at the end of a
  reply nobody is reading. The weights go back promptly, and the process is
  around to serve the next turn.
- **An abandoned receiver stops the engine on its own.** The sink now returns
  whether to continue (`on_delta` on `TextGen` returns a bool): a closed
  channel — the ladder's first-token timeout drops the receiver and slides to
  the next rung — reads as "stop" with no unload involved. The slot is free
  the moment the UI hides.
- **The old wait-behind-the-lock guarantee is gone on purpose.** The 0.6.4.1
  test that pinned it (`unload_all_waits_for_a_live_turn…`) is replaced by the
  two 0.6.4.2 contract tests:
  `unload_aborts_a_live_generation_and_takes_the_weights_back` and
  `an_abandoned_receiver_stops_the_generation_on_its_own`.

## Verified

Rust workspace (CI's command, network test skipped): **366 passed, 0 failed**.
On device (evidence run, API-35 emulator, slow-clock): HOME pressed
mid-prefill → the zombie aborted at its next chunk boundary →
`local.model.unloaded ("ui hidden")` landed in the Live trace → PSS fell
543 MB → 89 MB → the process stayed alive at +30 s, +90 s, +270 s and after
relaunch, and answered the next turn.
