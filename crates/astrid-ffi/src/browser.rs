//! The browser seam, FFI side (docs/browser-sandbox/ARCHITECTURE.md §2.2).
//!
//! `astrid_core::browser::BrowserHost` is the trait the tools call. Kotlin
//! cannot implement a Rust trait directly, so this module exposes a UniFFI
//! **callback interface** with the same verbs and wraps it back into the trait.
//! The conversion is the whole point: the rest of the core only ever sees
//! `dyn BrowserHost`, so a remote backend (an OpenHands/Playwright endpoint)
//! can replace the Android runtime without touching a tool.
//!
//! Deadline discipline lives on the Kotlin side (it must cancel the CDP call),
//! but the trait contract is enforced here: a callback that throws is mapped to
//! a typed error, never to a panic.

use std::sync::Arc;

use astrid_core::browser::{
    ActOutcome, BrowserError, BrowserHost, CapabilityMatrix, ClickRequest, ControlPlane,
    EvalOutcome, EvalRequest, Frame, OpenRequest, PageSnapshot, ShotRequest,
};
use uniffi::Record;

/// A page as the model sees it. `text` is the readable body; `frame_png` is the
/// visible frame when the runtime captured one.
#[derive(Debug, Clone, Record)]
pub struct BrowserPage {
    pub url: String,
    pub title: String,
    pub text: String,
    pub elements: u32,
    pub frame_png: Option<Vec<u8>>,
    /// `cdp` or `in_page`.
    pub control_plane: String,
    pub settled: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Record)]
pub struct BrowserFrame {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Record)]
pub struct BrowserAct {
    pub effect: String,
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, Record)]
pub struct BrowserEval {
    pub value: String,
    pub elapsed_ms: u64,
}

/// What this device's WebView can do, measured. The Capabilities screen shows
/// it; nothing in the core assumes a CDP domain exists.
#[derive(Debug, Clone, Record)]
pub struct BrowserCapabilities {
    pub cdp: bool,
    pub control_plane: String,
    pub webview_version: String,
    pub domains: Vec<String>,
    pub notes: Vec<String>,
}

/// The browser error, in the shape UniFFI can carry. Mirrors
/// [`astrid_core::browser::BrowserError`] one-to-one.
#[derive(Debug, uniffi::Error)]
pub enum BrowserFfiError {
    Unavailable { reason: String },
    Timeout { op: String, ms: u64 },
    Cancelled,
    Refused { reason: String },
    Navigation { reason: String },
    Protocol { reason: String },
}

impl std::fmt::Display for BrowserFfiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BrowserFfiError::Unavailable { reason } => write!(f, "browser unavailable: {reason}"),
            BrowserFfiError::Timeout { op, ms } => {
                write!(f, "{op} timed out after {ms} ms (cancelled)")
            }
            BrowserFfiError::Cancelled => write!(f, "cancelled"),
            BrowserFfiError::Refused { reason } => write!(f, "refused: {reason}"),
            BrowserFfiError::Navigation { reason } => write!(f, "navigation failed: {reason}"),
            BrowserFfiError::Protocol { reason } => write!(f, "protocol error: {reason}"),
        }
    }
}

impl From<BrowserError> for BrowserFfiError {
    fn from(err: BrowserError) -> Self {
        match err {
            BrowserError::Unavailable(reason) => BrowserFfiError::Unavailable { reason },
            BrowserError::Timeout { op, ms } => BrowserFfiError::Timeout { op, ms },
            BrowserError::Cancelled => BrowserFfiError::Cancelled,
            BrowserError::Refused(reason) => BrowserFfiError::Refused { reason },
            BrowserError::Navigation(reason) => BrowserFfiError::Navigation { reason },
            BrowserError::Protocol(reason) => BrowserFfiError::Protocol { reason },
        }
    }
}

impl From<BrowserFfiError> for BrowserError {
    fn from(err: BrowserFfiError) -> Self {
        match err {
            BrowserFfiError::Unavailable { reason } => BrowserError::Unavailable(reason),
            BrowserFfiError::Timeout { op, ms } => BrowserError::Timeout { op, ms },
            BrowserFfiError::Cancelled => BrowserError::Cancelled,
            BrowserFfiError::Refused { reason } => BrowserError::Refused(reason),
            BrowserFfiError::Navigation { reason } => BrowserError::Navigation(reason),
            BrowserFfiError::Protocol { reason } => BrowserError::Protocol(reason),
        }
    }
}

fn plane(name: &str) -> ControlPlane {
    if name.eq_ignore_ascii_case("cdp") {
        ControlPlane::Cdp
    } else {
        ControlPlane::InPage
    }
}

