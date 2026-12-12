//! The browser sandbox vocabulary (docs/browser-sandbox/ARCHITECTURE.md).
//!
//! The core owns the *policy* and the *shape* of a browser interaction; the
//! runtime (Kotlin, system WebView over CDP) owns the engine. This module is
//! the seam between them: `BrowserHost` is implemented on the Android side and
//! called from a tool worker thread, so every call here is a boundary that must
//! be bounded in time and honest about failure.
//!
//! Two rules live here because they must be deterministic and testable without
//! a device:
//!
//! - [`check_navigable`] refuses the URLs a page must never reach (local
//!   files, intents, the phone's own network).
//! - [`classify_irreversible`] names the actions that always need the user,
//!   whatever grant the session holds.

use std::fmt;

/// The session a call belongs to. One session is one cookie jar; the runtime
/// may run several, the core only names them.
pub const DEFAULT_SESSION: &str = "default";

/// Which control plane answered. A receipt says which one, because the
/// in-page fallback is a weaker instrument than CDP and the difference is
/// user-visible when a site misbehaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlPlane {
    /// Chrome DevTools Protocol over the WebView's abstract socket.
    Cdp,
    /// Injected page script only; no debug socket exists.
    InPage,
}

impl ControlPlane {
    pub fn as_str(self) -> &'static str {
        match self {
            ControlPlane::Cdp => "cdp",
            ControlPlane::InPage => "in_page",
        }
    }
}

impl fmt::Display for ControlPlane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a browser call did not produce a result. Every variant carries enough
/// for the receipt to say what happened; none of them is "unknown".
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BrowserError {
    /// No runtime attached (TUI, no WebView, probe failed). The reason is
    /// measured, not guessed.
    #[error("browser unavailable: {0}")]
    Unavailable(String),
    /// The call exceeded its deadline and was cancelled in the runtime.
    #[error("{op} timed out after {ms} ms (cancelled)")]
    Timeout { op: String, ms: u64 },
    /// Cancelled by the user or by turn cancellation.
    #[error("cancelled")]
    Cancelled,
    /// Policy refused before the runtime was asked.
    #[error("refused: {0}")]
    Refused(String),
    /// The navigation itself failed (DNS, TLS, HTTP error page).
    #[error("navigation failed: {0}")]
    Navigation(String),
    /// The runtime answered with a protocol or engine error.
    #[error("protocol error: {0}")]
    Protocol(String),
}

impl BrowserError {
    /// A short stable code for receipts and the model, never a sentence.
    pub fn code(&self) -> &'static str {
        match self {
            BrowserError::Unavailable(_) => "browser_unavailable",
            BrowserError::Timeout { .. } => "browser_timeout",
            BrowserError::Cancelled => "cancelled",
            BrowserError::Refused(_) => "refused",
            BrowserError::Navigation(_) => "navigation_failed",
            BrowserError::Protocol(_) => "protocol_error",
        }
    }
}

/// Open a URL and come back with what the page shows once it settles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub session: String,
    pub url: String,
    /// How long the runtime may spend settling before answering anyway. The
    /// page is still returned; `settled` says whether it had gone quiet.
    pub wait_ms: u64,
}

impl OpenRequest {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            session: DEFAULT_SESSION.to_string(),
            url: url.into(),
            wait_ms: 8_000,
        }
    }

    pub fn session(mut self, session: impl Into<String>) -> Self {
        self.session = session.into();
        self
    }

    pub fn wait_ms(mut self, ms: u64) -> Self {
        self.wait_ms = ms;
        self
    }
}

/// What the page looks like now. The text is the readable body, not HTML;
/// `elements` counts what a snapshot would offer the model as refs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSnapshot {
    pub url: String,
    pub title: String,
    pub text: String,
    pub elements: u32,
    /// PNG of the visible frame, when the runtime captured one.
    pub frame_png: Option<Vec<u8>>,
    pub control_plane: ControlPlane,
    /// True when the page had gone quiet (DOM + network) before the answer.
    pub settled: bool,
    pub elapsed_ms: u64,
}

