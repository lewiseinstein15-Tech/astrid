//! browser_open / browser_observe / browser_act / browser_screenshot /
//! browser_close — the browser sandbox through the tool pipeline
//! (docs/browser-sandbox/ARCHITECTURE.md §9, phase P1).
//!
//! The engine is a `BrowserHost` owned by the runtime (Kotlin on Android); these
//! tools hold an `Arc` to it and never touch a WebView. Registration is
//! conditional: a build with no host (the TUI, a device whose WebView refused
//! the socket) does not advertise a capability it cannot serve.
//!
//! Risk classes follow the ladder in `astrid-tools::gate`:
//!
//! | tool | class | why |
//! |---|---|---|
//! | `browser_open` | `External` | new network egress, like `web_fetch` |
//! | `browser_observe` | `Safe` | reads the page that is already loaded |
//! | `browser_screenshot` | `Medium` | writes a PNG into Astrid's own data dir |
//! | `browser_act` | `Write` | a click can spend, send or delete; it always asks |
//! | `browser_close` | `Medium` | destroys the session's cookies and page |
//!
//! `browser_act` is `Write` rather than `External` on purpose: the click is the
//! irreversible half of the pair, and `classify_irreversible` cannot see the
//! control behind a coordinate. Until perception carries an accessible name
//! (P2), the whole verb asks.

use crate::registry::{truncate_chars, Tool, ToolCtx, ToolOutput};
use astrid_core::browser::{
    check_navigable, BrowserError, BrowserHost, ClickRequest, OpenRequest, PageSnapshot,
    ShotRequest, DEFAULT_SESSION,
};
use astrid_core::{Error, Result, Risk};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

/// How much page text the model gets. The page is a document, not a prompt;
/// a 2 MB body would spend the whole context on one call.
const TEXT_MAX_CHARS: usize = 6_000;
/// Interactive elements listed per observe. Enough to act, small enough to read.
const REFS_MAX: usize = 40;
/// A fixed, read-only script. It is Astrid's own constant, never model input,
/// so listing refs does not open the `browser_eval` surface.
const REFS_SCRIPT: &str = r#"
(() => {
  const sel = 'a[href],button,input,select,textarea,[role=button],[role=link],[contenteditable=true]';
  const nodes = Array.prototype.slice.call(document.querySelectorAll(sel), 0, 40);
  return nodes.map((el, i) => {
    const r = el.getBoundingClientRect();
    const raw = el.innerText || el.value || el.getAttribute('aria-label') ||
                el.getAttribute('placeholder') || el.getAttribute('title') || el.tagName;
    return {
      i: i + 1,
      tag: el.tagName.toLowerCase(),
      label: String(raw).replace(/\s+/g, ' ').trim().slice(0, 80),
      x: Math.round(r.left + r.width / 2),
      y: Math.round(r.top + r.height / 2)
    };
  }).filter(e => e.x > 0 && e.y > 0);
})()
"#;

/// One interactive element as the model sees it: a number it can name in
/// `browser_act`, the control's own label, and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PageRef {
    index: u32,
    tag: String,
    label: String,
    x: i64,
    y: i64,
}

/// Map a runtime failure onto the core's error type, keeping the stable code
/// so the receipt and the model say the same thing.
fn tool_err(tool: &str, err: BrowserError) -> Error {
    match err {
        BrowserError::Refused(reason) => Error::ToolRefused {
            tool: tool.to_string(),
            reason,
        },
        other => Error::Other(format!("{tool}: {} ({})", other, other.code())),
    }
}

fn session_of(args: &Value) -> String {
    args.get("session")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_SESSION)
        .to_string()
}

