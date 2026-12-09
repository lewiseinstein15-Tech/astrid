# Astrid 0.3.1

0.3.0 said it was 0.2.9. This one says what it is.

## What was wrong in 0.3.0

**The APK shipped a stale core.** The Android build embeds a prebuilt
`libastrid_ffi.so`, and that file was built on 8 Dec, before any of the 0.3.0
Rust work. Bumping `VERSION` and running `assembleRelease` does not rebuild
it. The About screen read its title from the core, so a 0.3.0 APK with a
0.2.9 core called itself "Astrid 0.2.9" — and the two version tests that
exist to catch exactly this were failing and I did not read them as a
blocker. The Rust side of 0.3.0 (connectors, `mem_dream`) was missing from
the shipped binary for the same reason.

**The versionCode scheme collided.** `minor*1000 + phase*10 + fix` gave
0.3.0 the code 3000 and would have given 0.2.9's band no room at all. Codes
now use one decimal band per field: `major*10M + minor*10k + phase*100 + fix`,
so 0.2.9 is 20_900, 0.3.0 is 30_000, 0.3.1 is 30_100, and any bump in any
position strictly increases the code. A `check()` fails the build if `phase`
or `fix` ever reach 100.

**The About card could not tell you the truth.** It now takes its title from
the APK (`BuildConfig.VERSION_NAME`) and prints the core version separately.
If they disagree it says so in red — "STALE CORE, rebuild the arm64 lib" —
instead of printing "(same source as this screen)" over a mismatch.

**An update that cannot install now says why.** Before sending you into the
installer, the app compares the downloaded APK's signing certificate with the
installed one. A different key means Android will refuse the install and the
process will simply die, which looks like nothing happened. That case now
gets a sentence and a release-page link instead.

**"stop … due to installPackageLI" was labelled a problem.** It is
`REASON_PACKAGE_UPDATED` — the installer replacing the app, which is what a
successful update looks like. It is now named as such rather than listed
under LAST PROBLEM.

## Install

```
adb install -r astrid-0.3.1.apk
```

From 0.2.9 or 0.3.0, in place: versionCode 30_100 is above both. If Android
says it cannot install, the two copies were signed with different keys —
uninstall once and install again.

sha256: 83b134607a3ef8bfe4428d29b8eaa2b7dd34cca6404c5f1ac6818f0afca5b0e8

## Still known

`TurnStreamTest.theFinishedPlanRidesWithTheMessageInsteadOfPinningToTheTop`
fails when its class runs and passes alone: the live bubble never appears
within 20 s, most likely a turn left over from the preceding test on the
shared session. Everything else is green — 136 tests, and the full Rust
workspace.
