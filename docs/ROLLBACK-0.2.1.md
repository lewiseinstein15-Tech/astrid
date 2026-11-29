# ROLLBACK-0.2.1 — how to undo Build 1

Build 1 (v0.2.1, versionCode 2010) adds the radar-Q envelope + radar-K registry surface. It changes no existing behavior contract: every 0.1.6.2 surface keeps its semantics, and the new tables (`envelope_events`, `capabilities`) are additive `CREATE TABLE IF NOT EXISTS` — an old binary ignores them, a new binary creates them on an old database. Rollback is therefore safe in both directions.

## When to roll back

- The Capabilities screen misreports (statuses wrong, rows missing) — registry/audit disagreement.
- Envelope writes slow the audit path measurably (both drains now write two rows per event instead of one).
- Any new crash implicating `envelope.rs` / `registry.rs` / the `capabilities` FFI surface.

## Steps (the sandbox/phone side)

1. **Code**: rewind main to the pre-Build-1 docs commit:
   `git -C /home/z/my-project/astrid reset --hard f3f45ff` (docs only, no code changes), or to the 0.1.6.2 tree: `git reset --hard 8f7b931`. Never force-push: if the revert must be published, commit a revert commit on top instead (`git revert <build1-commit>`).
2. **Version**: `VERSION` goes back to `0.1.6.2`; gradle then computes versionCode 602 with the OLD formula — if you keep the new formula in `android/app/build.gradle.kts`, 0.1.6.2 computes 1062. Pick one:
   - keep both the old VERSION and the old formula line (`versionCode = astridPhase * 100 + astridFix`), or
   - ship a 0.2.1-fix (e.g. VERSION `0.2.2` → versionCode 2020) instead of rewinding.
3. **Data**: no migration needed. The SQLite file keeps `envelope_events`/`capabilities` rows; they are inert for a binary that doesn't read them. Deleting them is optional cleanup:
   `sqlite3 astrid.db "DROP TABLE IF EXISTS envelope_events; DROP TABLE IF EXISTS capabilities;"`
4. **Rebuild**: run the pipeline (release cdylib → bindgen → test natives → arm64 → assembleDebug), confirm with `aapt dump badging` that versionCode/versionName match what you intend to ship.
5. **Install over**: a debug APK with a HIGHER versionCode installs over 2010; a lower one needs an uninstall first (user-visible data loss — the chat transcript lives in the app database).

## What stays true after rollback

- The docs (audit.md, radar/decisions.md, the radar master) remain valid — they describe the 0.1.6.2 tree plus Build 1; only the Build 1 rows become "planned" again.
- The 0.1.6.2 test suite is the acceptance gate for the rewound tree: 56 Kotlin tests + the Rust workspace, all green on 8f7b931 before Build 1 started.
