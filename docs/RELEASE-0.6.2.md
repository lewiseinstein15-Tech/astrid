# Astrid 0.6.2 — the browser becomes a tool

Build 2 of minor 6. `versionCode` 60200.

APK: `astrid-0.6.2.apk` (arm64-v8a, minSdk 35)
sha256: `3f030a3c3bd6d78067ae293919125ae1f09d9ad83e21c75500744c0b07c1a935`

0.6.1 built the browser's seam and engine and shipped no tool. This release
turns it into something the agent can use: five tools, in the same pipeline as
`shell_run`, with the same receipts.

## What the agent can do now

| Tool | Risk | Auto profile | What it does |
|---|---|---|---|
| `browser_open` | External | allow | navigates, returns the title, the text and numbered clickable elements with coordinates |
| `browser_observe` | Safe | allow | re-reads the page it is already on; no navigation, no reload |
| `browser_screenshot` | Medium | allow | writes a PNG into the app's own data dir and says where |
| `browser_act` | Write | **asks** | clicks at (x, y) and reports `navigated`, `changed` or `no_effect` |
| `browser_close` | Medium | allow | drops cookies, storage and the page |

The point of a real browser over `web_fetch` is the page that only exists after
its JavaScript runs. `browser_open` waits for the page to settle, then reads
what the renderer produced, so a model can answer from a page a plain HTTP
fetch would return empty.

## Why the tools are conditional

`ToolRegistry::with_builtins_and_browser(host)` adds the five tools only when a
`BrowserHost` is attached. The TUI has no WebView; a phone whose WebView refused
the debug socket has none either. Both keep the 28 builtins and never show a
tool that would fail on the first call. The Android app attaches at boot and
reports 33.

Attaching is cheap on purpose: `BrowserRuntime.attach` stores the app context
and hands the bridge a callback. The WebView, the virtual display and the CDP
socket are created by the first browser call, so a device that never browses
never pays for one, and boot time does not change.

## Two verbs joined the seam

`observe(session)` reads the open page without navigating — a reload can
resubmit a form, so a second look must not be a second request. `close(session)`
clears cookies, web storage, cache and history and returns to `about:blank`,
leaving the engine up for the next open.

Both crossed the whole seam: the `BrowserHost` trait, the UniFFI callback
interface (the Kotlin bindings were regenerated), `CallbackHost`, and the Kotlin
runtime. Nothing was added to the model-facing surface except the five tools.

## What is proven, and how

Three layers of tests, all green: 36 in `astrid-core`, 35 in `astrid-ffi`, 97 in
`astrid-tools`, 67 in `astrid`, 186 in the Android suite.

- **Unit** (`astrid-tools`): the rendered page (title, text, refs), a refused
  `http://127.0.0.1` that never reaches the engine, `observe` surviving a page
  that refuses the refs script, a click with one coordinate missing, a
  screenshot whose bytes start `\x89PNG`, a close that names its session.
- **Pipeline**: `browser_open` through `dispatch()` pairs started with
  completed and records risk `External`; `browser_act` raises exactly one
  approval and only then reaches the engine; a denied click never reaches it.
- **Turn**: a mocked model calls `browser_open` on `https://example.com/`. The
  engine is asked for exactly that URL, the page text lands in the tool result
  the model sees, and the receipt says `External`.

What is *not* proven, and is not claimed: whether a real WebView on a real ROM
answers the CDP calls `observe` needs (0.6.1's probe risk is unchanged), and
whether a model on a device picks `browser_open` over `web_fetch` for a page
that needs JavaScript. The turn test proves the wiring; it cannot prove the
model's judgement.

## A click asks every time, on purpose

§2.4 of the browser architecture planned a site grant: ask once per host, then
let harmless clicks through. That needs perception to carry an accessible name,
so a click on "Buy" can always ask regardless of the grant. P1's refs are a tag,
a label and a coordinate, and the label comes from the page — the hostile
input. Until the accessibility tree is fused in (P2), `browser_act` asks for
every click. One extra tap, never a wrong one.

## Smaller things

- `BrowserRuntime.probe()` now starts the engine on first use instead of
  reporting "unattached", so the capability card is honest on a cold start.
- The `BrowserHostCallback` test fake in `astrid-ffi` stopped ignoring its
  session argument (a warning, not a bug).
- The browser architecture doc gained §13: what P1 built, the two deliberate
  deviations from the plan, and what remains unproven.
