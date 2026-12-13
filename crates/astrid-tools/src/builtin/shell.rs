//! shell_run — code execution on the host, risk class High, with a hard
//! timeout, kill-on-timeout and bounded captured output.

use crate::registry::{truncate_chars, Tool, ToolCtx, ToolOutput};
use astrid_core::{Error, Result, Risk};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::process::Command;

use super::{opt_usize, req_str};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 120_000;
const OUTPUT_MAX_CHARS: usize = 8000;

pub struct ShellRun;

#[async_trait]
impl Tool for ShellRun {
    fn name(&self) -> &str {
        "shell_run"
    }
    fn description(&self) -> &str {
        "Run a shell command (`sh -c`) on the host; 30s default timeout (max 120s), output truncated to 8000 chars."
    }
    fn risk(&self) -> Risk {
        Risk::High
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "Shell command line"},
                "timeout_ms": {"type": "integer", "description": "Kill the process after this many ms (default 30000, max 120000)"}
            },
            "required": ["command"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let sandbox = ctx.confinement_root.clone();
        let command = req_str(self.name(), args, "command")?;
        let timeout_ms = opt_usize(self.name(), args, "timeout_ms")?
            .map(|ms| ms as u64)
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .max(100)
            .min(MAX_TIMEOUT_MS);

        // Phase 5 sandbox: the command runs with cwd INSIDE the app sandbox
        // folder, and an explicit absolute path outside it is refused here,
        // before spawn, with a clear error naming the token.
        if let Err(reason) = crate::gate::shell_sandbox_guard(&command, &sandbox) {
            return Err(Error::ToolRefused {
                tool: self.name().to_string(),
                reason,
            });
        }

        // A command whose program is not on this device fails with a bare
        // exit 127 and an empty stdout, which reads as "the tool is broken".
        // Name the missing program before spawning anything.
        if let Some(program) = missing_program(&command) {
            // #10: the error is honest AND actionable — which binary, which
            // PATH was searched (effective, truncated), and the concrete
            // install command, including the Android reality.
            let path_searched = crate::env::effective_path();
            let short_path: String = path_searched.chars().take(160).collect();
            return Err(Error::Other(format!(
                "`{program}` is not installed on this device, so nothing ran. \
                 PATH searched: {short_path}… Install: {}",
                missing_hint(&program)
            )));
        }

        let child = Command::new("sh")
            .arg("-c")
            .arg(&command)
            .current_dir(&sandbox)
            // #10: run under the EFFECTIVE PATH (inherited + existing
            // toolchain dirs like ~/.cargo/bin) — the launched process's
            // own PATH often forgets rustup/npm installs, and the agent then
            // honestly reported "cargo is not there" on machines that had
            // it. Writes stay confined to the sandbox folder either way.
            .env("PATH", crate::env::effective_path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;

        let started = Instant::now();
        // The wait future OWNS the child: when the timeout drops it, the
        // kill_on_drop flag kills the process. The `Err(_)` branch below
        // therefore means "killed", with no handle left to clean up.
        let outcome =
            tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait_with_output()).await;
        let duration_ms = started.elapsed().as_millis() as u64;

        match outcome {
            Ok(Ok(output)) => {
                let exit_code = output.status.code();
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                let mut content = match exit_code {
                    Some(code) => {
                        format!("exit {code}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}")
                    }
                    None => format!(
                        "terminated by signal\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
                    ),
                };
                let truncated = content.chars().count() > OUTPUT_MAX_CHARS;
                content = truncate_chars(&content, OUTPUT_MAX_CHARS);
                Ok(ToolOutput {
                    content,
                    meta_json: Some(json!({
                        "exit_code": exit_code,
                        "duration_ms": duration_ms,
                        "timed_out": false,
                        "truncated": truncated,
                        "cwd": sandbox.display().to_string(),
                    })),
                })
            }
            Ok(Err(e)) => Err(Error::Other(format!("shell_run spawn/wait failed: {e}"))),
            Err(_) => {
                // Timeout: the dropped wait future already killed the child.
                tracing::warn!(timeout_ms, "shell_run timed out and the process was killed");
                Ok(ToolOutput {
                    content: format!("timed out after {timeout_ms}ms (process killed)"),
                    meta_json: Some(json!({
                        "exit_code": Value::Null,
                        "duration_ms": duration_ms,
                        "timed_out": true,
                    })),
                })
            }
        }
    }
}