fn refs_of(host: &dyn BrowserHost, session: &str) -> Vec<PageRef> {
    let out = match host.evaluate(&astrid_core::browser::EvalRequest {
        session: session.to_string(),
        script: REFS_SCRIPT.to_string(),
    }) {
        Ok(out) => out,
        // Perception is an extra, not the point of the call: a page that
        // refuses the script still has readable text.
        Err(_) => return Vec::new(),
    };
    let parsed: Value = match serde_json::from_str(&out.value) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    parsed
        .as_array()
        .map(|items| {
            items
                .iter()
                .take(REFS_MAX)
                .filter_map(|item| {
                    Some(PageRef {
                        index: item.get("i")?.as_u64()? as u32,
                        tag: item.get("tag")?.as_str()?.to_string(),
                        label: item.get("label")?.as_str()?.to_string(),
                        x: item.get("x")?.as_i64()?,
                        y: item.get("y")?.as_i64()?,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Render a snapshot the way a person would read it: where we are, what it is,
/// what can be clicked, then the text.
fn render(page: &PageSnapshot, refs: &[PageRef]) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "{}{}\n",
        if page.url.is_empty() { "(no page)" } else { &page.url },
        if page.title.is_empty() {
            String::new()
        } else {
            format!(" — \"{}\"", page.title)
        }
    ));
    out.push_str(&format!(
        "{} · {} · {} interactive · {} ms\n",
        page.control_plane.as_str(),
        if page.settled { "settled" } else { "still loading" },
        page.elements,
        page.elapsed_ms
    ));
    if !refs.is_empty() {
        out.push_str("\n## Interactive elements\n");
        for r in refs {
            out.push_str(&format!(
                "[{}] {} \"{}\" @ ({}, {})\n",
                r.index, r.tag, r.label, r.x, r.y
            ));
        }
    }
    if !page.text.trim().is_empty() {
        out.push_str("\n## Text\n");
        out.push_str(&truncate_chars(&page.text, TEXT_MAX_CHARS));
        out.push('\n');
    }
    out
}

pub struct BrowserOpen {
    host: Arc<dyn BrowserHost>,
}

impl BrowserOpen {
    pub fn new(host: Arc<dyn BrowserHost>) -> Self {
        Self { host }
    }
}

#[async_trait]
impl Tool for BrowserOpen {
    fn name(&self) -> &str {
        "browser_open"
    }
    fn description(&self) -> &str {
        "Open an http(s) URL in the sandboxed browser and return the page: title, \
         readable text, and a numbered list of clickable elements with their \
         coordinates (use browser_act with a coordinate to click one)."
    }
    fn risk(&self) -> Risk {
        Risk::External
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {"type": "string", "description": "http or https URL"},
                "wait_ms": {
                    "type": "integer",
                    "description": "how long to wait for the page to settle (default 8000)"
                },
                "session": {"type": "string", "description": "cookie jar name (default 'default')"}
            },
            "required": ["url"]
        })
    }
    async fn execute(&self, args: &Value, _ctx: &ToolCtx) -> Result<ToolOutput> {
        let url = crate::builtin::req_str("browser_open", args, "url")?;
        // Defense in depth: the seam refuses this too, but a refusal must not
        // depend on the runtime being reachable.
        check_navigable(&url).map_err(|e| tool_err("browser_open", e))?;
        let wait_ms = args
            .get("wait_ms")
            .and_then(Value::as_u64)
            .unwrap_or(8_000)
            .clamp(500, 30_000);
        let session = session_of(args);
        let page = self
            .host
            .open(&OpenRequest::new(url).session(session.clone()).wait_ms(wait_ms))
            .map_err(|e| tool_err("browser_open", e))?;
        let refs = refs_of(self.host.as_ref(), &session);
        Ok(ToolOutput {
            content: render(&page, &refs),
            meta_json: Some(json!({"url": page.url, "title": page.title})),
        })
    }
}

pub struct BrowserObserve {
    host: Arc<dyn BrowserHost>,
}

impl BrowserObserve {
    pub fn new(host: Arc<dyn BrowserHost>) -> Self {
        Self { host }
    }
}

#[async_trait]
impl Tool for BrowserObserve {
    fn name(&self) -> &str {
        "browser_observe"
    }
    fn description(&self) -> &str {
        "Look at the page the browser already has open, without reloading it. \
         Returns the title, text and the numbered clickable elements with their \
         coordinates."
    }
    fn risk(&self) -> Risk {
        Risk::Safe
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "session": {"type": "string", "description": "cookie jar name (default 'default')"}
            }
        })
    }
    async fn execute(&self, args: &Value, _ctx: &ToolCtx) -> Result<ToolOutput> {
        let session = session_of(args);
        let page = self
            .host
            .observe(&session)
            .map_err(|e| tool_err("browser_observe", e))?;
        let refs = refs_of(self.host.as_ref(), &session);
        Ok(ToolOutput {
            content: render(&page, &refs),
            meta_json: Some(json!({"url": page.url, "title": page.title})),
        })
    }
}

