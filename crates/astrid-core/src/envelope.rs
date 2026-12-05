//! radar-Q normalized event envelope (docs/AGENTIC_OS_CAPABILITY_RADAR_MASTER.md §Q).
//!
//! The radar's recommended envelope has 15 fields and 14 channels; provider
//! adapters preserve raw events and normalize into this shape, the UI
//! subscribes to the stream rather than one provider's token format, and
//! "permission and redaction [are enforced] before persistence or display".
//! This module is that schema, mapped honestly onto the frozen 14-event
//! taxonomy: fields the taxonomy does not carry are `None`, never invented.
//! Multimodal channels (audio, transcript, media, source) exist because §Q
//! defines them; nothing emits them yet — the type is the scaffold, not a claim.

use crate::events::Event;
use crate::ids::{new_id, now_iso};
use serde::{Deserialize, Serialize};

/// The 14 radar channels (§Q: "Recommended channels").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Answer,
    Status,
    Activity,
    Narration,
    ReasoningSummary,
    Tool,
    Audio,
    Transcript,
    Media,
    Source,
    Usage,
    State,
    Error,
    Custom,
}

impl Channel {
    /// All channels, in §Q's order. The count is a frozen protocol fact.
    pub const ALL: [Channel; 14] = [
        Channel::Answer,
        Channel::Status,
        Channel::Activity,
        Channel::Narration,
        Channel::ReasoningSummary,
        Channel::Tool,
        Channel::Audio,
        Channel::Transcript,
        Channel::Media,
        Channel::Source,
        Channel::Usage,
        Channel::State,
        Channel::Error,
        Channel::Custom,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Channel::Answer => "answer",
            Channel::Status => "status",
            Channel::Activity => "activity",
            Channel::Narration => "narration",
            Channel::ReasoningSummary => "reasoning_summary",
            Channel::Tool => "tool",
            Channel::Audio => "audio",
            Channel::Transcript => "transcript",
            Channel::Media => "media",
            Channel::Source => "source",
            Channel::Usage => "usage",
            Channel::State => "state",
            Channel::Error => "error",
            Channel::Custom => "custom",
        }
    }
}

/// §Q `visibility`: "user_visible_or_private_metadata". Every taxonomy
/// receipt is user-visible (the UI renders them); private metadata is here
/// for surfaces that must persist without displaying.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    UserVisible,
    PrivateMetadata,
}

impl Visibility {
    pub fn as_str(&self) -> &'static str {
        match self {
            Visibility::UserVisible => "user_visible",
            Visibility::PrivateMetadata => "private_metadata",
        }
    }
}

/// The radar-Q envelope: exactly the 15 fields of §Q's JSON example.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RadarEnvelope {
    pub event_id: String,
    /// Assigned at persistence (1-based, the row id); 0 while in flight.
    pub sequence: u64,
    pub run_id: String,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub parent_agent_id: Option<String>,
    pub step_id: Option<String>,
    /// ISO-8601 (the `now_iso` format).
    pub timestamp: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub event_type: String,
    pub channel: Channel,
    pub visibility: Visibility,
    /// Redacted JSON (see [`redact_payload`]); redacted AGAIN at rest.
    pub payload: serde_json::Value,
    pub terminal: bool,
}

