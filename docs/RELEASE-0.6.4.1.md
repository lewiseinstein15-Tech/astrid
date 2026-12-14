# Astrid 0.6.4.1 — the weights go back when the phone looks away

Fix release of 0.6.4. `versionCode` 60401.

## What the field report said

Same phone, rebuilt 0.6.4 (build 60400), five exits — and the verdict was
already good news: **no crash, no ANR**. But the exit classifier showed where
the remaining pain lives:

```
exit: LOW MEMORY at 2026-12-14 03:24:49 — was killed for memory — not a crash [[lmkd subreason]]
exit: USER REQUESTED at 2026-12-14 03:19:49 — was swiped away by you
exit: OTHER at 2026-12-13 05:21:14 — was reclaimed by the system under memory pressure — not a crash
exit: LOW MEMORY at 2026-12-12 16:08:36 — was killed for memory
exit: LOW MEMORY at 2026-12-12 16:02:32 — was killed for memory
```

Four of five exits were the system taking memory back. 0.6.4 fixed the
*transient* spike (the gigabyte attention matrix during prefill); this report
shows the *steady-state* problem: between kills, the process sat in the
background holding a 270 MB–1.1 GB model that nothing was using. The telling
sequence: the user swiped the app away at 03:19:49 — and the process, still
clutching the weights, survived five more minutes as a cached app before lmkd
ended it at 03:24:49. `onTrimMemory` was already unloading on
`RUNNING_CRITICAL`, and the watchdog even caught `Thread-8` mid-unload — but a
trim callback is a courtesy the killer does not always pay a cached process,
and by the time it comes, the app is already the fattest candidate on the
phone.

## What 0.6.4.1 changes

- **The UI hiding is the signal, not a trim level.** `MainActivity.onStop` now
  releases the on-device weights on its own terms — onStop is guaranteed, the
  trim callback is not. Nothing in the background needs the model (TaskWorker
  only writes audit rows); a live turn finishes first, because each engine
  drops under its own mutex. The next local turn pays the reload (~10 s once);
  a backgrounded Astrid costs the phone nothing.
- **Every resident engine, not just the configured one.** `unload_local_model`
  used to rebuild a provider for the *currently configured* path and unload
  that. Switch models once and the replaced rung's weights stayed behind in
  the process-wide engine map forever — two models' RAM, one of them dead.
  The new `unload_all_engines()` clears the whole map (each engine behind its
  own lock, so a live turn still completes). `install_local_model` and
  `remove_local_model` call it too: the moment the config points elsewhere,
  the old weights are stranded dead memory.
- **The release is an event, not archaeology.** When weights are actually
  dropped, the app writes `local.model.unloaded` (with the reason — "ui
  hidden", "memory complete", …) to the Live trace. The next field report can
  show the drop with a timestamp instead of inferring it from the watchdog.
- **The policy is one testable place.** `LocalModelMemoryPolicy` decides when
  the weights are surrendered (foreground: only the desperate trim levels;
  hidden UI: always), and the JVM tests pin it. `unload_local_model()` with
  nothing resident is a verified no-op — it now fires on every backgrounding
  and must never throw or lie.

## Verified

Rust workspace (CI's command, network test skipped): **365 passed, 0 failed**
— 75 `astrid-providers` (two new: switching models strands the old rung until
`unload_all_engines` takes it back; the unload waits for a live turn, the turn
finishes untouched, the weights go after), 39 `astrid-ffi` + the skipped
network test (one new: unload is a safe no-op with nothing resident, including
with a model installed but never warmed). Android JVM: **195 passed, 0 failed**
(three new policy tests, one new bridge smoke test).
