# Astrid 0.6.0.1 — the audit, run on the code

Build 1 of 0.6.0. `versionCode` 60001, `versionName` `0.6.0.1`.
APK: `astrid-0.6.0.1.apk`, arm64-v8a only, minSdk 35, targetSdk 36.

This is the release where the codebase was audited and the findings were
fixed, not just listed. Four changes, each with a test that would fail if the
fix were reverted.

## 1. The audit log is bounded

`crates/astrid-ffi/src/store.rs` wrote an audit row per event and an envelope
row per radar-Q envelope, forever. Nothing pruned. A phone in daily use grows
that SQLite file by a few MB a month and never gives it back.

Now: `events` and `envelope_events` keep their newest `EVENT_CAP` /
`ENVELOPE_CAP` rows (20 000 each). The prune runs at open — so a log that grew
before this release is trimmed on first launch — and then every `PRUNE_EVERY`
(2 048) writes. The open also runs `wal_checkpoint(TRUNCATE)` so the freed
pages return to the filesystem instead of sitting in the WAL.

The cursor contract is unchanged: `replay_envelopes(since)` asks for
`id > since`, so a client holding a cursor below the floor resumes at the
floor rather than losing the stream.

TESTED: `the_audit_log_is_bounded_and_keeps_the_newest_rows`.

## 2. The database is not backed up to the cloud

Provider API keys and the LLM session key are stored in plaintext in the
SQLite `kv` table, at `filesDir/astrid.db`. Android's default is
`allowBackup="true"` — that file, keys included, was eligible for upload to
the user's Google Drive, where a restore on another device would hand it out
without a prompt.

Now:

- `android:allowBackup="false"` in the manifest.
- `res/xml/data_extraction_rules.xml` (Android 12+): every domain
  (`root`, `file`, `database`, `sharedpref`, `external`) excluded from
  `cloud-backup`.
- `res/xml/backup_rules.xml` (Android 11 and older): the same exclusions.
- `device-transfer` still includes the data: moving your own data to your own
  new phone is the point of a transfer.

TESTED: `BackupPolicyTest`, 5 tests. The last one is a canary: it sets a
provider key through the real bridge and asserts the key is present in the
plaintext database files (main file or WAL). If that test ever fails, secrets
moved somewhere safer and the backup exclusion stopped being load-bearing —
delete the canary, keep the policy.

## 3. Four known vulnerabilities removed

`cargo audit` against the RustSec database found:

| crate | version | advisory | fix |
| --- | --- | --- | --- |
| serde_json | 1.0.154 | RUSTSEC-2026-0650 stack overflow parsing `Value` from untrusted input | 1.0.157 |
| serde_json | 1.0.154 | RUSTSEC-2026-0649 RawValue from Map skips validation | 1.0.157 |
| serde_json | 1.0.154 | RUSTSEC-2026-0659 non-UTF-8 in a bool map key error message | 1.0.156 |
| url | 2.5.8 | RUSTSEC-2026-0592 stack overflow in `Url::origin()` on nested `blob:` URLs | 2.5.9 |

The serde_json ones are the ones that mattered: every provider response body
and every tool-call argument is parsed with it, from the network. The lockfile
also left the yanked serde 1.0.229 / serde_core / serde_derive and
pin-project-lite 0.2.17 behind (now 1.0.230 / 0.2.19).

`cargo audit` now runs on every push and PR (`ci.yml`, job `audit`). It fails
on a vulnerability, not on an unmaintained crate, because chrono and paste
currently have no fixed upgrade and would make the job permanently red.

## 4. The mobile core stopped depending on a terminal UI

`astrid-ffi` depended on `astrid-tui` — and on the `astrid` crate, which
depended on it too — for exactly one type: `ApprovalBridge`, 90 lines of tokio
with no ratatui in it. So every Android build compiled ratatui, crossterm and
the whole desktop UI stack, and two `lru` unsoundness advisories
(RUSTSEC-2026-0253, RUSTSEC-2026-0002) were in the phone's dependency graph.

Now `ApprovalBridge` lives in `astrid-core::approvals`, `astrid-tui`
re-exports it, the TUI is an optional feature of the `astrid` crate (`tui`, on
by default, required by the `astrid` binary), and `astrid-ffi` depends on
`astrid` with `default-features = false`.

The shipped `.so` was already dead-code-stripped, so the size change is small
(14 252 544 → 14 240 232 bytes, 12 KB). The wins are: the mobile build no
longer compiles ~20 desktop crates, the desktop UI can no longer break the
phone build, and the lru advisories no longer apply to anything the phone
ships.

## Tests

- Rust: 292 passed, 0 failed (`cargo test --workspace`, the live-network FFI
  test skipped by name).
- Kotlin/Robolectric: 167 passed, 0 failed (`./gradlew testDebugUnitTest`).

## Upgrade

Install over 0.6.0. The first launch trims the audit log and rewrites the
database without the WAL growth; nothing else changes on disk. The app will no
longer be offered for cloud backup — that is the point of change 2.
