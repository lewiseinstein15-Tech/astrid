//! Pull request loop: read a PR, list its files, submit a review, edit it,
//! merge it. Same allowlist discipline as the rest of the connector — fixed
//! api.github.com endpoints, `owner/name` validated before it reaches a URL,
//! positive PR numbers only.
//!
//! Reads are External (egress, no prompt). A review, an edit and a merge
//! change something a person will see, so they are Write: the gate asks
//! first, every time.

use super::github::{client, token, validate_repo, TEXT_MAX_CHARS};
use super::{opt_str, req_str};
use crate::registry::{truncate_chars, Tool, ToolCtx, ToolOutput};
use astrid_core::{Error, Result, Risk};
use async_trait::async_trait;
use serde_json::{json, Value};

const MAX_BODY_BYTES: usize = 1_000_000;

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
            405 => " (not allowed in this state — already merged or closed?)",
            409 => " (the branch is out of date or the PR is not mergeable)",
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

fn pr_number(tool: &str, args: &Value) -> Result<u64> {
    args.get("number")
        .and_then(|n| n.as_u64())
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::ToolRefused {
            tool: tool.into(),
            reason: "missing required arg: number (positive integer)".into(),
        })
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

pub struct GithubPrView;

#[async_trait]
impl Tool for GithubPrView {
    fn name(&self) -> &str {
        "github_pr_view"
    }
    fn description(&self) -> &str {
        "Read one pull request: title, state, branches, mergeability, size and body."
    }
    fn risk(&self) -> Risk {
        Risk::External
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "number": {"type": "integer", "description": "pull request number"}
            },
            "required": ["repo", "number"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let number = pr_number(self.name(), args)?;
        let token = token(ctx)?;
        let (status, text) = call(
            reqwest::Method::GET,
            &format!("/repos/{repo}/pulls/{number}"),
            &token,
            None,
        )
        .await?;
        let pr = json_or_error(status, &text, &format!("github pr {repo}#{number}"))?;

        let mut out = format!(
            "#{number} {} [{}]{}\n{} → {}\n",
            str_of(&pr, "title"),
            str_of(&pr, "state"),
            if pr.get("draft").and_then(Value::as_bool).unwrap_or(false) {
                " (draft)"
            } else {
                ""
            },
            pr.pointer("/head/ref").and_then(Value::as_str).unwrap_or("?"),
            pr.pointer("/base/ref").and_then(Value::as_str).unwrap_or("?"),
        );
        out.push_str(&format!(
            "mergeable: {} · merged: {} · +{} −{} · {} file(s) · {} commit(s)\n",
            pr.get("mergeable")
                .and_then(Value::as_bool)
                .map(|b| b.to_string())
                .unwrap_or_else(|| "unknown".into()),
            pr.get("merged").and_then(Value::as_bool).unwrap_or(false),
            pr.get("additions").and_then(Value::as_u64).unwrap_or(0),
            pr.get("deletions").and_then(Value::as_u64).unwrap_or(0),
            pr.get("changed_files").and_then(Value::as_u64).unwrap_or(0),
            pr.get("commits").and_then(Value::as_u64).unwrap_or(0),
        ));
        let body = str_of(&pr, "body");
        if !body.trim().is_empty() {
            out.push('\n');
            out.push_str(&truncate_chars(body.trim(), TEXT_MAX_CHARS));
        }
        Ok(ToolOutput {
            content: out,
            meta_json: Some(json!({
                "repo": repo,
                "number": number,
                "state": str_of(&pr, "state"),
                "url": str_of(&pr, "html_url"),
            })),
        })
    }
}

pub struct GithubPrFiles;

#[async_trait]
impl Tool for GithubPrFiles {
    fn name(&self) -> &str {
        "github_pr_files"
    }
    fn description(&self) -> &str {
        "List the files a pull request changes, with status and line counts."
    }
    fn risk(&self) -> Risk {
        Risk::External
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "number": {"type": "integer", "description": "pull request number"}
            },
            "required": ["repo", "number"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let number = pr_number(self.name(), args)?;
        let token = token(ctx)?;
        let (status, text) = call(
            reqwest::Method::GET,
            &format!("/repos/{repo}/pulls/{number}/files?per_page=100"),
            &token,
            None,
        )
        .await?;
        let files = json_or_error(status, &text, &format!("github pr files {repo}#{number}"))?;
        let empty = Vec::new();
        let files = files.as_array().unwrap_or(&empty);
        if files.is_empty() {
            return Ok(ToolOutput {
                content: format!("{repo}#{number} changes no files"),
                meta_json: Some(json!({"repo": repo, "number": number, "files": 0})),
            });
        }
        let mut out = format!("{repo}#{number} — {} file(s)\n", files.len());
        for f in files.iter().take(100) {
            out.push_str(&format!(
                "{:>9} {} (+{} −{})\n",
                str_of(f, "status"),
                str_of(f, "filename"),
                f.get("additions").and_then(Value::as_u64).unwrap_or(0),
                f.get("deletions").and_then(Value::as_u64).unwrap_or(0),
            ));
        }
        if files.len() > 100 {
            out.push_str(&format!("… {} more\n", files.len() - 100));
        }
        Ok(ToolOutput {
            content: out,
            meta_json: Some(json!({"repo": repo, "number": number, "files": files.len()})),
        })
    }
}

