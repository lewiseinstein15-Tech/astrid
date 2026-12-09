# Astrid 0.3.5

Two things found while closing out 0.3.4. The first would have bitten on the
first real use; the second was my own test lying to me.

## The connector asked for no permission

The device-flow request sent only `client_id`. GitHub reads a missing scope as
"none", which yields a token that can read public repositories and nothing
else: no private repositories, no issues on them, no commits.

It now asks for `repo`, and the verification page shows that scope to the user
before they approve. A test asserts the scope is in the request body.

Anyone who connected on 0.3.2–0.3.4 holds a token without it. Disconnect and
connect again; the old token stays as limited as it was.

## A test that failed half the time

`theFinishedPlanRidesWithTheMessageInsteadOfPinningToTheTop` failed in two of
three runs, and my first guess — a stuck "busy" state in the app — was wrong.
Dumping the screen at the timeout showed the turn had finished, the answer was
on screen, and the trace was attached: the app was right, the test was wrong.

It waited for the live streaming bubble to appear. The fake provider answers
in about forty milliseconds, so the bubble can begin and end between two
frames and the test can miss it entirely. It now waits for the answer, which
is what the test was actually about, then asserts the end state. Three
consecutive runs of the class pass.

## Also in this release

- The read path is confirmed against the live API: a directory listing, a
  file's text, and a 404 for a missing path. It is an ignored test —
  `GITHUB_TOKEN=… cargo test -p astrid-tools -- --ignored live_api`.
- A tool that is written but not registered is invisible and absent from the
  binary. A registry test now checks all seven GitHub tools.

## Verified

- 152 unit tests pass, no failures.
- Core in the APK reports 0.3.5; `versionCode` is 30_500.
- The write path has still never run against the live API. There is no token
  here with a repository to write to, and I will not push a test commit into
  yours without asking.

sha256: 05ef51b0c9776dc429dde07ffd79d33dc0acb2048817f421b980a2ca6c14b530