/// Run a read-only script in an isolated world. `browser_eval` is off by
/// default in the tool surface; the trait still has the verb so the runtime is
/// testable and the site-skill path has one entry point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalRequest {
    pub session: String,
    pub script: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalOutcome {
    /// JSON-encoded result, truncated by the runtime to a bounded size.
    pub value: String,
    pub elapsed_ms: u64,
}

/// A click at a point in CSS pixels inside the page viewport.
#[derive(Debug, Clone, PartialEq)]
pub struct ClickRequest {
    pub session: String,
    pub x: f64,
    pub y: f64,
}

/// What an action did. `effect` is the runtime's honest verdict: `changed`,
/// `no_effect`, or `navigated` — never "probably worked".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActOutcome {
    pub effect: String,
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShotRequest {
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// What this device's WebView can actually do, measured at startup. The
/// Capabilities screen renders it; the core never assumes a domain exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityMatrix {
    pub cdp: bool,
    pub control_plane: ControlPlane,
    pub webview_version: String,
    /// CDP domains the probe confirmed, e.g. `Page`, `Input`, `Fetch`.
    pub domains: Vec<String>,
    pub notes: Vec<String>,
}

impl CapabilityMatrix {
    /// No runtime at all: the honest answer for the TUI and for a device
    /// whose WebView refused the socket.
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            cdp: false,
            control_plane: ControlPlane::InPage,
            webview_version: String::new(),
            domains: Vec::new(),
            notes: vec![reason.into()],
        }
    }
}

/// The engine seam. Implemented by the Android runtime (Kotlin, via UniFFI)
/// and by any future remote backend (an OpenHands/Playwright endpoint) without
/// touching a tool.
///
/// Contract: implementations are called from a tool worker thread, must be
/// `Send + Sync`, and must bound every operation. A call that exceeds its
/// deadline must cancel the underlying work before returning
/// [`BrowserError::Timeout`] — a click that lands after the core recorded a
/// failure is worse than a failed click.
pub trait BrowserHost: Send + Sync {
    fn open(&self, req: &OpenRequest) -> Result<PageSnapshot, BrowserError>;
    /// Look at the page that is already open, without navigating. This is the
    /// cheap verb: `browser_observe` uses it between actions, and a repeat
    /// observe must not reload the page (a reload can resubmit a form).
    fn observe(&self, session: &str) -> Result<PageSnapshot, BrowserError>;
    /// Drop the session's cookies, storage and open page. The runtime keeps
    /// its engine; the next `open` starts from a blank page.
    fn close(&self, session: &str) -> Result<(), BrowserError>;
    fn evaluate(&self, req: &EvalRequest) -> Result<EvalOutcome, BrowserError>;
    fn click(&self, req: &ClickRequest) -> Result<ActOutcome, BrowserError>;
    fn screenshot(&self, req: &ShotRequest) -> Result<Frame, BrowserError>;
    fn probe(&self) -> Result<CapabilityMatrix, BrowserError>;
}

/// Schemes a page may never navigate to from the sandbox. `http`/`https` are
/// the only navigable schemes; everything else is either a local file, an
/// app launch, or script execution.
const REFUSED_SCHEMES: &[&str] = &[
    "file", "content", "javascript", "data", "about", "blob", "intent", "android-app", "market",
    "tel", "sms", "mailto", "ftp",
];

/// Refuse a URL the sandbox must not open. Returns the reason for the refusal,
/// which becomes the receipt and the model's error.
///
/// This is the T6 control (docs/browser-sandbox/ARCHITECTURE.md §3): a page
/// must not be able to point the browser at the phone's own loopback, its
/// LAN, or a local file, because that turns the agent into an SSRF proxy.
pub fn check_navigable(url: &str) -> Result<(), BrowserError> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(BrowserError::Refused("the URL is empty".into()));
    }
    let Some((scheme, rest)) = split_scheme(trimmed) else {
        return Err(BrowserError::Refused(
            "the URL must start with http:// or https://".into(),
        ));
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        if REFUSED_SCHEMES.contains(&scheme.as_str()) {
            return Err(BrowserError::Refused(format!(
                "the {scheme}: scheme is not navigable in the sandbox"
            )));
        }
        return Err(BrowserError::Refused(format!(
            "unknown scheme {scheme}:; only http and https are allowed"
        )));
    }
    let authority = authority_of(rest);
    if authority.is_empty() {
        return Err(BrowserError::Refused("the URL has no host".into()));
    }
    let host = host_of(authority);
    if host.is_empty() {
        return Err(BrowserError::Refused("the URL has no host".into()));
    }
    if is_local_host(host) {
        return Err(BrowserError::Refused(format!(
            "{host} is a local or private address; the sandbox does not reach the phone's own network"
        )));
    }
    Ok(())
}

