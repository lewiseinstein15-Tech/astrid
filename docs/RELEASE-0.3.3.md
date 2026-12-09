# Astrid 0.3.3

The GitHub token now reaches the tools.

## What changed

0.3.2 could connect; it could not act. The token sat sealed in the Keystore
and the Rust tools kept answering "GitHub is not configured", because they
only knew about `GITHUB_TOKEN` and a plaintext file.

Now the app hands the token to the tool layer in memory at every start, and
again the moment you connect. `github_repo`, `github_issues` and
`github_comment` work on your repositories without any further setup.

The token is never written to the core's database or to a file. It exists in
two places: ciphertext on disk (sealed by the Android Keystore) and a process
memory cell. Disconnecting clears both. If you revoke the app on GitHub, the
next call returns 401 and the card goes back to "Not connected".

Precedence is environment, then the connector, then the legacy
`secrets/github_token` file, so a CLI user with `GITHUB_TOKEN` exported still
wins.

## Verified

- 151 unit tests pass, including one that goes through the real core: the
  token is absent, set through the connector's entry point, visible to the
  tools, and gone again after disconnect.
- The core inside the APK reports 0.3.3; `versionCode` is 30_300.

sha256: 58c0bcaa5ae23cbf9a74031a1087324bd0aa695672aec7c90267467082e80a80

## Still not done

Reading and writing repository contents, branches, commits and pull requests
from the tools. Today the three calls are: repository facts, issue list and
detail, and one comment. That surface is the next piece.
