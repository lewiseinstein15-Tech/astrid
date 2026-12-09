# Astrid 0.3.0

The release where the app stops guessing and starts reporting.

## What changed

**A workspace shell.** A new first row in the drawer answers "what is in
here?": the model that would answer, whether anything is waiting on you, and
how many chats, memory pages, agents, connectors and MCP servers exist, plus
today's receipts. Each card opens the screen that owns the thing it counts.
A store that cannot be read says "unreadable" with the core's own message
instead of showing a zero.

**A path in with no key.** Local models is a first-class screen now, not a
section buried in Settings, and the workspace model card leads there when
nothing is configured. A fresh install can download a small model and answer
questions without an account.

**Connectors.** `github_repo`, `github_issues` and `github_comment` talk to
`api.github.com` and nothing else, so the token cannot be aimed at another
host. Posting a comment is External risk: it asks first, and the receipt
lands in the audit log.

**Memory consolidates.** `mem_dream` merges exact duplicates into the oldest
copy (tombstone plus a `superseded_by` edge) and links pages whose titles
share two significant words. Nothing is deleted, nothing is invented, and a
second run reports "nothing to consolidate".

**A timeline, and a turn that says it finished.** The live trace groups
receipts by day ("Today · 12"), and a turn that completes while the app is in
the background posts a low-importance notification with the first line of the
answer.

**Chat honesty fixes.** One drain lock instead of two racing pollers; the
trace is bound to the assistant message the turn actually created; the
optimistic user row is dropped once the server echoes it back.

**In-app updates.** About checks the latest release, offers it only when the
tag is strictly newer, downloads the APK, verifies the published digest, and
installs it through the FileProvider. With no published release it says so
rather than pretending.

## Install

Sideload over an existing debug build (this APK is debug-signed; a store
signature is a later change):

```
adb install -r astrid-0.3.0.apk
```

sha256: eb4ca45ba1cd6501b6f123ef131dce8e9fc01700e5f437a116de55fb768e1378

The updater reads that line from this release's body, so the digest has to
stay in the published text verbatim.

## Known

`TurnStreamTest.theFinishedPlanRidesWithTheMessageInsteadOfPinningToTheTop`
times out waiting for the live bubble when the whole class runs and passes
alone — an ordering problem in that class, not in the app. Everything else
is green: 136 Android tests, and the full Rust workspace.
