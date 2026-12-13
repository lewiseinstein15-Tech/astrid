//! Event persistence + fan-out: one pump consumes registry/session events,
//! appends every one to `.astrid/events.jsonl`, and broadcasts to surfaces.

use astrid_core::Event;
use std::io::Write;
use std::path::{Path, PathBuf};
use tokio::sync::{broadcast, mpsc};

/// #8: the audit log rotates instead of growing forever. A device's
/// sessions append thousands of lines; past 8 MiB the file is renamed to
/// `.1` (the previous `.1` is dropped) and a fresh one starts. One
/// predecessor is kept — the audit trail stays inspectable without the
/// disk cost of an unbounded log.
const ROTATE_AT_BYTES: u64 = 8 * 1024 * 1024;
/// Check the size only every N appends (a stat per event would tax the
/// hot path for nothing; the overshoot between checks is bounded).
const ROTATE_CHECK_EVERY: u64 = 128;

pub struct EventPump {
    pub tx: mpsc::Sender<Event>,
    /// 0.1.6.2: surfaces (the Android stream pump) subscribe AFTER start to
    /// get their own broadcast cursor without touching the audit receiver.
    pub btx: broadcast::Sender<Event>,
}

impl EventPump {
    /// Start the pump. Returns the pump handle and a broadcast receiver for
    /// surfaces. `session_started` is emitted before this returns so late
    /// subscribers still see it.
    pub fn start(event_log: PathBuf, session_started: Event) -> (Self, broadcast::Receiver<Event>) {
        let (tx, mut rx) = mpsc::channel::<Event>(512);
        let (btx, brx) = broadcast::channel::<Event>(1024);
        let _ = btx.send(session_started.clone());
        let btx_for_pump = btx.clone();
        tokio::spawn(async move {
            let btx = btx_for_pump;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&event_log)
                .ok();
            let mut since_check: u64 = 0;
            let _ = append_event(&mut file, &session_started);
            while let Some(ev) = rx.recv().await {
                let _ = btx.send(ev.clone());
                let _ = append_event(&mut file, &ev);
                // #8 rotation: stat the size only every N appends, then
                // rotate past the cap, keeping one predecessor.
                since_check += 1;
                if since_check >= ROTATE_CHECK_EVERY {
                    since_check = 0;
                    if file_size(&event_log) > ROTATE_AT_BYTES {
                        rotate(&event_log);
                        file = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&event_log)
                            .ok();
                    }
                }
            }
        });
        (Self { tx, btx }, brx)
    }
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Rename `events.jsonl` to `events.jsonl.1`, dropping the old `.1`. A
/// rename is atomic on POSIX; a reader holding the old fd keeps reading
/// the renamed file to its end.
fn rotate(path: &Path) {
    let _ = std::fs::rename(
        path,
        path.with_extension("jsonl.1"),
    );
    tracing::info!(
        log = %path.display(),
        cap_bytes = ROTATE_AT_BYTES,
        "event log rotated"
    );
}

fn append_event(file: &mut Option<std::fs::File>, ev: &Event) -> std::io::Result<()> {
    if let Some(f) = file {
        let mut line = serde_json::to_string(ev).unwrap_or_else(|_| {
            "{\"type\":\"serialize_error\"}".to_string()
        });
        line.push('\n');
        f.write_all(line.as_bytes())?;
        f.flush()?;
    }
    Ok(())
}

/// Headless transcript rendering (ask mode).
pub fn render_event(ev: &Event) -> String {
    match ev {
        Event::TurnStarted { input_preview, .. } => format!("you ▸ {input_preview}"),
        Event::NarrationLine { kind, text, .. } => {
            format!("astrid «{}» {text}", narration_kind(kind))
        }
        Event::MessageDelta { text, .. } => text.clone(),
        Event::ToolStarted { receipt } => format!(
            "▸ {} ({}) {}",
            receipt.tool,
            receipt.risk.as_str(),
            receipt.args_json
        ),
        Event::ToolCompleted { tool, result_preview, duration_ms, .. } => {
            format!("◂ {tool} ok {duration_ms}ms: {result_preview}")
        }
        Event::ToolFailed { tool, error, duration_ms, .. } => {
            format!("✗ {tool} failed {duration_ms}ms: {error}")
        }
        Event::ToolRefused { tool, reason, .. } => format!("⊘ {tool} refused: {reason}"),
        Event::ApprovalRequested { tool, details, .. } => {
            format!("? approval requested: {tool} — {details}")
        }
        Event::ApprovalResolved { approved, .. } => {
            format!("approval {}", if *approved { "granted" } else { "denied" })
        }
        Event::HookFired { event, script, decision } => {
            format!("hook {event} {script} → {decision}")
        }
        Event::TurnCompleted { outcome, provider, ladder_slid, model_calls, .. } => format!(
            "── turn completed: {} ({provider}, slid {ladder_slid}, {model_calls} model calls) ──",
            outcome_text(outcome)
        ),
        Event::SessionStarted { session_id, .. } => format!("session started: {session_id}"),
        Event::SessionEnded { .. } => "session ended".to_string(),
        Event::ThinkingDelta { .. } => String::new(),
    }
}

fn narration_kind(kind: &astrid_core::NarrationKind) -> &'static str {
    match kind {
        astrid_core::NarrationKind::Ack => "ack",
        astrid_core::NarrationKind::Finding => "finding",
        astrid_core::NarrationKind::Progress => "progress",
        astrid_core::NarrationKind::Decision => "decision",
        astrid_core::NarrationKind::Completion => "completion",
    }
}

pub fn outcome_text(o: &astrid_core::TurnOutcome) -> String {
    match o {
        astrid_core::TurnOutcome::Completed => "completed".into(),
        astrid_core::TurnOutcome::CompletedFastPath => "completed (fast path)".into(),
        astrid_core::TurnOutcome::Cancelled => "cancelled".into(),
        astrid_core::TurnOutcome::Failed(r) => format!("failed: {r}"),
        astrid_core::TurnOutcome::Unverified => "unverified".into(),
    }
}

/// True when a turn has reached its terminal event.
pub fn is_turn_end(ev: &Event) -> bool {
    matches!(ev, Event::TurnCompleted { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_replaces_the_predecessor_and_starts_fresh() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let log = dir.path().join("events.jsonl");
        // An old predecessor and a live log both exist.
        std::fs::write(dir.path().join("events.jsonl.1"), "old-rotated\n").unwrap();
        std::fs::write(&log, "one\ntwo\n").unwrap();
        rotate(&log);
        assert!(
            !log.exists(),
            "the live log is renamed away, a fresh one starts on next append"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("events.jsonl.1")).unwrap(),
            "one\ntwo\n",
            "the predecessor slot carries the rotated log"
        );
        // The next append creates the fresh file through the same code the
        // pump uses.
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .ok();
        assert!(append_event(&mut file, &Event::SessionEnded { session_id: "s".into() }).is_ok());
        assert!(log.exists());
    }

    #[test]
    fn rotating_without_a_predecessor_just_renames() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let log = dir.path().join("events.jsonl");
        std::fs::write(&log, "x\n").unwrap();
        rotate(&log);
        assert!(dir.path().join("events.jsonl.1").exists());
    }
}