impl From<BrowserPage> for PageSnapshot {
    fn from(page: BrowserPage) -> Self {
        PageSnapshot {
            url: page.url,
            title: page.title,
            text: page.text,
            elements: page.elements,
            frame_png: page.frame_png,
            control_plane: plane(&page.control_plane),
            settled: page.settled,
            elapsed_ms: page.elapsed_ms,
        }
    }
}

impl From<BrowserCapabilities> for CapabilityMatrix {
    fn from(caps: BrowserCapabilities) -> Self {
        CapabilityMatrix {
            cdp: caps.cdp,
            control_plane: plane(&caps.control_plane),
            webview_version: caps.webview_version,
            domains: caps.domains,
            notes: caps.notes,
        }
    }
}

/// Implemented in Kotlin by `BrowserRuntime`. Every method is called from a
/// tool worker thread and must bound itself: the runtime cancels the
/// underlying CDP call before returning `Timeout`.
#[uniffi::export(callback_interface)]
pub trait BrowserHostCallback: Send + Sync {
    fn open(&self, session: String, url: String, wait_ms: u64) -> Result<BrowserPage, BrowserFfiError>;
    fn observe(&self, session: String) -> Result<BrowserPage, BrowserFfiError>;
    fn close(&self, session: String) -> Result<(), BrowserFfiError>;
    fn evaluate(&self, session: String, script: String) -> Result<BrowserEval, BrowserFfiError>;
    fn click(&self, session: String, x: f64, y: f64) -> Result<BrowserAct, BrowserFfiError>;
    fn screenshot(&self, session: String) -> Result<BrowserFrame, BrowserFfiError>;
    fn probe(&self) -> Result<BrowserCapabilities, BrowserFfiError>;
}

/// Bridges the UniFFI callback into the core trait. This is the only adapter
/// in the system; everything downstream is `dyn BrowserHost`.
pub struct CallbackHost {
    inner: Arc<dyn BrowserHostCallback>,
}

impl CallbackHost {
    pub fn new(inner: Arc<dyn BrowserHostCallback>) -> Self {
        Self { inner }
    }
}

impl BrowserHost for CallbackHost {
    fn open(&self, req: &OpenRequest) -> Result<PageSnapshot, BrowserError> {
        // Policy first: the runtime must never be asked to open a local file
        // or the phone's own network, and the refusal must not depend on the
        // Kotlin side remembering to check.
        astrid_core::browser::check_navigable(&req.url)?;
        let page = self
            .inner
            .open(req.session.clone(), req.url.clone(), req.wait_ms)
            .map_err(BrowserError::from)?;
        Ok(page.into())
    }

    fn observe(&self, session: &str) -> Result<PageSnapshot, BrowserError> {
        let page = self
            .inner
            .observe(session.to_string())
            .map_err(BrowserError::from)?;
        Ok(page.into())
    }

    fn close(&self, session: &str) -> Result<(), BrowserError> {
        self.inner
            .close(session.to_string())
            .map_err(BrowserError::from)
    }

    fn evaluate(&self, req: &EvalRequest) -> Result<EvalOutcome, BrowserError> {
        let out = self
            .inner
            .evaluate(req.session.clone(), req.script.clone())
            .map_err(BrowserError::from)?;
        Ok(EvalOutcome {
            value: out.value,
            elapsed_ms: out.elapsed_ms,
        })
    }

    fn click(&self, req: &ClickRequest) -> Result<ActOutcome, BrowserError> {
        let out = self
            .inner
            .click(req.session.clone(), req.x, req.y)
            .map_err(BrowserError::from)?;
        Ok(ActOutcome {
            effect: out.effect,
            url: out.url,
            title: out.title,
        })
    }

    fn screenshot(&self, req: &ShotRequest) -> Result<Frame, BrowserError> {
        let out = self
            .inner
            .screenshot(req.session.clone())
            .map_err(BrowserError::from)?;
        Ok(Frame {
            png: out.png,
            width: out.width,
            height: out.height,
        })
    }

    fn probe(&self) -> Result<CapabilityMatrix, BrowserError> {
        let caps = self.inner.probe().map_err(BrowserError::from)?;
        Ok(caps.into())
    }
}

impl From<PageSnapshot> for BrowserPage {
    fn from(page: PageSnapshot) -> Self {
        BrowserPage {
            url: page.url,
            title: page.title,
            text: page.text,
            elements: page.elements,
            frame_png: page.frame_png,
            control_plane: page.control_plane.as_str().to_string(),
            settled: page.settled,
            elapsed_ms: page.elapsed_ms,
        }
    }
}

impl From<CapabilityMatrix> for BrowserCapabilities {
    fn from(caps: CapabilityMatrix) -> Self {
        BrowserCapabilities {
            cdp: caps.cdp,
            control_plane: caps.control_plane.as_str().to_string(),
            webview_version: caps.webview_version,
            domains: caps.domains,
            notes: caps.notes,
        }
    }
}

