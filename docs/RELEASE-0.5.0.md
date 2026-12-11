# Astrid 0.5.0 — phases 0–5 closed, and the field report answered

The 0.3.4 problem report pasted in chat listed five process exits and ended
with "no crash or watchdog record yet". Read properly, that report says the
app never crashed: it was reclaimed by the system, swiped away, or replaced by
an install. The report did not say so, and when the reclaim landed mid-turn
the turn simply vanished. Both are fixed here.

## What the five exits actually were

| Line | Meaning |
|---|---|
| `OTHER — [Process eclaim scene app launch] reclaim_process_start` | the system reclaimed the process under memory pressure |
| `USER REQUESTED — [REMOVE TASK] remove task` | you swiped the app away |
| `PACKAGE UPDATED — installPackageLI` (×2) | the installer replaced the build |
| `OTHER — [Swipe-up clean] manual_swipUpClean` | the launcher cleared the task |

Every exit line now carries a plain-English verdict, and the report opens with
one sentence over the last five:

```
verdict: no crash or ANR in the last 5 exits (2× was reclaimed by the system
under memory pressure — not a crash, 1× was swiped away by you — not a crash,
2× was replaced by an install — not a crash)
```

A real fault still says so: `crashed (uncaught exception) — a real problem`,
and the verdict counts it. The About screen shows the verdict above the last
problem.

## A turn that dies with the process now says so

Starting a turn writes `diagnostics/turn-in-flight.txt`; finishing it — either
way — deletes the file. If the process is reclaimed mid-turn the file
survives, and on the next launch the chat says once:

> Astrid was stopped at 00:48:36 while this turn was running. The turn did
> not finish.

The report carries the same line while the marker exists, so a "the answer
never came" complaint has an answer. Dismissing the banner consumes the
marker; the report can still be copied afterwards.

## Phases 0–5, closed and green

| Phase | What it does | Proving tests |
|---|---|---|
| 0 (0.4.0) | read-only shell runs free; a missing program is named; quoted paths resolve | `gate` classifier tests, `confinement::quoted_paths_resolve…`, `shell::a_program_that_is_not_installed…`, `TurnStreamTest.aReadOnlyCommandRunsWithoutAnApproval` |
| 3 | a turn that ends while you are elsewhere raises a notification | `TurnNotifierTest` (3) — nothing posted in the foreground, LOW importance, long answers truncated to one line |
| 4 | a long turn promotes to a foreground service with a named notification and a working Stop | `TurnServiceTest` (4) — promote, stop/demote, manifest subtype, rationale copy |
| 5 | approvals: the popup, approve/deny, the sandbox guard, the approval list | `ApprovalFlowTest` (5) — read-only runs free, risky asks, deny blocks, approve runs, an escape is refused |
| 6 | process death mid-turn is reported honestly | `DiagnosticsTest` (9), `InterruptedTurnTest` (1) |

Phase 3 had no test before this release — it was written from reading the
code, not from a failing test. It has one now.

## Verified

- **161 Android tests, 0 failures**; Rust workspace green (`RS_EXIT=0`).
- APK: `versionCode` 50 000, `versionName` 0.5.0, core in the APK reports
  0.5.0, 38 858 160 bytes.
- The GitHub write path still has not run against the live API.

sha256: ce0d69a2ff91c1b4b7f7ab74f0205619b05d0e3bd0070a6266ac8f2908337c73
