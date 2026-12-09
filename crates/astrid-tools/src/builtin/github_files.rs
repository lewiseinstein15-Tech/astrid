//! Repository contents, branches and pull requests. Same allowlist discipline
//! as `github.rs`: fixed api.github.com endpoints, repo-relative paths that
//! cannot climb out, branch names that cannot be flags.
//!
//! Reads are External (egress, no prompt). Anything that changes the repo is
//! Write, which the gate stops and asks about before it is sent.

use super::github::{client, token, validate_repo, TEXT_MAX_CHARS};
use super::{opt_str, req_str};
use crate::registry::{truncate_chars, Tool, ToolCtx, ToolOutput};
use astrid_core::{Error, Result, Risk};
use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{json, Value};

const MAX_BODY_BYTES: usize = 1_000_000;

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

/// Percent-encode a query value. `/` is legal inside a query so branch names
/// keep it; everything that could end the value does not.
fn enc(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A repo-relative path with no traversal. A leading slash is dropped because
/// `/README.md` and `README.md` are the same file to a reader; `..` is refused
/// because it is the one thing that escapes the repo.
fn clean_path(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let ok = trimmed
        .split('/')
        .all(|seg| !seg.is_empty() && seg != "." && seg != ".." && !seg.contains('\\'));
    if ok {
        Ok(trimmed.to_string())
    } else {
        Err(Error::ToolRefused {
            tool: "github".into(),
            reason: format!("path must stay inside the repo, got {raw:?}"),
        })
    }
}

fn clean_branch(raw: &str) -> Result<String> {
    let b = raw.trim();
    let ok = !b.is_empty()
        && !b.starts_with('-')
        && !b.starts_with('/')
        && !b.ends_with('/')
        && !b.contains("..")
        && !b.contains(' ')
        && b.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'));
    if ok {
        Ok(b.to_string())
    } else {
        Err(Error::ToolRefused {
            tool: "github".into(),
            reason: format!("branch must look like a branch name, got {raw:?}"),
        })
    }
}

/// One request. The caller decides what a non-2xx means, because 404 is an
/// error for a repo and a legitimate answer for "does this file exist yet".
async fn call(
    method: reqwest::Method,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> Result<(u16, String)> {
    let mut request = client()
        .request(method, format!("https://api.github.com{path}"))
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "astrid");
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request
        .send()
        .await
        .map_err(|e| Error::Other(format!("github {path}: {e}")))?;
    let status = response.status().as_u16();
    let text = response
        .text()
        .await
        .map_err(|e| Error::Other(format!("github {path}: read failed: {e}")))?;
    if text.len() > MAX_BODY_BYTES {
        return Err(Error::Other(format!("github {path}: body exceeds 1MB")));
    }
    Ok((status, text))
}

fn json_or_error(status: u16, text: &str, what: &str) -> Result<Value> {
    if !(200..300).contains(&status) {
        let hint = match status {
            401 => " (token rejected)",
            403 => " (rate limit or missing permission)",
            404 => " (not found, or the token cannot see it)",
            422 => " (rejected by GitHub: invalid or conflicting)",
            _ => "",
        };
        let tail = if text.trim().is_empty() {
            String::new()
        } else {
            format!(" — {}", truncate_chars(text.trim(), 300))
        };
        return Err(Error::Other(format!("{what}: HTTP {status}{hint}{tail}")));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(text).map_err(|e| Error::Other(format!("{what}: bad JSON: {e}")))
}

async fn default_branch(repo: &str, token: &str) -> Result<String> {
    let (status, text) = call(reqwest::Method::GET, &format!("/repos/{repo}"), token, None).await?;
    let json = json_or_error(status, &text, "github repo")?;
    json.get("default_branch")
        .and_then(|b| b.as_str())
        .map(str::to_string)
        .ok_or_else(|| Error::Other(format!("github {repo}: no default branch in the response")))
}

/// GitHub returns file contents as base64 wrapped every 60 characters.
fn decode_content(content: &str) -> Vec<u8> {
    let cleaned: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    b64().decode(cleaned).unwrap_or_default()
}

fn dir_lines(items: &Value) -> String {
    let Some(items) = items.as_array() else {
        return "not a directory".into();
    };
    if items.is_empty() {
        return "the directory is empty".into();
    }
    let mut entries: Vec<(String, String)> = items
        .iter()
        .map(|item| {
            let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("?");
            let kind = item.get("type").and_then(|t| t.as_str()).unwrap_or("?");
            let size = item.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
            let line = if kind == "dir" {
                format!("dir  {name}/")
            } else {
                format!("{kind} {name}  {size} bytes")
            };
            (name.to_lowercase(), line)
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let lines: Vec<String> = entries.into_iter().map(|(_, line)| line).collect();
    format!("{} entries\n{}", lines.len(), lines.join("\n"))
}

pub struct GithubReadFile;

#[async_trait]
impl Tool for GithubReadFile {
    fn name(&self) -> &str {
        "github_read_file"
    }
    fn description(&self) -> &str {
        "Read a file's text from a GitHub repo, or list a directory. Use path \"\" for the repo root."
    }
    fn risk(&self) -> Risk {
        Risk::External
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "path": {"type": "string", "description": "repo-relative path; empty or a directory lists it"},
                "ref": {"type": "string", "description": "branch, tag or commit; default branch when omitted"}
            },
            "required": ["repo", "path"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let path = clean_path(&req_str(self.name(), args, "path")?)?;
        let git_ref = opt_str(self.name(), args, "ref")?.filter(|r| !r.trim().is_empty());
        let token = token(ctx)?;
        let mut url = format!("/repos/{repo}/contents/{path}");
        if let Some(r) = &git_ref {
            url.push_str(&format!("?ref={}", enc(r)));
        }
        let (status, text) = call(reqwest::Method::GET, &url, &token, None).await?;
        if status == 404 {
            return Err(Error::Other(format!(
                "github {repo}: no {path} at {} (check the path, or the app's access to this repo)",
                git_ref.as_deref().unwrap_or("the default branch")
            )));
        }
        let json = json_or_error(status, &text, &format!("github {repo}/{path}"))?;
        if json.is_array() {
            return Ok(ToolOutput {
                content: format!("{path}/\n{}", dir_lines(&json)),
                meta_json: Some(json!({ "repo": repo, "path": path })),
            });
        }
        let bytes = decode_content(json.get("content").and_then(|c| c.as_str()).unwrap_or(""));
        let body = String::from_utf8_lossy(&bytes).to_string();
        let sha = json.get("sha").and_then(|s| s.as_str()).unwrap_or("?");
        Ok(ToolOutput {
            content: format!(
                "{path} ({} bytes, sha {}, {})\n\n{}",
                bytes.len(),
                &sha[..sha.len().min(10)],
                git_ref.as_deref().unwrap_or("default branch"),
                truncate_chars(&body, TEXT_MAX_CHARS)
            ),
            meta_json: Some(json!({ "repo": repo, "path": path, "sha": sha })),
        })
    }
}

pub struct GithubWriteFile;

#[async_trait]
impl Tool for GithubWriteFile {
    fn name(&self) -> &str {
        "github_write_file"
    }
    fn description(&self) -> &str {
        "Create or replace a file in a GitHub repo and commit it. Creates the file when it does not exist."
    }
    fn risk(&self) -> Risk {
        Risk::Write
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "path": {"type": "string", "description": "repo-relative path"},
                "content": {"type": "string", "description": "full new contents; empty string empties the file"},
                "message": {"type": "string", "description": "commit message"},
                "branch": {"type": "string", "description": "default branch when omitted"}
            },
            "required": ["repo", "path", "content", "message"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let path = clean_path(&req_str(self.name(), args, "path")?)?;
        if path.is_empty() {
            return Err(Error::ToolRefused {
                tool: self.name().into(),
                reason: "path must name a file".into(),
            });
        }
        let content = req_str(self.name(), args, "content")?;
        let message = req_str(self.name(), args, "message")?;
        if message.trim().is_empty() {
            return Err(Error::ToolRefused {
                tool: self.name().into(),
                reason: "commit message is empty".into(),
            });
        }
        let token = token(ctx)?;
        let branch = match opt_str(self.name(), args, "branch")?.filter(|b| !b.trim().is_empty()) {
            Some(b) => clean_branch(&b)?,
            None => default_branch(&repo, &token).await?,
        };

        let (status, text) = call(
            reqwest::Method::GET,
            &format!("/repos/{repo}/contents/{path}?ref={}", enc(&branch)),
            &token,
            None,
        )
        .await?;
        let sha = match status {
            200 => json_or_error(status, &text, "github contents")?
                .get("sha")
                .and_then(|s| s.as_str())
                .map(str::to_string),
            404 => None,
            other => {
                json_or_error(other, &text, "github contents")?;
                None
            }
        };

        let mut body = json!({
            "message": message.trim(),
            "content": b64().encode(content.as_bytes()),
            "branch": branch,
        });
        if let Some(sha) = &sha {
            body["sha"] = json!(sha);
        }
        let (status, text) = call(
            reqwest::Method::PUT,
            &format!("/repos/{repo}/contents/{path}"),
            &token,
            Some(body),
        )
        .await?;
        let json = json_or_error(status, &text, &format!("github write {path}"))?;
        let commit = json
            .get("commit")
            .and_then(|c| c.get("sha"))
            .and_then(|s| s.as_str())
            .unwrap_or("?");
        let url = json
            .get("commit")
            .and_then(|c| c.get("html_url"))
            .and_then(|s| s.as_str())
            .unwrap_or("");
        Ok(ToolOutput {
            content: format!(
                "{} {path} on {branch} (commit {})\n{url}",
                if sha.is_some() { "updated" } else { "created" },
                &commit[..commit.len().min(10)]
            ),
            meta_json: Some(json!({
                "repo": repo, "path": path, "branch": branch, "commit": commit
            })),
        })
    }
}

pub struct GithubCreateBranch;

#[async_trait]
impl Tool for GithubCreateBranch {
    fn name(&self) -> &str {
        "github_create_branch"
    }
    fn description(&self) -> &str {
        "Create a branch in a GitHub repo, from the default branch or another ref."
    }
    fn risk(&self) -> Risk {
        Risk::Write
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "branch": {"type": "string", "description": "new branch name"},
                "from": {"type": "string", "description": "existing branch, tag or sha; default branch when omitted"}
            },
            "required": ["repo", "branch"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let branch = clean_branch(&req_str(self.name(), args, "branch")?)?;
        let token = token(ctx)?;
        let from = match opt_str(self.name(), args, "from")?.filter(|f| !f.trim().is_empty()) {
            Some(f) => f.trim().to_string(),
            None => default_branch(&repo, &token).await?,
        };
        let (status, text) = call(
            reqwest::Method::GET,
            &format!("/repos/{repo}/git/ref/heads/{}", enc(&from)),
            &token,
            None,
        )
        .await?;
        if status == 404 {
            return Err(Error::Other(format!("github {repo}: no branch {from}")));
        }
        let json = json_or_error(status, &text, "github ref")?;
        let sha = json
            .get("object")
            .and_then(|o| o.get("sha"))
            .and_then(|s| s.as_str())
            .ok_or_else(|| Error::Other(format!("github {repo}: no commit in ref {from}")))?
            .to_string();
        let (status, text) = call(
            reqwest::Method::POST,
            &format!("/repos/{repo}/git/refs"),
            &token,
            Some(json!({ "ref": format!("refs/heads/{branch}"), "sha": sha })),
        )
        .await?;
        if status == 422 {
            return Err(Error::Other(format!(
                "github {repo}: branch {branch} already exists"
            )));
        }
        json_or_error(status, &text, "github create branch")?;
        Ok(ToolOutput {
            content: format!(
                "created branch {branch} in {repo} from {from} at {}",
                &sha[..sha.len().min(10)]
            ),
            meta_json: Some(json!({ "repo": repo, "branch": branch, "sha": sha })),
        })
    }
}

pub struct GithubOpenPr;

#[async_trait]
impl Tool for GithubOpenPr {
    fn name(&self) -> &str {
        "github_open_pr"
    }
    fn description(&self) -> &str {
        "Open a pull request on a GitHub repo from a branch that already has commits."
    }
    fn risk(&self) -> Risk {
        Risk::Write
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "title": {"type": "string"},
                "head": {"type": "string", "description": "branch with the changes"},
                "base": {"type": "string", "description": "branch to merge into; default branch when omitted"},
                "body": {"type": "string", "description": "description of the change"},
                "draft": {"type": "boolean", "description": "open as a draft"}
            },
            "required": ["repo", "title", "head"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let title = req_str(self.name(), args, "title")?;
        if title.trim().is_empty() {
            return Err(Error::ToolRefused {
                tool: self.name().into(),
                reason: "title is empty".into(),
            });
        }
        let head = clean_branch(&req_str(self.name(), args, "head")?)?;
        let token = token(ctx)?;
        let base = match opt_str(self.name(), args, "base")?.filter(|b| !b.trim().is_empty()) {
            Some(b) => clean_branch(&b)?,
            None => default_branch(&repo, &token).await?,
        };
        let mut body = json!({ "title": title.trim(), "head": head, "base": base });
        if let Some(text) = opt_str(self.name(), args, "body")? {
            body["body"] = json!(text);
        }
        if args.get("draft").and_then(|d| d.as_bool()).unwrap_or(false) {
            body["draft"] = json!(true);
        }
        let (status, text) = call(
            reqwest::Method::POST,
            &format!("/repos/{repo}/pulls"),
            &token,
            Some(body),
        )
        .await?;
        if status == 422 {
            return Err(Error::Other(format!(
                "github {repo}: GitHub refused the pull request — {head} may be identical to \
                 {base}, or a pull request for it may already be open"
            )));
        }
        let json = json_or_error(status, &text, "github open pr")?;
        let number = json.get("number").and_then(|n| n.as_u64()).unwrap_or(0);
        let url = json
            .get("html_url")
            .and_then(|u| u.as_str())
            .unwrap_or("")
            .to_string();
        Ok(ToolOutput {
            content: format!("opened pull request #{number}: {title}\n{url}"),
            meta_json: Some(json!({ "repo": repo, "number": number, "url": url })),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_cannot_climb_out_of_the_repo() {
        assert_eq!(clean_path("/README.md").unwrap(), "README.md");
        assert_eq!(clean_path("src/main.rs").unwrap(), "src/main.rs");
        assert_eq!(clean_path("").unwrap(), "");
        for bad in ["..", "../etc/passwd", "src/../../x", "a\\b", "src//x"] {
            assert!(clean_path(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn a_branch_name_is_a_name_not_a_flag() {
        assert_eq!(clean_branch("feat/github-tools").unwrap(), "feat/github-tools");
        assert_eq!(clean_branch("v0.3.4").unwrap(), "v0.3.4");
        for bad in ["-D", "a b", "..", "a..b", "/x", "x/", ""] {
            assert!(clean_branch(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn file_content_is_decoded_from_the_api_shape() {
        // GitHub wraps base64 at 60 characters.
        assert_eq!(decode_content("aGVsbG8sIHdvcmxk\n"), b"hello, world");
        assert_eq!(decode_content(""), Vec::<u8>::new());
    }

    #[test]
    fn a_directory_listing_is_sorted_and_counted() {
        let items: Value = serde_json::from_str(
            r#"[{"name":"src","type":"dir"},{"name":"Cargo.toml","type":"file","size":120}]"#,
        )
        .unwrap();
        let text = dir_lines(&items);
        assert!(text.starts_with("2 entries"), "{text}");
        assert!(text.find("Cargo.toml").unwrap() < text.find("src").unwrap());
        assert!(text.contains("120 bytes"));
    }

    #[test]
    fn a_query_value_cannot_end_the_url() {
        assert_eq!(enc("feat/x"), "feat/x");
        assert_eq!(enc("a b#c"), "a%20b%23c");
    }
}
