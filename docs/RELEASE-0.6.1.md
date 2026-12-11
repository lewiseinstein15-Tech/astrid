# Astrid 0.6.1 — the smoothness pass, and the browser's foundation

Build 1 of minor 6. `versionCode` 60100.

APK: `astrid-0.6.1.apk` (arm64-v8a, minSdk 35)
sha256: `201edca0cfbeda369df806647d21982bd8a0f44b359994011701d5218589dd8d`

Two things landed since 0.6.0.1: the browser sandbox's first phase (a seam and
an engine, no user-facing tool yet) and a pass over the chat UI for streaming
smoothness.

## The chat no longer does quadratic work per token

Four separate problems, found by reading the streaming path, not by guessing:

**The markdown was re-parsed on every delta.** `MarkdownText` ran
`remember(text) { parseMarkdown(text) }` on a string that grows by a token every
60 ms, so a 3 KB answer was parsed end to end roughly 300 times. `MarkdownStream`
now keeps the blocks that a blank line has already closed and parses only the
growing tail. An unclosed code fence is not a boundary, so a fence that spans
blank lines stays one block. Tested at every split point of six documents: the
incremental result equals the one-shot parse, and closed blocks are carried
forward by identity.

**The state was written once per delta.** An envelope can carry dozens of
deltas; each one appended to `answer`, copying the whole string and waking the
UI. The fold now collects into a `StringBuilder` and assigns once per envelope.

**The whole bubble recomposed for one token.** `LiveTurnBubble` read every field
of the turn state, so a token rebuilt the plan, the narration, the tool cards
and the thinking block above it. The bubble now reads four `derivedStateOf`
booleans and each section reads its own slice inside its own composable.

**The transcript did not follow the stream.** Only a *new message* scrolled; a
growing answer walked off the bottom of the screen. Growth of the last item is
now tracked and scrolled by exactly the new pixels, and a user scroll turns
following off, so the view never yanks you back mid-sentence.

## Smaller things that made it feel better

- Narration lines fade in as they land (180 ms) instead of appearing between
  frames.
- The thinking block follows its newest line. It used to show the oldest line,
  in a fixed 110 dp window that left a brown hole under three short lines; it
  now hugs its content up to 132 dp.
- The status line reads the ticker instead of calling `System.currentTimeMillis()`
  inside composition, so the seconds advance without a state change.
- `LazyColumn` items declare a `contentType`, so recycled rows keep their shape.
- The stream poller runs at 60 ms while events arrive and 180 ms while they do
  not — an idle turn used to cross the bridge 16 times a second for nothing.

## The browser sandbox, phase 0

`astrid_core::browser::BrowserHost` is the seam: a policy-checked host trait with
two implementations behind it (a real WebView/CDP engine and a fake for tests).
Policies in this phase: `check_navigable` refuses non-http(s) schemes, private
addresses and link-local hosts before a page loads, and `classify_irreversible`
marks the actions that need approval. A device test drives the engine.

**What this does not do yet:** there is no browser tool in the pipeline, no
perception, no identity, no profile. The runtime is not started at app boot. P0
is a foundation; if you were expecting a browser you can ask Astrid to use, it is
not in this build.

## Tests

- 292 Rust tests (unchanged since 0.6.0.1) — the workspace builds and its suite
  is green.
- 186 Kotlin/Robolectric tests, 0 failures. Seven are new: five for the
  incremental markdown parser and two that render a real mid-turn state through
  the new section split.

## What is not proven

Frame timings. The smoothness work is a complexity argument plus a visual check
of a rendered mid-turn state, not a frame trace — no device was attached to the
build. If it still stutters on a long answer, the next step is a Macrobenchmark
with `FrameTimingMetric`, which needs a phone.

## Install

Download the APK below and open it on the phone (allow install from this
source). It installs over 0.6.0.1.
