# Astrid 0.6.0 — the GitHub write path, run for real

0.5.0 shipped a connector that could read a repository, open an issue and open
a pull request. Everything past that — reading a PR, reviewing it, editing it,
merging it — was untested, and the parts that write had never been pointed at
the real API. This release closes that gap by making the claim checkable
instead of plausible.

## Five tools, and the gate asks every time

| Tool | Risk | What it does |
|---|---|---|
| `github_pr_view` | External | title, state, branches, mergeability, counts, body |
| `github_pr_files` | External | per-file status, additions, deletions, patch |
| `github_pr_review` | Write | APPROVE / REQUEST_CHANGES / COMMENT, with a body |
| `github_pr_update` | Write | title, body, base, open/closed |
| `github_pr_merge` | Write | squash / merge / rebase, with an optional message |

Reads are External, so they run and are logged. Writes are Write, so the
approval gate stops each one — merging a PR is not a decision an agent takes
alone. `event` is limited to the three GitHub accepts, and a review that is not
an approval must carry a body; both are refused before the request leaves the
device, with the reason in the message.

A merge answers honestly. GitHub returns 200 for a PR it declines to merge, so
the tool reports `was not merged: <GitHub's own message>` rather than a tick.

## The proof

`live_pr_loop_works_end_to_end` is an ignored test that drives the whole loop
through `api.github.com` with the tools themselves:

```
created astrid-live-base-1796969...  →  head branch  →  wrote docs/live-check-…md
→  opened PR #1  →  pr_view  →  pr_files  →  review (COMMENTED)  →  pr_update
→  pr_merge (merged)  →  both branches deleted
```

1 passed in 11.21 s. The default branch was never touched: the PR merged into a
throwaway base branch, and both branches were deleted afterwards. The only
residue is one closed PR, which is the receipt.

The tool registry is now 28 builtins, and the capability report says 28.

## Two flakes, found by the bigger catalog

Neither was caused by the new tools; a longer system prompt made both surface.

- **The session fake read only the headers.** It decided whether it had seen a
  tool result by scanning the bytes it had read so far, and it stopped reading
  at the blank line. When TCP delivered the body in a later segment the fake
  saw no tool result and replayed phase 1 forever, so the turn burned its
  eight-step budget and ended `Unverified`. It now reads `Content-Length`
  worth of body before deciding.
- **The dream dedupe test leaned on the clock.** `created` has second
  precision, so a `remember()` and a `plant()` in the same second tied, and the
  keeper fell to an id comparison — a coin flip that failed roughly one run in
  five under load. The planted page is now pinned one second later, so "the
  older page wins" measures what it claims.

## Also in this release

- **Retry on the interrupted-turn banner.** The marker already recorded the
  request; the banner now offers Retry beside Dismiss. It is a button, not
  automatic: the dead turn may have had side effects, so re-sending is the
  user's decision.
- **CI.** `.github/workflows/ci.yml` runs the Rust workspace and the Android
  unit tests on every push and PR. The `.so` files are build outputs and stay
  out of git, so CI builds the host core for Robolectric first. The one test
  that fetches a live URL is skipped by name, so a network hiccup never reads
  as a broken diff.

## Numbers

- Rust: 290 tests, 0 failures (`cargo test --workspace`).
- Android: 162 tests, 0 failures (`./gradlew testDebugUnitTest`).
- APK: `astrid-0.6.0.apk`, versionCode 60000, sha256
  `456752d2a76cea6a07a61b522ac4fa823d787dade4fdc03d84315743987551e1`.