impl RadarEnvelope {
    /// Fold a frozen-taxonomy event into the radar-Q shape. Channel and
    /// event_type per the radar's stream lifecycle (§29: reasoning/thinking
    /// summaries on their own channel; tool calls on the tool channel; run
    /// completion on the state channel and terminal).
    pub fn from_taxonomy(event: &Event, run_id: &str) -> Self {
        use Event::*;
        let (event_type, channel, task_id, step_id, provider, terminal) = match event {
            SessionStarted { session_id, .. } => ("session.started", Channel::State, Some(session_id.clone()), None, None, false),
            SessionEnded { .. } => ("session.ended", Channel::State, None, None, None, true),
            TurnStarted { turn_id, .. } => ("turn.started", Channel::Activity, Some(turn_id.clone()), None, None, false),
            MessageDelta { turn_id, .. } => ("message.delta", Channel::Answer, Some(turn_id.clone()), None, None, false),
            ThinkingDelta { turn_id, .. } => ("thinking.delta", Channel::ReasoningSummary, Some(turn_id.clone()), None, None, false),
            NarrationLine { turn_id, .. } => ("narration.line", Channel::Narration, Some(turn_id.clone()), None, None, false),
            ToolStarted { receipt } => ("tool.started", Channel::Tool, None, Some(receipt.call_id.clone()), None, false),
            ToolCompleted { call_id, .. } => ("tool.completed", Channel::Tool, None, Some(call_id.clone()), None, false),
            ToolFailed { call_id, .. } => ("tool.failed", Channel::Tool, None, Some(call_id.clone()), None, false),
            ToolRefused { call_id, .. } => ("tool.refused", Channel::Tool, None, Some(call_id.clone()), None, false),
            ApprovalRequested { .. } => ("approval.requested", Channel::Tool, None, None, None, false),
            ApprovalResolved { .. } => ("approval.resolved", Channel::Tool, None, None, None, false),
            HookFired { .. } => ("hook.fired", Channel::Activity, None, None, None, false),
            TurnCompleted { turn_id, provider, .. } => {
                ("turn.completed", Channel::State, Some(turn_id.clone()), None, Some(provider.clone()), true)
            }
        };
        // The taxonomy already redacts receipts; the envelope payload is
        // redacted again here and once more at rest (store.append_envelope).
        let raw = serde_json::to_value(event).unwrap_or(serde_json::Value::Null);
        RadarEnvelope {
            event_id: new_id("evt"),
            sequence: 0,
            run_id: run_id.to_string(),
            task_id,
            agent_id: None,          // single agent; the field awaits A.2's future
            parent_agent_id: None,
            step_id,
            timestamp: now_iso(),
            provider,
            model: None,             // per-event model metadata does not exist yet
            event_type: event_type.to_string(),
            channel,
            visibility: Visibility::UserVisible,
            payload: redact_payload(&raw),
            terminal,
        }
    }