/// `scheme:` → (scheme, remainder). A URL with no scheme is not navigable.
fn split_scheme(url: &str) -> Option<(&str, &str)> {
    let idx = url.find(':')?;
    let scheme = &url[..idx];
    if scheme.is_empty() || !scheme.chars().next()?.is_ascii_alphabetic() {
        return None;
    }
    if !scheme
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    Some((scheme, &url[idx + 1..]))
}

/// The authority part of `//host[:port]/path`, or of `host/path` when the
/// scheme-specific slashes are missing.
fn authority_of(rest: &str) -> &str {
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    match rest.find(['/', '?', '#']) {
        Some(idx) => &rest[..idx],
        None => rest,
    }
}

/// Host from `user@host:port`, bracketed IPv6 included, without the brackets.
fn host_of(authority: &str) -> &str {
    let after_user = match authority.rfind('@') {
        Some(idx) => &authority[idx + 1..],
        None => authority,
    };
    if let Some(stripped) = after_user.strip_prefix('[') {
        return match stripped.find(']') {
            Some(end) => &stripped[..end],
            None => stripped,
        };
    }
    match after_user.rfind(':') {
        // A single colon separates the port; more than one is not a host:port.
        Some(idx) if !after_user[idx + 1..].contains(':') => &after_user[..idx],
        _ => after_user,
    }
}

/// True for loopback, link-local, private, CGNAT and local names.
pub fn is_local_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return true;
    }
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return true;
    }
    if let Some(ip) = parse_ipv4(&host) {
        return ipv4_is_private(ip);
    }
    if host.contains(':') {
        return ipv6_is_private(&host);
    }
    false
}

fn parse_ipv4(host: &str) -> Option<[u8; 4]> {
    let mut parts = host.split('.');
    let mut octets = [0u8; 4];
    for (i, part) in (&mut parts).enumerate() {
        if i >= 4 || part.is_empty() || part.len() > 3 {
            return None;
        }
        if !part.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        octets[i] = part.parse::<u16>().ok().filter(|v| *v <= 255)? as u8;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(octets)
}

fn ipv4_is_private([a, b, _, _]: [u8; 4]) -> bool {
    a == 0
        || a == 10
        || a == 127
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..=127).contains(&b))
}

fn ipv6_is_private(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "::1"
        || host == "::"
        || host.starts_with("fc")
        || host.starts_with("fd")
        || host.starts_with("fe8")
        || host.starts_with("fe9")
        || host.starts_with("fea")
        || host.starts_with("feb")
        || host.starts_with("::ffff:127.")
        || host.starts_with("::ffff:10.")
        || host.starts_with("::ffff:192.168.")
}

/// Words that mean "this click spends money, sends something, or destroys
/// something". Matched against the control's accessible name, lowercased.
const IRREVERSIBLE_WORDS: &[&str] = &[
    "buy", "purchase", "pay", "checkout", "order", "subscribe", "donate", "bid", "book",
    "reserve", "send", "submit", "confirm", "delete", "remove", "unsubscribe", "cancel",
    "transfer", "withdraw", "publish", "post", "share", "apply", "sign", "accept",
];