/// Shell builtins and keywords: they have no file on disk to find.
const SHELL_BUILTINS: [&str; 22] = [
    "cd", "export", "set", "unset", "alias", "unalias", "source", ".", "exit", "return",
    "true", "false", "read", "local", "shift", "trap", "eval", "exec", "umask", "type",
    "command", "test",
];

/// The program the line will actually run, skipping leading `VAR=value`.
fn first_program(command: &str) -> Option<&str> {
    let mut tokens = command.split_whitespace();
    let mut token = tokens.next()?;
    while token.contains('=') && !token.starts_with('-') && !token.starts_with('/') {
        token = tokens.next()?;
    }
    Some(token.trim_matches(|c| c == '"' || c == '\''))
}

fn program_exists(program: &str) -> bool {
    // #10: resolve against the EFFECTIVE PATH so a toolchain that exists
    // (e.g. rustup's ~/.cargo/bin) is never reported missing just because
    // the launcher's PATH forgot it.
    crate::env::find_on_effective_path(program).is_some()
}

fn missing_program(command: &str) -> Option<String> {
    let program = first_program(command)?;
    if program.is_empty()
        || SHELL_BUILTINS.contains(&program)
        || program.starts_with('$')
        || program.contains('`')
        || program.contains('=')
    {
        return None;
    }
    if program_exists(program) {
        return None;
    }
    Some(program.to_string())
}