pub struct GithubPrReview;

#[async_trait]
impl Tool for GithubPrReview {
    fn name(&self) -> &str {
        "github_pr_review"
    }
    fn description(&self) -> &str {
        "Submit a pull request review: APPROVE, REQUEST_CHANGES or COMMENT. \
         A body is required unless approving."
    }
    fn risk(&self) -> Risk {
        Risk::Write
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "number": {"type": "integer", "description": "pull request number"},
                "event": {"type": "string", "enum": ["APPROVE", "REQUEST_CHANGES", "COMMENT"]},
                "body": {"type": "string", "description": "the review text; required unless approving"}
            },
            "required": ["repo", "number", "event"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let number = pr_number(self.name(), args)?;
        let event = req_str(self.name(), args, "event")?.trim().to_uppercase();
        if !matches!(event.as_str(), "APPROVE" | "REQUEST_CHANGES" | "COMMENT") {
            return Err(Error::ToolRefused {
                tool: self.name().into(),
                reason: format!("event must be APPROVE, REQUEST_CHANGES or COMMENT, got {event:?}"),
            });
        }
        let body = opt_str(self.name(), args, "body")?.unwrap_or_default();
        if event != "APPROVE" && body.trim().is_empty() {
            return Err(Error::ToolRefused {
                tool: self.name().into(),
                reason: format!("a {event} review needs a body saying why"),
            });
        }
        let token = token(ctx)?;
        let mut payload = json!({ "event": event });
        if !body.trim().is_empty() {
            payload["body"] = json!(body.trim());
        }
        let (status, text) = call(
            reqwest::Method::POST,
            &format!("/repos/{repo}/pulls/{number}/reviews"),
            &token,
            Some(payload),
        )
        .await?;
        let review = json_or_error(status, &text, &format!("github review {repo}#{number}"))?;
        Ok(ToolOutput {
            content: format!(
                "{event} submitted on {repo}#{number}: {}\n{}",
                str_of(&review, "state"),
                str_of(&review, "html_url")
            ),
            meta_json: Some(json!({
                "repo": repo, "number": number, "event": event,
                "state": str_of(&review, "state"),
            })),
        })
    }
}

pub struct GithubPrUpdate;

#[async_trait]
impl Tool for GithubPrUpdate {
    fn name(&self) -> &str {
        "github_pr_update"
    }
    fn description(&self) -> &str {
        "Edit a pull request: set the title, the body, or open/close it."
    }
    fn risk(&self) -> Risk {
        Risk::Write
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "number": {"type": "integer", "description": "pull request number"},
                "title": {"type": "string"},
                "body": {"type": "string"},
                "state": {"type": "string", "enum": ["open", "closed"]}
            },
            "required": ["repo", "number"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let number = pr_number(self.name(), args)?;
        let mut payload = serde_json::Map::new();
        if let Some(title) = opt_str(self.name(), args, "title")? {
            if title.trim().is_empty() {
                return Err(Error::ToolRefused {
                    tool: self.name().into(),
                    reason: "title cannot be emptied".into(),
                });
            }
            payload.insert("title".into(), json!(title.trim()));
        }
        if let Some(body) = opt_str(self.name(), args, "body")? {
            payload.insert("body".into(), json!(body));
        }
        if let Some(state) = opt_str(self.name(), args, "state")? {
            let state = state.trim().to_lowercase();
            if !matches!(state.as_str(), "open" | "closed") {
                return Err(Error::ToolRefused {
                    tool: self.name().into(),
                    reason: format!("state must be open or closed, got {state:?}"),
                });
            }
            payload.insert("state".into(), json!(state));
        }
        if payload.is_empty() {
            return Err(Error::ToolRefused {
                tool: self.name().into(),
                reason: "nothing to change: pass title, body or state".into(),
            });
        }
        let token = token(ctx)?;
        let (status, text) = call(
            reqwest::Method::PATCH,
            &format!("/repos/{repo}/pulls/{number}"),
            &token,
            Some(Value::Object(payload)),
        )
        .await?;
        let pr = json_or_error(status, &text, &format!("github pr update {repo}#{number}"))?;
        Ok(ToolOutput {
            content: format!(
                "updated {repo}#{number}: {} [{}]\n{}",
                str_of(&pr, "title"),
                str_of(&pr, "state"),
                str_of(&pr, "html_url")
            ),
            meta_json: Some(json!({"repo": repo, "number": number, "state": str_of(&pr, "state")})),
        })
    }
}

