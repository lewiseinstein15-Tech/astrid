# Astrid 0.3.4

The connector can work on the repo, not just look at it.

## What changed

Four new tools, all fixed endpoints on api.github.com:

- `github_read_file` — a file's text at any ref, or a directory listing.
- `github_write_file` — create or replace a file and commit it.
- `github_create_branch` — branch from the default branch or any ref.
- `github_open_pr` — open a pull request from a branch that has commits.

The token from 0.3.3 is used for all of them.

## The approval change

Until now every tool that touched the network asked first, so reading a repo
cost a tap and so did reading a web page. Prompts that appear constantly stop
being read, which makes the one that matters useless.

Risk now distinguishes egress from damage:

- `external` (web fetch, repo reads) — allowed under the default profile.
- `write` (new) — commits, branches, pull requests — asks first.
- `high` (code execution) — still asks first.

The gate still denies anything destructive outright, and the readonly profile
still allows nothing but safe tools.

## What is checked

- A path cannot climb out of the repo: `..`, backslashes and empty segments
  are refused; a leading slash is simply dropped.
- A branch name cannot be a flag: it must start with a letter or digit and
  contain only `A-Za-z0-9._/-`.
- The base64 GitHub returns is decoded after its 60-character line wrapping.
- No URL is ever built from model input: only the repo, path, branch and
  ref values are interpolated, and those are validated or percent-encoded.

## Verified

- 151 unit tests pass.
- A new test asserts the registry actually contains all seven GitHub tools.
  0.3.4 was first built without them registered — the code compiled, the
  tests passed, and the tools were absent from the binary. The APK is now
  checked for the tool names inside the shipped core.
- The core in the APK reports 0.3.4; `versionCode` is 30_400.

sha256: 8e5a42a433cd846a89f9f256aa0b7ddea7d0f17ed186719c58655cdfd76ae138

## Honest limits

The write path has been exercised in unit tests for parsing, validation and
decoding, not against the live API: this session had no connected token to
write with. The endpoints follow the documented Git Data and Contents APIs,
but the first real commit is the real test. If a write fails, the error says
which HTTP status GitHub returned.

Still missing: updating and reviewing pull requests, deleting branches, and
reading a file larger than 1 MB (the API refuses those; git blobs would be
the way).