fn missing_hint(program: &str) -> &'static str {
    crate::env::install_hint(program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::make_ctx;

    #[tokio::test]
    async fn a_program_that_is_not_installed_is_named_before_anything_runs() {
        let (ctx, _rx, root) = make_ctx().await;
        let err = ShellRun
            .execute(&json!({"command": "astrid-no-such-program-xyz --version"}), &ctx)
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("astrid-no-such-program-xyz"), "got: {text}");
        assert!(text.contains("nothing ran"), "got: {text}");
        // #10: the error names the PATH that was searched and points at
        // `astrid env` — actionable, not a dead end.
        assert!(text.contains("PATH searched"), "got: {text}");
        assert!(text.contains("astrid env"), "got: {text}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn builtins_and_existing_programs_are_not_called_missing() {
        assert_eq!(missing_program("cd /tmp && pwd"), None);
        assert_eq!(missing_program("sh -c true"), None);
        assert_eq!(missing_program("FOO=1 sh -c true"), None);
        assert_eq!(
            missing_program("definitely-not-here-42"),
            Some("definitely-not-here-42".to_string())
        );
    }

    #[tokio::test]
    async fn captures_stdout_stderr_and_exit_code() {
        let (ctx, _rx, _root) = make_ctx().await;
        let out = ShellRun
            .execute(&json!({"command": "echo shell-ok; echo oops >&2"}), &ctx)
            .await
            .unwrap();
        assert!(out.content.contains("shell-ok"), "got: {}", out.content);
        assert!(out.content.contains("oops"), "got: {}", out.content);
        assert!(out.content.contains("exit 0"));
        let meta = out.meta_json.unwrap();
        assert_eq!(meta["exit_code"], 0);
        assert_eq!(meta["timed_out"], false);
    }

    #[tokio::test]
    async fn commands_run_inside_the_sandbox_folder() {
        let (ctx, _rx, root) = make_ctx().await;
        let out = ShellRun
            .execute(&json!({"command": "pwd"}), &ctx)
            .await
            .unwrap();
        assert!(
            out.content.contains(root.to_string_lossy().as_ref()),
            "pwd must report the sandbox folder, got: {}",
            out.content
        );
        let meta = out.meta_json.unwrap();
        assert_eq!(meta["cwd"], root.display().to_string());
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_path_outside_the_sandbox_is_refused_with_a_clear_error() {
        let (ctx, _rx, _root) = make_ctx().await;
        let err = ShellRun
            .execute(&json!({"command": "cat /etc/passwd"}), &ctx)
            .await
            .unwrap_err();
        assert!(
            matches!(err, Error::ToolRefused { ref reason, .. } if reason.contains("outside the sandbox folder")),
            "got: {err}"
        );
        assert!(err.to_string().contains("/etc/passwd"), "got: {err}");
        std::fs::remove_dir_all(_root).ok();
    }

    #[tokio::test]
    async fn clone_a_repo_and_run_its_tests_end_to_end() {
        // #10 acceptance: "clone a repo and run its tests" completes
        // end-to-end through the REAL pipeline — hermetic: the "remote" is
        // a git repo created inside the sandbox folder, so no network and
        // no path outside the sandbox is touched. Skipped (with a note)
        // only on machines without git, which the probe reports.
        if crate::env::find_on_effective_path("git").is_none() {
            eprintln!("skipping: git is not on this machine's PATH");
            return;
        }
        let (ctx, _rx, root) = make_ctx().await;
        // ---- fixture: a "remote" with a committed test script. Setup runs
        // directly (test scaffolding), the assertions go through dispatch.
        let remote = root.join("upstream-src");
        std::fs::create_dir_all(&remote).unwrap();
        let run_tests = r#"#!/bin/sh
echo "TEST-OK $(ls . | wc -l) files"
"#;
        std::fs::write(remote.join("run_tests.sh"), run_tests).unwrap();
        // Git preserves the exec bit on unix: set it BEFORE `git add` so the
        // clone can run the script without a chmod step.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                remote.join("run_tests.sh"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        let git = |args: &[&str], cwd: &std::path::Path| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .env("GIT_AUTHOR_NAME", "fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.com")
                .env("GIT_COMMITTER_NAME", "fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.com")
                .output()
                .expect("git fixture")
        };
        git(&["init", "-q"], &remote);
        git(&["add", "."], &remote);
        git(&["commit", "-q", "-m", "fixture"], &remote);

        // ---- through the real tool pipeline: clone.
        let registry = crate::registry::ToolRegistry::with_builtins();
        let clone = registry
            .dispatch(
                &ctx,
                "shell_run",
                json!({"command": "git clone upstream-src work"}),
                &astrid_core::HookRegistry::default(),
                1_000,
            )
            .await
            .expect("clone");
        assert!(
            clone.content.contains("exit 0"),
            "clone failed: {}",
            clone.content
        );

        // ---- and run its tests: `cd work && ./run_tests.sh`.
        let test_run = registry
            .dispatch(
                &ctx,
                "shell_run",
                json!({"command": "cd work && ./run_tests.sh"}),
                &astrid_core::HookRegistry::default(),
                1_000,
            )
            .await
            .expect("test run");
        assert!(
            test_run.content.contains("TEST-OK"),
            "the tests must run and report: {}",
            test_run.content
        );
        assert!(test_run.content.contains("exit 0"), "got: {}", test_run.content);
        // The clone really landed in the sandbox folder.
        assert!(root.join("work").join("run_tests.sh").is_file());
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_truly_absent_tool_fails_honestly_with_the_searched_path() {
        // #10 acceptance (b): when a tool is genuinely absent, the receipt
        // names it, the PATH that was searched, and the install guidance —
        // never a bare exit 127 with an empty stdout.
        let (ctx, _rx, root) = make_ctx().await;
        let err = ShellRun
            .execute(&json!({"command": "definitely-not-anywhere-42 build"}), &ctx)
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("definitely-not-anywhere-42"), "got: {text}");
        assert!(text.contains("not installed"), "got: {text}");
        assert!(text.contains("PATH searched"), "got: {text}");
        assert!(text.contains("astrid env"), "point at the probe: {text}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn timeout_kills_the_process() {
        let (ctx, _rx, _root) = make_ctx().await;
        let started = Instant::now();
        let out = ShellRun
            .execute(&json!({"command": "sleep 30", "timeout_ms": 300}), &ctx)
            .await
            .unwrap();
        let elapsed = started.elapsed();
        assert!(
            out.content.contains("timed out after 300ms"),
            "got: {}",
            out.content
        );
        assert_eq!(out.meta_json.as_ref().unwrap()["timed_out"], true);
        assert!(out.meta_json.as_ref().unwrap()["exit_code"].is_null());
        assert!(
            elapsed < Duration::from_secs(5),
            "kill must be prompt, took {elapsed:?}"
        );
        std::fs::remove_dir_all(_root).ok();
    }

    #[tokio::test]
    async fn timeout_is_clamped_and_missing_args_refused() {
        let (ctx, _rx, _root) = make_ctx().await;
        // Missing command.
        let err = ShellRun.execute(&json!({}), &ctx).await.unwrap_err();
        assert!(
            matches!(err, Error::ToolRefused { ref reason, .. } if reason == "missing required arg: command")
        );
        // Wrong type.
        let err = ShellRun
            .execute(&json!({"command": 3}), &ctx)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("wrong type"));
        // Timeout clamped into [100, 120000] — a huge value still executes fast.
        let out = ShellRun
            .execute(&json!({"command": "true", "timeout_ms": 999_999_999}), &ctx)
            .await
            .unwrap();
        assert_eq!(out.meta_json.unwrap()["timed_out"], false);
        std::fs::remove_dir_all(_root).ok();
    }
}
