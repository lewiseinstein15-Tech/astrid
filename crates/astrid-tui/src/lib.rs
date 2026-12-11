//! astrid-tui — the only surface. Themed ratatui transcript with receipt
//! cards, streaming deltas, approval flow, and a keyboard-driven input loop.

pub mod app;
pub mod theme;

pub use app::{run_app, TuiStatus};
// The approval plumbing lives in the core so the Android build can share it
// without linking ratatui.
pub use astrid_core::approvals::ApprovalBridge;
pub use theme::{by_name, Palette, THEMES};