pub struct GithubPrMerge;

#[async_trait]
impl Tool for GithubPrMerge {
    fn name(&self) -> &str {
        "github_pr_merge"
    }
    fn description(&self) -> &str {
        "Merge a pull request (squash by default) and report whether GitHub merged it."
    }
    fn risk(&self) -> Risk {
        Risk::Write
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "repo": {"type": "string", "description": "owner/name"},
                "number": {"type": "integer", "description": "pull request number"},
                "method": {"type": "string", "enum": ["squash", "merge", "rebase"]},
                "commit_title": {"type": "string"}
            },
            "required": ["repo", "number"]
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let repo = req_str(self.name(), args, "repo")?;
        validate_repo(&repo)?;
        let number = pr_number(self.name(), args)?;
        let method = opt_str(self.name(), args, "method")?
            .unwrap_or_else(|| "squash".into())
            .trim()
            .to_lowercase();
        if !matches!(method.as_str(), "squash" | "merge" | "rebase") {
            return Err(Error::ToolRefused {
                tool: self.name().into(),
                reason: format!("method must be squash, merge or rebase, got {method:?}"),
            });
        }
        let token = token(ctx)?;
        let mut payload = json!({ "merge_method": method });
        if let Some(title) = opt_str(self.name(), args, "commit_title")? {
            if !title.trim().is_empty() {
                payload["commit_title"] = json!(title.trim());
            }
        }
        let (status, text) = call(
            reqwest::Method::PUT,
            &format!("/repos/{repo}/pulls/{number}/merge"),
            &token,
            Some(payload),
        )
        .await?;
        // 200 = merged, 405 = not mergeable, 409 = head moved. GitHub answers
        // 200 with merged:false in some cases, so the body decides, not the code.
        let json = json_or_error(status, &text, &format!("github merge {repo}#{number}"))?;
        let merged = json.get("merged").and_then(Value::as_bool).unwrap_or(false);
        let message = str_of(&json, "message");
        if !merged {
            return Err(Error::Other(format!(
                "{repo}#{number} was not merged: {}",
                if message.is_empty() {
                    "GitHub did not say why".to_string()
                } else {
                    message
                }
            )));
        }
        Ok(ToolOutput {
            content: format!(
                "merged {repo}#{number} ({method}){}\n{}",
                if message.is_empty() {
                    String::new()
                } else {
                    format!(": {message}")
                },
                str_of(&json, "html_url")
            ),
            meta_json: Some(json!({"repo": repo, "number": number, "merged": true, "method": method})),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::make_ctx;

    #[tokio::test]
    async fn a_review_event_is_validated_before_anything_is_sent() {
        let (ctx, _rx, root) = make_ctx().await;
        let args = json!({"repo": "owner/name", "number": 3, "event": "LGTM"});
        let err = GithubPrReview.execute(&args, &ctx).await.unwrap_err().to_string();
        assert!(err.contains("APPROVE"), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_request_changes_review_needs_a_reason() {
        let (ctx, _rx, root) = make_ctx().await;
        let args = json!({"repo": "owner/name", "number": 3, "event": "request_changes"});
        let err = GithubPrReview.execute(&args, &ctx).await.unwrap_err().to_string();
        assert!(err.contains("needs a body"), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn an_empty_update_is_refused() {
        let (ctx, _rx, root) = make_ctx().await;
        let args = json!({"repo": "owner/name", "number": 3});
        let err = GithubPrUpdate.execute(&args, &ctx).await.unwrap_err().to_string();
        assert!(err.contains("nothing to change"), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_bad_merge_method_and_a_bad_pr_number_are_refused() {
        let (ctx, _rx, root) = make_ctx().await;
        let args = json!({"repo": "owner/name", "number": 3, "method": "yolo"});
        let err = GithubPrMerge.execute(&args, &ctx).await.unwrap_err().to_string();
        assert!(err.contains("squash"), "{err}");
        let args = json!({"repo": "owner/name", "number": 0});
        let err = GithubPrView.execute(&args, &ctx).await.unwrap_err().to_string();
        assert!(err.contains("number"), "{err}");
        let args = json!({"repo": "../x", "number": 1});
        let err = GithubPrView.execute(&args, &ctx).await.unwrap_err().to_string();
        assert!(err.contains("owner/name"), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// The whole loop against the real API: branch → file → PR → view → files
    /// → review → edit → merge. Ignored by default because it writes to a real
    /// repository; run it with `ASTRID_LIVE_REPO=owner/name GITHUB_TOKEN=…`
    /// and `--ignored`. Both branches are deleted at the end, and the PR merges
    /// into a throwaway base branch, never the default branch.
    #[tokio::test]
    #[ignore = "writes to a real repo; needs GITHUB_TOKEN and ASTRID_LIVE_REPO"]
    async fn live_pr_loop_works_end_to_end() {
        use crate::builtin::github_files::{GithubCreateBranch, GithubOpenPr, GithubWriteFile};

        let repo = std::env::var("ASTRID_LIVE_REPO")
            .unwrap_or_else(|_| "lewiseinstein15-Tech/astrid".to_string());
        let token_value = std::env::var("GITHUB_TOKEN").expect("GITHUB_TOKEN");
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let base = format!("astrid-live-base-{ts}");
        let head = format!("astrid-live-head-{ts}");
        let path = format!("docs/live-check-{ts}.md");
        let (ctx, _rx, root) = make_ctx().await;

        let created = GithubCreateBranch
            .execute(&json!({"repo": repo, "branch": base}), &ctx)
            .await
            .expect("base branch");
        assert!(created.content.contains("created"), "{}", created.content);
        GithubCreateBranch
            .execute(&json!({"repo": repo, "branch": head, "from": base}), &ctx)
            .await
            .expect("head branch");

        let wrote = GithubWriteFile
            .execute(
                &json!({
                    "repo": repo,
                    "path": path,
                    "content": format!("live check {ts}\n"),
                    "message": "astrid live check: add a file",
                    "branch": head,
                }),
                &ctx,
            )
            .await
            .expect("write file");
        assert!(wrote.content.contains("created"), "{}", wrote.content);

        let opened = GithubOpenPr
            .execute(
                &json!({
                    "repo": repo,
                    "title": format!("Astrid live check {ts}"),
                    "head": head,
                    "base": base,
                    "body": "Opened by the tool test. Safe to delete.",
                }),
                &ctx,
            )
            .await
            .expect("open pr");
        let url = opened.meta_json.as_ref().unwrap()["url"].as_str().unwrap().to_string();
        let number: u64 = url.rsplit('/').next().unwrap().parse().expect("pr number");

        let view = GithubPrView
            .execute(&json!({"repo": repo, "number": number}), &ctx)
            .await
            .expect("pr view");
        assert!(view.content.contains(&head), "{}", view.content);
        assert!(view.content.contains("[open]"), "{}", view.content);

        let files = GithubPrFiles
            .execute(&json!({"repo": repo, "number": number}), &ctx)
            .await
            .expect("pr files");
        assert!(files.content.contains(&path), "{}", files.content);

        let review = GithubPrReview
            .execute(
                &json!({"repo": repo, "number": number, "event": "COMMENT",
                        "body": "Live check: the tool reached the API."}),
                &ctx,
            )
            .await
            .expect("review");
        assert!(review.content.contains("COMMENTED"), "{}", review.content);

        let edited = GithubPrUpdate
            .execute(
                &json!({"repo": repo, "number": number, "body": "Edited by the live check."}),
                &ctx,
            )
            .await
            .expect("update");
        assert!(edited.content.contains("updated"), "{}", edited.content);

        let merged = GithubPrMerge
            .execute(&json!({"repo": repo, "number": number}), &ctx)
            .await
            .expect("merge");
        assert!(merged.content.contains("merged"), "{}", merged.content);

        // Cleanup: both branches go, the PR record stays as evidence.
        for branch in [head, base] {
            let response = client()
                .delete(format!("https://api.github.com/repos/{repo}/git/refs/heads/{branch}"))
                .header("Authorization", format!("Bearer {token_value}"))
                .header("Accept", "application/vnd.github+json")
                .header("User-Agent", "astrid")
                .send()
                .await
                .expect("delete branch");
            assert!(response.status().is_success(), "delete {branch}: {}", response.status());
        }
        std::fs::remove_dir_all(&root).ok();
    }
}
