# Astrid 0.6.3 — the browser tools become opt-in

Build 3 of minor 6. `versionCode` 60300.

APK: `astrid-0.6.3.apk` (arm64-v8a, minSdk 35)
sha256: `50772044504605ad5a63dfa622ce5e95ad5fd660c6116278f0d13184f47f5004`

**If 0.6.2 crashed your app when you sent a message, this is the build to
install.** It puts the tool list back to exactly what 0.6.1 sent (28 tools) and
leaves the browser group off until you ask for it.

## What went wrong in 0.6.2

0.6.2 attached a browser host at boot and put five `browser_*` tools into every
model's tool list, on every device, with no way to turn them off. Two things
follow from that:

1. The prompt grew by five tool definitions. A small on-device model sitting
   near its context limit gets a bigger prompt than it had in 0.6.1.
2. If the model calls one of them, the WebView and the devtools socket are
   created for the first time. A WebView that fails there fails *natively*,
   which kills the process rather than raising a Kotlin exception.

Neither was proven on a real device before shipping — P0's device test had only
ever run against a fake engine. That was the mistake: a feature that can crash
the app shipped enabled, unproven, and invisible.

## What 0.6.3 changes

- **The group is off by default.** The session is built with the 28 builtins
  unless `browser.tools_enabled` is set in the `kv` table. The flag is read at
  session build time, so the tool list is 0.6.1's exactly.
- **Settings → Browser** is the gate. It shows the tool count, whether an
  engine is attached, the last engine error, and a "Check this device" button
  that creates the WebView, opens the devtools socket and asks it one CDP
  question. Only a probe that answers unlocks "Turn browser tools on". Turning
  it on rebuilds the core, so the menu changes without a relaunch.
- **Attaching can no longer kill the app.** `BrowserRuntime.attach` catches
  everything and records it in `lastError`; the boot call site is wrapped too.
  A device where the callback cannot be registered keeps chat on the 28
  builtins.
- **The state is visible.** `toolNames()` on the bridge returns the names the
  model will actually see, so "28" or "33" is a fact the app can print, not a
  claim.

## What to do if it still crashes

The crash is native, so the fix needs the log:

- With a PC: `adb logcat -b crash -d > crash.txt` right after the crash, and
  `adb shell ls /data/tombstones` (root) if a tombstone was written.
- The last lines of the crash buffer name the library (`libastrid_ffi.so`,
  `libwebviewchromium.so`) and the signal (`SIGSEGV`, `SIGABRT`, `SIGBUS`).
  That distinguishes a core bug from a WebView bug in one line.

Also worth reporting: which model (on-device GGUF, or a server on the LAN),
whether the reply had started before the crash, and whether it happens on the
first message or on every message.

## Verified

36 `astrid-core`, 35 `astrid-ffi`, 97 `astrid-tools`, 67 `astrid`, 186 Android.
The new `astrid-ffi` test pins the gate: with a host attached and the flag off
the registry holds 28 tools and no `browser_*` name; enabling it makes 33 and
includes all five; disabling it returns to 28.
