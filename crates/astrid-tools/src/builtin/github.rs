//! GitHub connector: three allowlisted calls against api.github.com — repo
//! facts, issue list/detail, and one comment. No arbitrary URL, so the token
//! can never be pointed at another host. Reads are External (egress); the
//! comment is External too, and the pipeline asks before it is sent.
//!
//! Token resolution: `GITHUB_TOKEN` in the environment, else
//! `<data_dir>/secrets/github_token`. Nothing is written back.

use crate::registry::{truncate_chars, Tool, ToolCtx, ToolOutput};
use astrid_core::{Error, Result, Risk};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::OnceLock;
use std::time::Duration;

use super::{opt_str, req_str};

const API: &str = "https://api.github.com";
const TIMEOUT_SECS: u64 = 15;
const MAX_BODY_BYTES: usize = 1_000_000;
pub(crate) const TEXT_MAX_CHARS: usize = 6_000;

/// The token the Android connector obtained. Memory only: the durable copy is
/// sealed by the Android Keystore and re-injected after a restart. Writing it
/// to a file here would put it on disk in the clear, which is the thing the
/// Keystore storage exists to prevent.
static RUNTIME_TOKEN: OnceLock<std::sync::Mutex<Option<String>>> = OnceLock::new();

pub fn set_runtime_token(token: Option<String>) {
    let cell = RUNTIME_TOKEN.get_or_init(|| std::sync::Mutex::new(None));
    *cell.lock().unwrap_or_else(|e| e.into_inner()) =
        token.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
}

pub fn runtime_token() -> Option<String> {
    RUNTIME_TOKEN
        .get()
        .and_then(|c| c.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

pub(crate) fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(TIMEOUT_SECS))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("github client builds with valid configuration")
    })
}

/// `owner/name` only: no scheme, no traversal, no query. The value is
/// interpolated into the API path, so this is the whole injection defence.
pub(crate) fn validate_repo(repo: &str) -> Result<()> {
    let ok = match repo.split_once('/') {
        Some((owner, name)) => {
            owner.starts_with(|c: char| c.is_ascii_alphanumeric())
                && name.starts_with(|c: char| c.is_ascii_alphanumeric())
                && !name.contains('/')
                && owner
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        }
        None => false,
    };
    if ok {
        Ok(())
    } else {
        Err(Error::ToolRefused {
            tool: "github".into(),
            reason: format!("repo must look like owner/name, got {repo:?}"),
        })
    }
}

fn require_token(found: Option<String>) -> Result<String> {
    match found.map(|t| t.trim().to_string()) {
        Some(t) if !t.is_empty() => Ok(t),
        _ => Err(Error::Other(
            "GitHub is not connected: open Connectors in the app and connect it, \
             or set GITHUB_TOKEN for the CLI"
                .into(),
        )),
    }
}

/// Environment first (the CLI), then the connector's in-memory token, then the
/// legacy file a CLI user may still have.
pub(crate) fn token(ctx: &ToolCtx) -> Result<String> {
    if let Ok(from_env) = std::env::var("GITHUB_TOKEN") {
        if !from_env.trim().is_empty() {
            return Ok(from_env);
        }
    }
    if let Some(from_app) = runtime_token() {
        return Ok(from_app);
    }
    let file = ctx.data_dir.join("secrets").join("github_token");
    require_token(std::fs::read_to_string(file).ok())
}

async fn get_json(path: &str, token: &str) -> Result<Value> {
    let response = client()
        .get(format!("{API}{path}"))
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "astrid")
        .send()
        .await
        .map_err(|e| Error::Other(format!("github {path}: {e}")))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|e| Error::Other(format!("github {path}: read failed: {e}")))?;
    if body.len() > MAX_BODY_BYTES {
        return Err(Error::Other(format!("github {path}: body exceeds 1MB")));
    }
    if !status.is_success() {
        let hint = match status.as_u16() {
            401 => " (token rejected)",
            403 => " (rate limit or missing scope)",
            404 => " (repo or issue not found, or the token cannot see it)",
            _ => "",
        };
        return Err(Error::Other(format!(
            "github {path}: HTTP {}{hint}",
            status.as_u16()
        )));
    }
    serde_json::from_str(&body).map_err(|e| Error::Other(format!("github {path}: bad JSON: {e}")))
}