impl From<Frame> for BrowserFrame {
    fn from(frame: Frame) -> Self {
        BrowserFrame {
            png: frame.png,
            width: frame.width,
            height: frame.height,
        }
    }
}

impl From<ActOutcome> for BrowserAct {
    fn from(act: ActOutcome) -> Self {
        BrowserAct {
            effect: act.effect,
            url: act.url,
            title: act.title,
        }
    }
}

impl From<EvalOutcome> for BrowserEval {
    fn from(out: EvalOutcome) -> Self {
        BrowserEval {
            value: out.value,
            elapsed_ms: out.elapsed_ms,
        }
    }
}

/// Wrap a Kotlin implementation into the trait the core stores.
pub fn install(host: Box<dyn BrowserHostCallback>) -> Arc<dyn BrowserHost> {
    Arc::new(CallbackHost::new(Arc::from(host)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A host that records what it was asked and answers with a canned page.
    /// Proves the adapter without a device.
    #[derive(Default)]
    struct FakeHost {
        opened: Mutex<Vec<String>>,
    }

    impl BrowserHostCallback for FakeHost {
        fn open(
            &self,
            _session: String,
            url: String,
            _wait_ms: u64,
        ) -> Result<BrowserPage, BrowserFfiError> {
            self.opened.lock().unwrap().push(url.clone());
            Ok(BrowserPage {
                url,
                title: "Example".into(),
                text: "hello".into(),
                elements: 3,
                frame_png: None,
                control_plane: "cdp".into(),
                settled: true,
                elapsed_ms: 42,
            })
        }

        fn observe(&self, _session: String) -> Result<BrowserPage, BrowserFfiError> {
            Ok(BrowserPage {
                url: "https://example.com/".into(),
                title: "Example".into(),
                text: "hello".into(),
                elements: 3,
                frame_png: None,
                control_plane: "cdp".into(),
                settled: true,
                elapsed_ms: 1,
            })
        }

        fn close(&self, _session: String) -> Result<(), BrowserFfiError> {
            Ok(())
        }

        fn evaluate(
            &self,
            _session: String,
            _script: String,
        ) -> Result<BrowserEval, BrowserFfiError> {
            Ok(BrowserEval {
                value: "\"h1\"".into(),
                elapsed_ms: 1,
            })
        }

        fn click(
            &self,
            _session: String,
            _x: f64,
            _y: f64,
        ) -> Result<BrowserAct, BrowserFfiError> {
            Err(BrowserFfiError::Protocol {
                reason: "not in this test".into(),
            })
        }

        fn screenshot(&self, _session: String) -> Result<BrowserFrame, BrowserFfiError> {
            Err(BrowserFfiError::Unavailable {
                reason: "no frames".into(),
            })
        }

        fn probe(&self) -> Result<BrowserCapabilities, BrowserFfiError> {
            Ok(BrowserCapabilities {
                cdp: true,
                control_plane: "cdp".into(),
                webview_version: "Chrome/140".into(),
                domains: vec!["Page".into(), "Input".into()],
                notes: vec![],
            })
        }
    }

    #[test]
    fn the_callback_is_reachable_through_the_core_trait() {
        let host = install(Box::new(FakeHost::default()));
        let page = host.open(&OpenRequest::new("https://example.com")).unwrap();
        assert_eq!(page.title, "Example");
        assert_eq!(page.control_plane, ControlPlane::Cdp);
        assert!(page.settled);

        let caps = host.probe().unwrap();
        assert!(caps.cdp);
        assert_eq!(caps.domains, vec!["Page".to_string(), "Input".to_string()]);
    }

    #[test]
    fn the_policy_runs_before_the_runtime_is_asked() {
        let fake = Arc::new(FakeHost::default());
        let host = CallbackHost::new(fake.clone());
        let err = host
            .open(&OpenRequest::new("file:///etc/passwd"))
            .expect_err("local files are refused");
        assert_eq!(err.code(), "refused");
        assert!(
            fake.opened.lock().unwrap().is_empty(),
            "a refused URL must never reach the engine"
        );
    }

    #[test]
    fn engine_errors_keep_their_kind_across_the_seam() {
        let host = install(Box::new(FakeHost::default()));
        let err = host
            .click(&ClickRequest {
                session: "default".into(),
                x: 1.0,
                y: 2.0,
            })
            .expect_err("the fake refuses clicks");
        assert_eq!(err.code(), "protocol_error");
        assert_eq!(err.to_string(), "protocol error: not in this test");

        let err = host
            .screenshot(&ShotRequest {
                session: "default".into(),
            })
            .expect_err("the fake has no frames");
        assert_eq!(err.code(), "browser_unavailable");
    }
}
