# Astrid 0.3.2

The GitHub card is real now. Tapping it no longer opens github.com and calls
that connected.

## What changed

**A GitHub App connector with no token pasting.** Connect GitHub, and the card
shows a code; you enter it at github.com/login/device, approve, and the app
completes the login by itself. This is GitHub's device flow against the
`astrid-core` app: no personal access token to generate, no client secret or
private key on the phone, no server in the middle.

The card then shows what GitHub actually says: your login from `/user`, the
account the app is installed on, and the number of repositories that
installation can reach. If the app is authorized but installed nowhere, it
says so and offers the install link instead of pretending.

**The token is sealed by the Android Keystore.** AES-GCM with a key that never
leaves the device. What sits in shared preferences is ciphertext.

**Revocation is detected, not assumed.** A 401 clears the connection and the
card returns to "Not connected". A 404 on a repository means the installation
lost access to it. Disconnecting forgets the token locally; revoking on GitHub
happens at github.com/settings/installations, where it belongs.

## What this does not do yet

The agent's own GitHub tools do not use this token. The card, the login and
the repository list are real; the handoff of the token into the Rust core so
`github_repo` and friends can act on it is the next piece. I am not going to
describe the connector as finished until that exists.

## Install

```
adb install -r astrid-0.3.2.apk
```

Then: Connectors → Connect GitHub → enter the code at github.com/login/device.
Install the app on your account first if you have not:
https://github.com/apps/astrid-core/installations/new

sha256: f0692f2f8333766e19f420ad1ffc319db1b3eaf12e4228227f0722387f030540

## Verified

- 150 unit tests pass, including the new device-flow, API-error and
  sealed-storage tests (13 new).
- The core inside the APK reports 0.3.2; `versionCode` is 30_200.