fn label_names(issue: &Value) -> Vec<String> {
    issue
        .get("labels")
        .and_then(|l| l.as_array())
        .map(|labels| {
            labels
                .iter()
                .filter_map(|l| l.get("name").and_then(|n| n.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// One line per issue; pull requests are filtered out — `/issues` returns
/// both and a list of PRs is not what "issues" means to a reader.
fn issue_lines(issues: &Value) -> String {
    let Some(items) = issues.as_array() else {
        return "no issues".into();
    };
    let mut lines = Vec::new();
    for issue in items {
        if issue.get("pull_request").is_some() {
            continue;
        }
        let number = issue.get("number").and_then(|n| n.as_u64()).unwrap_or(0);
        let state = issue.get("state").and_then(|s| s.as_str()).unwrap_or("?");
        let title = issue.get("title").and_then(|t| t.as_str()).unwrap_or("?");
        let labels = label_names(issue);
        let tail = if labels.is_empty() {
            String::new()
        } else {
            format!("  [{}]", labels.join(", "))
        };
        lines.push(format!("#{number} {state}  {title}{tail}"));
    }
    if lines.is_empty() {
        "no issues (pull requests are not listed)".into()
    } else {
        lines.join("\n")
    }
}

fn issue_text(issue: &Value) -> String {
    let number = issue.get("number").and_then(|n| n.as_u64()).unwrap_or(0);
    let state = issue.get("state").and_then(|s| s.as_str()).unwrap_or("?");
    let title = issue.get("title").and_then(|t| t.as_str()).unwrap_or("?");
    let author = issue
        .get("user")
        .and_then(|u| u.get("login"))
        .and_then(|l| l.as_str())
        .unwrap_or("?");
    let body = issue.get("body").and_then(|b| b.as_str()).unwrap_or("");
    let labels = label_names(issue);
    let mut out = format!("#{number} {state}  {title}\nby {author}");
    if !labels.is_empty() {
        out.push_str(&format!("\nlabels: {}", labels.join(", ")));
    }
    if !body.trim().is_empty() {
        out.push_str("\n\n");
        out.push_str(&truncate_chars(body.trim(), TEXT_MAX_CHARS));
    }
    out
}

fn repo_text(repo: &Value) -> String {
    let full = repo
        .get("full_name")
        .and_then(|n| n.as_str())
        .unwrap_or("?");
    let desc = repo
        .get("description")
        .and_then(|d| d.as_str())
        .unwrap_or("");
    let stars = repo
        .get("stargazers_count")
        .and_then(|s| s.as_u64())
        .unwrap_or(0);
    let open = repo
        .get("open_issues_count")
        .and_then(|s| s.as_u64())
        .unwrap_or(0);
    let branch = repo
        .get("default_branch")
        .and_then(|b| b.as_str())
        .unwrap_or("?");
    let private = repo
        .get("private")
        .and_then(|p| p.as_bool())
        .unwrap_or(false);
    format!(
        "{full}  ({} · default branch {branch} · {stars} stars · {open} open items)\n{desc}",
        if private { "private" } else { "public" }
    )
}

pub struct GithubRepo;

#[async_trait]
impl Tool for GithubRepo {
    fn name(&self) -> &str {
        "github_repo"
    }
    fn description(&self) -> &str {
        "Read a GitHub repo's description, default branch, stars and open-item count."
    }
    fn risk(&self) -> Risk {
        Risk::External
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"}
            },
            "required": ["repo"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let token = token(ctx)?;
        let json = get_json(&format!("/repos/{repo}"), &token).await?;
        Ok(ToolOutput {
            content: repo_text(&json),
            meta_json: Some(json!({ "repo": repo })),
        })
    }
}

pub struct GithubIssues;

#[async_trait]
impl Tool for GithubIssues {
    fn name(&self) -> &str {
        "github_issues"
    }
    fn description(&self) -> &str {
        "List a GitHub repo's open (or closed) issues, or read one issue by number. Pull requests are not listed."
    }
    fn risk(&self) -> Risk {
        Risk::External
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "state": {"type": "string", "enum": ["open", "closed", "all"], "description": "default open"},
                "number": {"type": "integer", "description": "read this issue instead of listing"}
            },
            "required": ["repo"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let token = token(ctx)?;
        if let Some(number) = args.get("number").and_then(|n| n.as_u64()) {
            let json = get_json(&format!("/repos/{repo}/issues/{number}"), &token).await?;
            return Ok(ToolOutput {
                content: issue_text(&json),
                meta_json: Some(json!({ "repo": repo, "number": number })),
            });
        }
        let state = opt_str(self.name(), args, "state")?
            .unwrap_or_else(|| "open".into())
            .to_lowercase();
        if !matches!(state.as_str(), "open" | "closed" | "all") {
            return Err(Error::ToolRefused {
                tool: self.name().into(),
                reason: format!("state must be open, closed or all, got {state:?}"),
            });
        }
        let json = get_json(
            &format!("/repos/{repo}/issues?state={state}&per_page=20"),
            &token,
        )
        .await?;
        Ok(ToolOutput {
            content: issue_lines(&json),
            meta_json: Some(json!({ "repo": repo, "state": state })),
        })
    }
}

pub struct GithubComment;

#[async_trait]
impl Tool for GithubComment {
    fn name(&self) -> &str {
        "github_comment"
    }
    fn description(&self) -> &str {
        "Post a comment on a GitHub issue or pull request (approval is asked first)."
    }
    fn risk(&self) -> Risk {
        Risk::External
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "number": {"type": "integer", "description": "issue or PR number"},
                "body": {"type": "string", "description": "markdown comment"}
            },
            "required": ["repo", "number", "body"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let number = args
            .get("number")
            .and_then(|n| n.as_u64())
            .filter(|n| *n > 0)
            .ok_or_else(|| Error::ToolRefused {
                tool: self.name().into(),
                reason: "missing required arg: number (positive integer)".into(),
            })?;
        let body = req_str(self.name(), args, "body")?;
        if body.trim().is_empty() {
            return Err(Error::ToolRefused {
                tool: self.name().into(),
                reason: "body is empty".into(),
            });
        }
        let token = token(ctx)?;
        let response = client()
            .post(format!("{API}/repos/{repo}/issues/{number}/comments"))
            .header("Accept", "application/vnd.github+json")
            .header("Authorization", format!("Bearer {token}"))
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "astrid")
            .json(&json!({ "body": body }))
            .send()
            .await
            .map_err(|e| Error::Other(format!("github comment: {e}")))?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(Error::Other(format!(
                "github comment on {repo}#{number}: HTTP {}{}",
                status.as_u16(),
                if text.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", truncate_chars(&text, 300))
                }
            )));
        }
        let url = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("html_url").and_then(|u| u.as_str()).map(str::to_string))
            .unwrap_or_default();
        Ok(ToolOutput {
            content: if url.is_empty() {
                format!("comment posted on {repo}#{number}")
            } else {
                format!("comment posted: {url}")
            },
            meta_json: Some(json!({ "repo": repo, "number": number, "url": url })),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_shapes_are_validated_before_they_reach_a_url() {
        assert!(validate_repo("owner/name").is_ok());
        assert!(validate_repo("lewis/astrid.rs").is_ok());
        for bad in ["", "owner", "a/b/c", "../x", "a b/c", "owner/na me", "https://x/y"] {
            assert!(validate_repo(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn a_missing_token_says_how_to_set_one() {
        let err = require_token(None).unwrap_err().to_string();
        assert!(err.contains("GITHUB_TOKEN"), "{err}");
        assert!(require_token(Some("  ".into())).is_err());
        assert_eq!(require_token(Some(" t ".into())).unwrap(), "t");
    }

    #[test]
    fn the_issue_list_hides_pull_requests_and_keeps_labels() {
        let json: Value = serde_json::from_str(
            r#"[
                {"number": 7, "state": "open", "title": "Crash on send",
                 "labels": [{"name": "bug"}, {"name": "p1"}]},
                {"number": 8, "state": "open", "title": "A PR",
                 "pull_request": {"url": "x"}, "labels": []}
            ]"#,
        )
        .unwrap();
        let text = issue_lines(&json);
        assert!(text.contains("#7 open  Crash on send  [bug, p1]"), "{text}");
        assert!(!text.contains("A PR"), "pull requests are not issues: {text}");
    }

    #[test]
    fn an_issue_detail_carries_author_labels_and_body() {
        let json: Value = serde_json::from_str(
            r#"{"number": 12, "state": "closed", "title": "Local model",
                "user": {"login": "lewis"}, "body": "Hammer misses tools",
                "labels": [{"name": "model"}]}"#,
        )
        .unwrap();
        let text = issue_text(&json);
        assert!(text.starts_with("#12 closed  Local model\nby lewis"), "{text}");
        assert!(text.contains("labels: model"));
        assert!(text.contains("Hammer misses tools"));
    }

    #[test]
    fn a_repo_summary_is_one_honest_sentence() {
        let json: Value = serde_json::from_str(
            r#"{"full_name": "o/r", "description": "Agent OS", "stargazers_count": 3,
                "open_issues_count": 9, "default_branch": "main", "private": true}"#,
        )
        .unwrap();
        let text = repo_text(&json);
        assert!(text.contains("private"), "{text}");
        assert!(text.contains("default branch main"));
        assert!(text.contains("3 stars"));
        assert!(text.contains("9 open items"));
    }

    #[test]
    fn the_connectors_token_is_used_and_can_be_cleared() {
        // Serialised against other tests that may touch the global: this is a
        // process-wide cell, so hold the lock for the whole assertion block.
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_runtime_token(Some("  gho_from_app  ".into()));
        assert_eq!(runtime_token().as_deref(), Some("gho_from_app"));
        set_runtime_token(Some("   ".into()));
        assert_eq!(runtime_token(), None, "blank tokens must not count as connected");
        set_runtime_token(Some("gho_again".into()));
        set_runtime_token(None);
        assert_eq!(runtime_token(), None);
    }

}