/// `role` is the accessibility role (`button`, `link`, `checkbox`, …).
///
/// Returns the reason to show the user, or `None` for an ordinary action.
/// Deterministic on purpose: this decides when the gate ignores a standing
/// site grant, so it must be testable and must not depend on a model.
pub fn classify_irreversible(role: &str, name: &str) -> Option<&'static str> {
    let role = role.trim().to_ascii_lowercase();
    let name = name.trim().to_ascii_lowercase();
    // Typing into a field is never irreversible by itself; clicking a control
    // that spends, sends or destroys is.
    if !matches!(role.as_str(), "button" | "link" | "menuitem" | "checkbox" | "radio") {
        return None;
    }
    if name.is_empty() {
        return None;
    }
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    for word in IRREVERSIBLE_WORDS {
        if words.iter().any(|w| w == word) {
            return Some(match *word {
                "buy" | "purchase" | "pay" | "checkout" | "order" | "bid" | "book"
                | "reserve" | "subscribe" | "donate" => "this action spends money",
                "delete" | "remove" | "unsubscribe" | "cancel" | "withdraw" => {
                    "this action destroys something"
                }
                _ => "this action sends or publishes something",
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_and_https_are_navigable() {
        assert!(check_navigable("https://example.com/a?b=1#c").is_ok());
        assert!(check_navigable("http://example.com").is_ok());
        assert!(check_navigable("HTTPS://Example.COM/Path").is_ok());
    }

    #[test]
    fn local_schemes_are_refused() {
        for url in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<h1>x</h1>",
            "intent://scan/#Intent;scheme=zxing;end",
            "content://com.android.contacts/contacts",
            "tel:10086",
            "about:blank",
        ] {
            let err = check_navigable(url).expect_err(url);
            assert_eq!(err.code(), "refused", "{url}");
        }
    }

    #[test]
    fn the_phones_own_network_is_refused() {
        for url in [
            "http://localhost:8080/admin",
            "http://127.0.0.1/",
            "http://10.0.2.2:9000/",
            "http://192.168.1.1/",
            "http://172.16.4.4/",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]/",
            "http://[fd00::1]/",
            "http://printer.local/",
            "http://0.0.0.0/",
        ] {
            assert!(check_navigable(url).is_err(), "{url} must be refused");
        }
        // Public addresses that merely look private stay navigable.
        assert!(check_navigable("http://172.32.0.1/").is_ok());
        assert!(check_navigable("http://8.8.8.8/").is_ok());
        assert!(check_navigable("http://notlocalhost.com/").is_ok());
    }

    #[test]
    fn a_url_without_a_scheme_or_host_is_refused() {
        assert!(check_navigable("").is_err());
        assert!(check_navigable("example.com").is_err());
        assert!(check_navigable("https://").is_err());
        assert!(check_navigable("1http://x").is_err());
    }

    #[test]
    fn ports_and_userinfo_do_not_confuse_the_host() {
        assert!(check_navigable("https://user:pass@example.com:8443/x").is_ok());
        assert!(check_navigable("http://user:pass@127.0.0.1:81/").is_err());
        assert!(check_navigable("https://example.com:443").is_ok());
    }

    #[test]
    fn spending_and_destroying_clicks_are_irreversible() {
        assert_eq!(
            classify_irreversible("button", "Place order"),
            Some("this action spends money")
        );
        assert_eq!(
            classify_irreversible("BUTTON", "  Delete account "),
            Some("this action destroys something")
        );
        assert_eq!(
            classify_irreversible("link", "Send message"),
            Some("this action sends or publishes something")
        );
        // Ordinary navigation and field entry are not irreversible.
        assert_eq!(classify_irreversible("link", "Read more"), None);
        assert_eq!(classify_irreversible("textbox", "Buy"), None);
        assert_eq!(classify_irreversible("button", ""), None);
        // A word inside a longer word is not a match.
        assert_eq!(classify_irreversible("button", "Buyer guide"), None);
        assert_eq!(classify_irreversible("button", "Ordering help"), None);
    }

    #[test]
    fn errors_carry_a_stable_code() {
        assert_eq!(BrowserError::Cancelled.code(), "cancelled");
        assert_eq!(
            BrowserError::Timeout {
                op: "open".into(),
                ms: 5
            }
            .code(),
            "browser_timeout"
        );
        assert_eq!(
            BrowserError::Unavailable("no webview".into()).to_string(),
            "browser unavailable: no webview"
        );
    }
}