pub struct BrowserAct {
    host: Arc<dyn BrowserHost>,
}

impl BrowserAct {
    pub fn new(host: Arc<dyn BrowserHost>) -> Self {
        Self { host }
    }
}

#[async_trait]
impl Tool for BrowserAct {
    fn name(&self) -> &str {
        "browser_act"
    }
    fn description(&self) -> &str {
        "Click the page at a point in CSS pixels (take the coordinates from \
         browser_open/browser_observe). Returns the honest verdict: navigated, \
         changed, or no_effect."
    }
    fn risk(&self) -> Risk {
        Risk::Write
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "x": {"type": "number", "description": "x in CSS pixels"},
                "y": {"type": "number", "description": "y in CSS pixels"},
                "session": {"type": "string", "description": "cookie jar name (default 'default')"}
            },
            "required": ["x", "y"]
        })
    }
    async fn execute(&self, args: &Value, _ctx: &ToolCtx) -> Result<ToolOutput> {
        let x = args.get("x").and_then(Value::as_f64).ok_or_else(|| {
            Error::ToolRefused {
                tool: "browser_act".into(),
                reason: "missing required arg: x (number)".into(),
            }
        })?;
        let y = args.get("y").and_then(Value::as_f64).ok_or_else(|| {
            Error::ToolRefused {
                tool: "browser_act".into(),
                reason: "missing required arg: y (number)".into(),
            }
        })?;
        let session = session_of(args);
        let act = self
            .host
            .click(&ClickRequest { session, x, y })
            .map_err(|e| tool_err("browser_act", e))?;
        let verdict = match act.effect.as_str() {
            "navigated" => "the page navigated",
            "changed" => "the page changed",
            "no_effect" => "nothing changed — the point may be empty or the control needs a scroll",
            other => other,
        };
        Ok(ToolOutput {
            content: format!(
                "{verdict}\nnow: {}{}\n",
                if act.url.is_empty() { "(no page)" } else { &act.url },
                if act.title.is_empty() {
                    String::new()
                } else {
                    format!(" — \"{}\"", act.title)
                }
            ),
            meta_json: Some(json!({"effect": act.effect, "url": act.url})),
        })
    }
}

pub struct BrowserScreenshot {
    host: Arc<dyn BrowserHost>,
}

impl BrowserScreenshot {
    pub fn new(host: Arc<dyn BrowserHost>) -> Self {
        Self { host }
    }
}

#[async_trait]
impl Tool for BrowserScreenshot {
    fn name(&self) -> &str {
        "browser_screenshot"
    }
    fn description(&self) -> &str {
        "Capture the visible page as a PNG and save it under the sandbox; returns \
         the file path and its size. Evidence for a receipt, not a substitute for \
         browser_observe's text."
    }
    fn risk(&self) -> Risk {
        Risk::Medium
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "session": {"type": "string", "description": "cookie jar name (default 'default')"}
            }
        })
    }
    async fn execute(&self, args: &Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let session = session_of(args);
        let frame = self
            .host
            .screenshot(&ShotRequest { session })
            .map_err(|e| tool_err("browser_screenshot", e))?;
        if frame.png.is_empty() {
            return Err(Error::Other(
                "browser_screenshot: the runtime returned an empty image".into(),
            ));
        }
        let dir = ctx.data_dir.join("browser-shots");
        std::fs::create_dir_all(&dir)?;
        let name = format!("shot-{}.png", astrid_core::ids::new_id("b"));
        let path = dir.join(&name);
        std::fs::write(&path, &frame.png)?;
        Ok(ToolOutput {
            content: format!(
                "saved {}\n{}x{} px, {} bytes",
                path.display(),
                frame.width,
                frame.height,
                frame.png.len()
            ),
            meta_json: Some(json!({"path": path.display().to_string()})),
        })
    }
}

