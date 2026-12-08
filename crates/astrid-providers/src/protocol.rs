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
    /// Hermes/Qwen function calling: the model writes
    /// `<tool_call>{"name": …, "arguments": {…}}</tool_call>` and may write
    /// several. Agent-tuned local models (Hammer, Qwen3) are trained on it.
    Hermes,
}

impl RungProtocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            RungProtocol::Native => "native",
            RungProtocol::Text => "text",
            RungProtocol::Hermes => "hermes",
        }
    }

    /// Parse a user-facing value ("native" | "text"); anything else is
    /// native (the OpenAI-compatible default).
    pub fn from_config_value(v: &str) -> Self {
        if v.eq_ignore_ascii_case("text") {
            RungProtocol::Text
        } else if v.eq_ignore_ascii_case("hermes") {
            RungProtocol::Hermes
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
            let start = trimmed.find('{')?;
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

/// Appended to the system prompt for HERMES rungs. The tool specs keep their
/// OpenAI shape; only the call format changes, because that is what the model
/// was trained to emit.
pub const HERMES_TOOL_PROTOCOL_PROMPT: &str = "\
\n# Tools
You have access to the following functions:
<tools>
{tools}
</tools>
If you choose to call a function ONLY reply in the following format with NO suffix:
<tool_call>
{\"name\": \"function_name\", \"arguments\": {\"argument\": \"value\"}}
</tool_call>
<IMPORTANT>
Reminder:
- Function calls MUST follow the specified format: an inner tool_call block
  nested within the tags shown above.
- Required parameters MUST be specified.
- Do not include any text before or after the tool_call block.
</IMPORTANT>";

/// The wire-request transform for HERMES rungs: native tool specs move into
/// the system prompt (the template the model expects), and `tools` is
/// cleared so the request body carries no OpenAI `tools` array.
pub fn hermes_protocol_request(req: &crate::chat::ChatRequest) -> crate::chat::ChatRequest {
    let mut out = req.clone();
    let tools = out
        .tools
        .iter()
        .map(|t| {
            serde_json::json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters_json_schema,
                }
            })
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    out.system = format!(
        "{}{}",
        out.system,
        HERMES_TOOL_PROTOCOL_PROMPT.replace("{tools}", &tools)
    );
    out.tools = Vec::new();
    out
}

/// Extract every hermes tool call from an assistant reply, in order.
/// Accepts `arguments` as an object or as a JSON string (both appear in the
/// wild), and tolerates a reply that never closes the block.
pub fn parse_hermes_tool_calls(content: &str) -> Vec<(String, String)> {
    const OPEN: &str = "<tool_call>";
    const CLOSE: &str = "</tool_call>";
    let mut calls = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find(OPEN) {
        let body = &rest[start + OPEN.len()..];
        let (block, next) = match body.find(CLOSE) {
            Some(end) => (&body[..end], &body[end + CLOSE.len()..]),
            None => (body, ""),
        };
        rest = next;
        if let Some(call) = hermes_call_from_json(block, false) {
            calls.push(call);
        }
    }
    if calls.is_empty() {
        // Hammer 2.1's template asks for a bare JSON list of calls
        // (`[{"name": …, "arguments": {…}}]`), and models that drift emit a
        // single untagged object instead. Accept both.
        if let Some(value) = json_object_in(content) {
            let items = match value {
                serde_json::Value::Array(items) => items,
                other => vec![other],
            };
            for item in items {
                if let Some(call) = hermes_call_from_value(item, true) {
                    calls.push(call);
                }
            }
        }
    }
    calls
}

/// One `{"name": …, "arguments": …}` object → `(name, arguments_json)`.
fn hermes_call_from_json(text: &str, require_args: bool) -> Option<(String, String)> {
    hermes_call_from_value(json_object_in(text)?, require_args)
}

/// The first JSON value in `text`: the whole thing, or the first balanced
/// `{…}` / `[…]` span (models fence and preamble their calls).
fn json_object_in(text: &str) -> Option<serde_json::Value> {
    let cleaned = text.replace("```json", "```");
    let trimmed = cleaned.trim();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return Some(v);
    }
    for (open, close) in [('{', '}'), ('[', ']')] {
        if let (Some(start), Some(end)) = (trimmed.find(open), trimmed.rfind(close)) {
            if end > start {
                if let Ok(v) = serde_json::from_str(&trimmed[start..=end]) {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn hermes_call_from_value(value: serde_json::Value, require_args: bool) -> Option<(String, String)> {
    let name = value.get("name")?.as_str()?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let args = value.get("arguments").or_else(|| value.get("parameters"));
    if require_args && args.is_none() {
        // Untagged JSON in prose often carries a "name" key that is not a
        // call; only an explicit arguments object makes it one.
        return None;
    }
    let args_json = match args.cloned() {
        Some(serde_json::Value::String(s)) => s,
        Some(other) => other.to_string(),
        None => "{}".to_string(),
    };
    Some((name, args_json))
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

    #[test]
    fn parses_hermes_blocks_in_order() {
        let reply = "I will look around.\n<tool_call>\n{\"name\": \"shell_run\", \
\"arguments\": {\"command\": \"ls -la\"}}\n</tool_call>";
        let calls = parse_hermes_tool_calls(reply);
        assert_eq!(calls.len(), 1, "one block, one call");
        assert_eq!(calls[0].0, "shell_run");
        assert!(calls[0].1.contains("ls -la"), "arguments keep their JSON: {}", calls[0].1);
    }

    #[test]
    fn parses_several_calls_and_a_string_arguments_field() {
        let reply = "<tool_call>{\"name\": \"a\", \"arguments\": \"{\\\"x\\\": 1}\"}</tool_call>\
<tool_call>{\"name\": \"b\", \"arguments\": {\"y\": 2}}</tool_call>";
        let calls = parse_hermes_tool_calls(reply);
        assert_eq!(calls.len(), 2, "both blocks parse");
        assert_eq!(calls[0].0, "a");
        assert_eq!(calls[0].1, "{\"x\": 1}", "a string payload passes through as JSON text");
        assert_eq!(calls[1].0, "b");
    }

    #[test]
    fn plain_prose_is_not_a_tool_call() {
        assert!(parse_hermes_tool_calls("The directory holds three files.").is_empty());
        assert!(parse_hermes_tool_calls("<tool_call>not json</tool_call>").is_empty());
        assert!(parse_hermes_tool_calls("<tool_call>{\"arguments\": {}}</tool_call>").is_empty(),
            "a call with no name is not a call");
    }

    #[test]
    fn hermes_request_moves_the_tools_into_the_system_prompt() {
        let mut req = crate::chat::ChatRequest {
            system: "You are Astrid.".into(),
            messages: vec![crate::chat::ChatMessage {
                role: crate::chat::Role::User,
                content: "list the folder".into(),
                tool_call_id: None,
                tool_calls: Vec::new(),
            }],
            tools: Vec::new(),
            temperature: 0.2,
            max_tokens: None,
        };
        req.tools = vec![crate::chat::ToolSpec {
            name: "shell_run".into(),
            description: "Run a shell command".into(),
            parameters_json_schema: serde_json::json!({"type": "object"}),
        }];
        let out = hermes_protocol_request(&req);
        assert!(out.tools.is_empty(), "no OpenAI tools array on a hermes rung");
        assert!(out.system.contains("<tools>"), "specs are in the prompt");
        assert!(out.system.contains("shell_run"), "the spec survives verbatim");
        assert!(out.system.contains("<tool_call>"), "the call format is taught");
        assert_eq!(out.messages.len(), req.messages.len(), "turns are untouched");
    }

    #[test]
    fn accepts_a_bare_call_object_without_the_tags() {
        // Hammer 2.1 fences the call object and never writes the tags.
        let reply = "```\n{\"name\": \"shell_run\", \"arguments\": {\"command\": \"ls\"}}\n```";
        let calls = parse_hermes_tool_calls(reply);
        assert_eq!(calls.len(), 1, "an untagged call object still counts");
        assert_eq!(calls[0].0, "shell_run");
        assert!(calls[0].1.contains("ls"));
    }

    #[test]
    fn untagged_json_without_arguments_is_not_a_call() {
        assert!(parse_hermes_tool_calls("{\"name\": \"Astrid\"}").is_empty(),
            "a name alone is data, not a call");
    }
}
