//! Per-rung tool protocol (0.1.6.2). Strong models answer with native
//! OpenAI `tool_calls`; weak or unproven free rungs get the TEXT protocol:
//! the system prompt teaches the model to end its reply with exactly one
//! JSON code block, and the core parses it and runs the tool. The ladder
//! picks the protocol per rung and logs which one served.

/// How a rung expresses tool calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RungProtocol {
    /// Native OpenAI `tool_calls` (proven: kilo-auto/free, both stream and
    /// non-stream — see docs/tool-calls-evidence.md).
    Native,
    /// Text protocol: the model writes one JSON block; the core parses it.
    /// (pollinations: native support unprovable today, quota-blocked.)
    Text,
}

impl RungProtocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            RungProtocol::Native => "native",
            RungProtocol::Text => "text",
        }
    }

    /// Parse a user-facing value ("native" | "text"); anything else is
    /// native (the OpenAI-compatible default).
    pub fn from_config_value(v: &str) -> Self {
        if v.eq_ignore_ascii_case("text") {
            RungProtocol::Text
        } else {
            RungProtocol::Native
        }
    }
}

/// Appended to the system prompt for TEXT-protocol rungs. Deliberately
/// short and imperative: weak models follow examples, not prose.
pub const TEXT_TOOL_PROTOCOL_PROMPT: &str = "\
\n## Tool use
You can run ONE shell command per reply. To run a command, end your reply
with exactly one JSON code block and NOTHING after it:
```json
{\"tool\": \"shell\", \"command\": \"ls\"}
```
The system executes it and shows you the output next. When you do not need
a command, reply in plain text with NO JSON block. Never write more than
one JSON block.";

/// The tool name the text protocol exposes.
pub const TEXT_PROTOCOL_TOOL: &str = "shell_run";

/// Extract the LAST text-protocol tool call from an assistant reply.
/// Accepts a fenced ```json block or a bare final object; only objects with
/// a "command" key (and an optional "tool" name, defaulting to `shell`)
/// count. Returns `(tool_name, arguments_json)`.
pub fn parse_text_tool_call(content: &str) -> Option<(String, String)> {
    // Last fenced block first (```json … ``` or ``` … ```).
    let mut candidate: Option<&str> = None;
    let lower = content;
    let mut search_from = 0;
    while let Some(open) = lower[search_from..].find("```") {
        let abs_open = search_from + open;
        let after_fence = &lower[abs_open + 3..];
        let body = after_fence.strip_prefix("json").unwrap_or(after_fence);
        let body = body.strip_prefix('\n').unwrap_or(body);
        if let Some(close_rel) = body.find("```") {
            candidate = Some(&body[..close_rel]);
            search_from = abs_open + 3 + after_fence.len() - body.len() + close_rel + 3;
        } else {
            // Unterminated fence: treat the rest as the block.
            candidate = Some(body);
            break;
        }
    }
    // Fall back to a bare trailing {...} object.
    let json_text = candidate.map(str::trim).map(str::to_string).or_else(|| {
        let trimmed = content.trim_end();
        if trimmed.ends_with('}') {
            let start = trimmed.rfind('{')?;
            Some(trimmed[start..].to_string())
        } else {
            None
        }
    })?;

    let value: serde_json::Value = serde_json::from_str(&json_text).ok()?;
    let command = value.get("command")?.as_str()?.to_string();
    if command.trim().is_empty() {
        return None;
    }
    let tool = value
        .get("tool")
        .and_then(|t| t.as_str())
        .unwrap_or(TEXT_PROTOCOL_TOOL)
        .to_string();
    // The executor receives exactly the same shape a native call would have
    // produced: {"command": "..."}.
    Some((
        tool,
        serde_json::json!({ "command": command }).to_string(),
    ))
}

/// The wire-request transform for TEXT rungs: native tools go away, the
/// system prompt gains the teaching block. Everything else is untouched.
pub fn text_protocol_request(req: &crate::chat::ChatRequest) -> crate::chat::ChatRequest {
    let mut out = req.clone();
    out.system = format!("{}{TEXT_TOOL_PROTOCOL_PROMPT}", out.system);
    out.tools = Vec::new();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_last_fenced_block() {
        // The model's own tool name passes through verbatim; the session's
        // alias table maps "shell" -> "shell_run" (models invent names).
        let reply = "I will list the files.\n```json\n{\"tool\": \"shell\", \"command\": \"ls -la\"}\n```\n";
        let (tool, args) = parse_text_tool_call(reply).expect("parses");
        assert_eq!(tool, "shell");
        let v: serde_json::Value = serde_json::from_str(&args).unwrap();
        assert_eq!(v["command"], "ls -la");
    }

    #[test]
    fn parses_a_bare_trailing_object() {
        let reply = "listing now {\"command\": \"ls\"}";
        let (tool, args) = parse_text_tool_call(reply).expect("parses");
        assert_eq!(tool, "shell_run");
        assert!(args.contains("ls"));
    }

    #[test]
    fn tool_defaults_to_shell_and_other_blocks_are_ignored() {
        let reply = "```json\n{\"answer\": 42}\n```\nthen ```json\n{\"command\":\"echo hi\"}\n```";
        let (tool, _) = parse_text_tool_call(reply).expect("last block wins");
        assert_eq!(tool, "shell_run");
        assert!(parse_text_tool_call("just prose, no block").is_none());
        assert!(parse_text_tool_call("```json\n{\"answer\": 42}\n```").is_none());
    }

    #[test]
    fn config_value_maps_to_protocols() {
        assert_eq!(RungProtocol::from_config_value("text"), RungProtocol::Text);
        assert_eq!(
            RungProtocol::from_config_value("native"),
            RungProtocol::Native
        );
        assert_eq!(
            RungProtocol::from_config_value("weird"),
            RungProtocol::Native
        );
    }
}