pub struct BrowserClose {
    host: Arc<dyn BrowserHost>,
}

impl BrowserClose {
    pub fn new(host: Arc<dyn BrowserHost>) -> Self {
        Self { host }
    }
}

#[async_trait]
impl Tool for BrowserClose {
    fn name(&self) -> &str {
        "browser_close"
    }
    fn description(&self) -> &str {
        "Close the browser session: drop its cookies, storage and open page. The \
         next browser_open starts clean."
    }
    fn risk(&self) -> Risk {
        Risk::Medium
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "session": {"type": "string", "description": "cookie jar name (default 'default')"}
            }
        })
    }
    async fn execute(&self, args: &Value, _ctx: &ToolCtx) -> Result<ToolOutput> {
        let session = session_of(args);
        self.host
            .close(&session)
            .map_err(|e| tool_err("browser_close", e))?;
        Ok(ToolOutput {
            content: format!("closed the browser session '{session}'"),
            meta_json: None,
        })
    }
}

/// The five browser tools, in menu order, bound to one engine.
pub fn browser_tools(host: Arc<dyn BrowserHost>) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(BrowserOpen::new(host.clone())) as Arc<dyn Tool>,
        Arc::new(BrowserObserve::new(host.clone())),
        Arc::new(BrowserAct::new(host.clone())),
        Arc::new(BrowserScreenshot::new(host.clone())),
        Arc::new(BrowserClose::new(host)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use astrid_core::browser::{
        ActOutcome, CapabilityMatrix, ControlPlane, EvalOutcome, EvalRequest, Frame,
    };
    use std::sync::Mutex;

    /// A host that answers from memory and records what it was asked. No
    /// WebView, no CDP: this is the contract the tools must honour.
    struct FakeHost {
        page: PageSnapshot,
        clicks: Mutex<Vec<(f64, f64)>>,
        closed: Mutex<Vec<String>>,
        refs: String,
        eval_fails: bool,
    }

    impl FakeHost {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                page: PageSnapshot {
                    url: "https://example.com/".into(),
                    title: "Example Domain".into(),
                    text: "This domain is for use in examples.".into(),
                    elements: 1,
                    frame_png: None,
                    control_plane: ControlPlane::Cdp,
                    settled: true,
                    elapsed_ms: 120,
                },
                clicks: Mutex::new(Vec::new()),
                closed: Mutex::new(Vec::new()),
                refs: r#"[{"i":1,"tag":"a","label":"More information...","x":180,"y":322}]"#
                    .into(),
                eval_fails: false,
            })
        }

        fn without_refs() -> Arc<Self> {
            let mut host = Arc::try_unwrap(Self::new()).ok().expect("unique");
            host.eval_fails = true;
            Arc::new(host)
        }
    }

    impl BrowserHost for FakeHost {
        fn open(&self, _req: &OpenRequest) -> std::result::Result<PageSnapshot, BrowserError> {
            Ok(self.page.clone())
        }
        fn observe(&self, _session: &str) -> std::result::Result<PageSnapshot, BrowserError> {
            Ok(self.page.clone())
        }
        fn close(&self, session: &str) -> std::result::Result<(), BrowserError> {
            self.closed.lock().unwrap().push(session.to_string());
            Ok(())
        }
        fn evaluate(
            &self,
            _req: &EvalRequest,
        ) -> std::result::Result<EvalOutcome, BrowserError> {
            if self.eval_fails {
                return Err(BrowserError::Protocol("no script".into()));
            }
            Ok(EvalOutcome {
                value: self.refs.clone(),
                elapsed_ms: 2,
            })
        }
        fn click(&self, req: &ClickRequest) -> std::result::Result<ActOutcome, BrowserError> {
            self.clicks.lock().unwrap().push((req.x, req.y));
            Ok(ActOutcome {
                effect: "navigated".into(),
                url: "https://example.com/second".into(),
                title: "Second".into(),
            })
        }
        fn screenshot(&self, _req: &ShotRequest) -> std::result::Result<Frame, BrowserError> {
            Ok(Frame {
                png: vec![0x89, b'P', b'N', b'G', 1, 2, 3],
                width: 412,
                height: 915,
            })
        }
        fn probe(&self) -> std::result::Result<CapabilityMatrix, BrowserError> {
            Ok(CapabilityMatrix {
                cdp: true,
                control_plane: ControlPlane::Cdp,
                webview_version: "test".into(),
                domains: vec!["Page".into()],
                notes: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn open_renders_title_text_and_actionable_refs() {
        let (ctx, _rx, _root) = crate::test_support::make_ctx().await;
        let tool = BrowserOpen::new(FakeHost::new());
        let out = tool
            .execute(&json!({"url": "https://example.com/"}), &ctx)
            .await
            .unwrap();
        assert!(out.content.contains("Example Domain"), "{}", out.content);
        assert!(
            out.content.contains("This domain is for use"),
            "{}",
            out.content
        );
        assert!(
            out.content.contains("[1] a \"More information...\" @ (180, 322)"),
            "refs must be clickable coordinates: {}",
            out.content
        );
        assert!(out.content.contains("cdp · settled · 1 interactive · 120 ms"));
    }

    #[tokio::test]
    async fn open_refuses_a_local_target_without_asking_the_runtime() {
        let (ctx, _rx, _root) = crate::test_support::make_ctx().await;
        let tool = BrowserOpen::new(FakeHost::new());
        let err = tool
            .execute(&json!({"url": "http://127.0.0.1:8080/"}), &ctx)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("refused"), "{err}");
    }

    #[tokio::test]
    async fn observe_survives_a_page_that_refuses_the_refs_script() {
        let (ctx, _rx, _root) = crate::test_support::make_ctx().await;
        let tool = BrowserObserve::new(FakeHost::without_refs());
        let out = tool.execute(&json!({}), &ctx).await.unwrap();
        assert!(out.content.contains("This domain is for use"));
        assert!(!out.content.contains("## Interactive elements"));
    }

    #[tokio::test]
    async fn act_reports_the_honest_verdict_and_the_new_url() {
        let (ctx, _rx, _root) = crate::test_support::make_ctx().await;
        let host = FakeHost::new();
        let tool = BrowserAct::new(host.clone());
        let out = tool
            .execute(&json!({"x": 180, "y": 322}), &ctx)
            .await
            .unwrap();
        assert!(out.content.contains("the page navigated"), "{}", out.content);
        assert!(out.content.contains("/second"));
        assert_eq!(host.clicks.lock().unwrap().as_slice(), &[(180.0, 322.0)]);
    }

    #[tokio::test]
    async fn act_requires_both_coordinates() {
        let (ctx, _rx, _root) = crate::test_support::make_ctx().await;
        let tool = BrowserAct::new(FakeHost::new());
        let err = tool.execute(&json!({"x": 1}), &ctx).await.unwrap_err();
        assert!(err.to_string().contains("missing required arg: y"));
    }

    #[tokio::test]
    async fn screenshot_lands_in_the_sandbox_and_says_where() {
        let (ctx, _rx, _root) = crate::test_support::make_ctx().await;
        let tool = BrowserScreenshot::new(FakeHost::new());
        let out = tool.execute(&json!({}), &ctx).await.unwrap();
        let path = out
            .meta_json
            .as_ref()
            .and_then(|m| m.get("path"))
            .and_then(Value::as_str)
            .expect("a path");
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[..4], b"\x89PNG");
        assert!(out.content.contains("412x915 px"));
    }

    #[tokio::test]
    async fn close_names_the_session_it_closed() {
        let (ctx, _rx, _root) = crate::test_support::make_ctx().await;
        let host = FakeHost::new();
        let tool = BrowserClose::new(host.clone());
        let out = tool
            .execute(&json!({"session": "research"}), &ctx)
            .await
            .unwrap();
        assert!(out.content.contains("'research'"));
        assert_eq!(host.closed.lock().unwrap().as_slice(), &["research"]);
    }
}