    /// Bridge-injected events (UI nav rows, scheduler rows, boot markers):
    /// they are not taxonomy receipts, so they ride the custom channel with
    /// the dotted kind as event_type.
    pub fn custom(event_type: &str, text: &str, run_id: &str) -> Self {
        RadarEnvelope {
            event_id: new_id("evt"),
            sequence: 0,
            run_id: run_id.to_string(),
            task_id: None,
            agent_id: None,
            parent_agent_id: None,
            step_id: None,
            timestamp: now_iso(),
            provider: None,
            model: None,
            event_type: event_type.to_string(),
            channel: Channel::Custom,
            visibility: Visibility::UserVisible,
            payload: redact_payload(&serde_json::json!({ "text": text })),
            terminal: false,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{\"event_type\":\"serialize_error\"}".into())
    }
}

/// PROTOCOLS §2 string rule for plain text: truncate at 200 chars with the
/// honest marker. (Key blanking is [`redact_payload`]'s job — plain text has
/// no keys to blank.)
pub fn redact_text(text: &str) -> String {
    if text.chars().count() > 200 {
        crate::events::truncate_marked(text)
    } else {
        text.to_string()
    }
}

/// PROTOCOLS §2 value rule: blank key-like fields, truncate long strings.
/// The same discipline as `events::redact_args` — one rule, everywhere.
pub fn redact_payload(payload: &serde_json::Value) -> serde_json::Value {
    crate::events::redact_args(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{Receipt, ReceiptStatus, Risk, TurnOutcome};
    use serde_json::json;

    #[test]
    fn the_envelope_has_all_fifteen_radar_q_fields() {
        let env = RadarEnvelope::custom("test.kind", "hello", "run_1");
        let raw = serde_json::to_value(&env).unwrap();
        for field in [
            "event_id", "sequence", "run_id", "task_id", "agent_id",
            "parent_agent_id", "step_id", "timestamp", "provider", "model",
            "event_type", "channel", "visibility", "payload", "terminal",
        ] {
            assert!(raw.get(field).is_some(), "missing radar-Q field: {field}");
        }
        assert_eq!(raw.as_object().unwrap().len(), 15, "exactly the 15 §Q fields");
    }

    #[test]
    fn all_fourteen_channels_exist_and_roundtrip() {
        assert_eq!(Channel::ALL.len(), 14, "§Q lists 14 channels");
        for c in Channel::ALL {
            assert_eq!(c.as_str().len() > 0, true);
            let json = serde_json::to_string(&c).unwrap();
            let back: Channel = serde_json::from_str(&json).unwrap();
            assert_eq!(back, c);
        }
    }

    #[test]
    fn from_taxonomy_maps_channels_steps_and_terminal() {
        let run = "run_test";
        let t = |e: Event| RadarEnvelope::from_taxonomy(&e, run);

        let done = t(Event::TurnCompleted {
            turn_id: "turn_1".into(),
            outcome: TurnOutcome::CompletedFastPath,
            provider: "offline".into(),
            ladder_slid: 0,
            model_calls: 0,
        });
        assert_eq!(done.channel, Channel::State);
        assert_eq!(done.event_type, "turn.completed");
        assert!(done.terminal, "turn completion is a terminal event");
        assert_eq!(done.provider.as_deref(), Some("offline"));
        assert_eq!(done.task_id.as_deref(), Some("turn_1"));
        assert_eq!(done.run_id, run);

        let refused = t(Event::ToolRefused {
            call_id: "call_9".into(),
            tool: "shell_run".into(),
            reason: "outside sandbox".into(),
        });
        assert_eq!(refused.channel, Channel::Tool);
        assert_eq!(refused.step_id.as_deref(), Some("call_9"), "call_id is the step id");
        assert!(!refused.terminal);

        let think = t(Event::ThinkingDelta { turn_id: "turn_2".into(), text: "hmm".into() });
        assert_eq!(think.channel, Channel::ReasoningSummary);
        assert_eq!(think.event_type, "thinking.delta");

        let answer = t(Event::MessageDelta { turn_id: "turn_2".into(), text: "hi".into() });
        assert_eq!(answer.channel, Channel::Answer);
    }

    #[test]
    fn payload_redaction_blanks_keys_and_truncates() {
        // Build a payload with a secret and a long string; redact at rest
        // uses the same function, so test it directly.
        let payload = json!({ "api_key": "sk-super-secret", "blob": "y".repeat(300) });
        let out = redact_payload(&payload);
        assert_eq!(out["api_key"], "[REDACTED]");
        assert!(out["blob"].as_str().unwrap().ends_with("[truncated 300 chars]"));
        assert!(!serde_json::to_string(&out).unwrap().contains("sk-super-secret"));
        // The pipeline redacts args BEFORE building the receipt (registry
        // dispatch); the envelope keeps that already-clean receipt intact,
        // then redacts again at rest — defense in depth.
        let receipt = Receipt {
            call_id: "call_1".into(),
            tool: "fs_write".into(),
            risk: Risk::Medium,
            args_json: redact_payload(&json!({"api_key": "sk-1"})).to_string(),
            started_at: now_iso(),
            duration_ms: 0,
            status: ReceiptStatus::Started,
        };
        let env = RadarEnvelope::from_taxonomy(&Event::ToolStarted { receipt }, "run_1");
        assert!(!env.payload.to_string().contains("sk-1"));
        assert_eq!(env.payload["receipt"]["args_json"], "{\"api_key\":\"[REDACTED]\"}");
        let _ = env; // silence unused when cfg(test) shuffles
    }

    #[test]
    fn redact_text_truncates_long_strings() {
        assert_eq!(redact_text("short"), "short");
        let long = "z".repeat(250);
        let out = redact_text(&long);
        assert!(out.ends_with("[truncated 250 chars]"));
        assert!(out.len() < 250);
    }

    #[test]
    fn redact_text_handles_multibyte_without_panicking() {
        let out = redact_text(&"漢".repeat(250));
        assert!(out.ends_with("[truncated 250 chars]"));
        assert_eq!(out.chars().filter(|c| *c == '漢').count(), 200);
    }

    #[test]
    fn envelope_json_roundtrips() {
        let env = RadarEnvelope::from_taxonomy(
            &Event::SessionEnded { session_id: "s1".into() },
            "run_1",
        );
        let json = env.to_json();
        let back: RadarEnvelope = serde_json::from_str(&json).unwrap();
        assert_eq!(back, env);
    }
}
