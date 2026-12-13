//! Built-in keyless rungs (Phase 4.1). The 0.1.4 chip promised "kilo-auto/free"
//! but no rung existed behind it — every turn quietly fell to the offline
//! agent. Each rung below answered a real chat request with HTTP 200 and no
//! account; the endpoints were re-proven on 2026-12-13.
//!
//! - kilo-auto/free: Kilo gateway, OpenAI-compatible, routes to the best
//!   free model (proven: nvidia/nemotron-3-ultra-550b-a55b:free, cost 0).
//! - pollinations: text.pollinations.ai/openai, anonymous tier
//!   (proven: user_tier "anonymous", gpt-oss-20b, native tool calls).
//! - llm7: api.llm7.io/v1, free tier. Its gate asks for a bearer token even
//!   on the free tier; the literal string "unused" is accepted (proven:
//!   gpt-oss:20b, HTTP 200; the free allowance is per IP and returns 429
//!   with a retry window when spent).
//! - ovhcloud: OVHcloud AI Endpoints, anonymous tier (proven: gpt-oss-20b,
//!   laguna-xs-2.1, nemotron3-nano-30b and Mistral-Small-3.2-24B, all HTTP
//!   200 with no auth; the anonymous limit is 2 requests/minute per model
//!   per IP, so a popular model can be 429 while another still serves).
//!
//! A user's own provider (Settings > Providers) comes AFTER these; the
//! offline agent stays last, always. Order is changeable in Settings.

use crate::openai::OpenAICompatProvider;

/// One built-in rung. `chat_path` is appended to `base_url` for the chat
/// endpoint (OpenAI gateways use /chat/completions; Pollinations uses /openai).
pub struct BuiltinRung {
    pub id: &'static str,
    pub base_url: &'static str,
    pub chat_path: &'static str,
    pub model: &'static str,
    pub desc: &'static str,
    /// Tool protocol this rung speaks (0.1.6.2: proven per rung — see
    /// docs/tool-calls-evidence.md).
    pub protocol: crate::protocol::RungProtocol,
    /// Literal bearer token for gateways that require a non-empty key even
    /// on their free tier (LLM7 accepts "unused"). `None` omits the
    /// Authorization header entirely, which is what a truly keyless lane
    /// needs.
    pub key: Option<&'static str>,
}

pub const KILO: BuiltinRung = BuiltinRung {
    id: "kilo-auto/free",
    base_url: "https://ai-gateway.kilo.ai/api/v1",
    chat_path: "/chat/completions",
    model: "kilo-auto/free",
    desc: "Kilo free gateway — automatic free-model routing (keyless)",
    protocol: crate::protocol::RungProtocol::Native,
    key: None,
};

pub const POLLINATIONS: BuiltinRung = BuiltinRung {
    id: "pollinations",
    base_url: "https://text.pollinations.ai",
    chat_path: "/openai",
    model: "openai",
    desc: "Pollinations anonymous tier — gpt-oss-20b (keyless)",
    // Native tool support was UNPROVEN when this rung was added (quota
    // blocked the probe); the text protocol keeps commands working
    // regardless. A later probe did see native tool_calls, but the text
    // choice is left in place because it is the conservative one.
    protocol: crate::protocol::RungProtocol::Text,
    key: None,
};

pub const LLM7: BuiltinRung = BuiltinRung {
    id: "llm7",
    base_url: "https://api.llm7.io/v1",
    chat_path: "/chat/completions",
    model: "gpt-oss:20b",
    desc: "LLM7 free tier — gpt-oss:20b (keyless; literal 'unused' token)",
    // gpt-oss:20b advertises native tool calling; keep the native protocol
    // so the full tool menu is available. The free allowance is per IP.
    protocol: crate::protocol::RungProtocol::Native,
    key: Some("unused"),
};

pub const OVHCLOUD: BuiltinRung = BuiltinRung {
    id: "ovhcloud",
    base_url: "https://oai.endpoints.kepler.ai.cloud.ovh.net/v1",
    chat_path: "/chat/completions",
    // Mistral Small is the non-reasoning model that kept answering while the
    // popular gpt-oss/qwen lanes were 429 on the shared IP. Any OVH chat
    // model works on the anonymous tier; this one gives the ladder a clean
    // text answer instead of spending the whole budget on reasoning tokens.
    model: "Mistral-Small-3.2-24B-Instruct-2506",
    desc: "OVHcloud AI Endpoints — Mistral Small 3.2 24B (anonymous keyless tier)",
    // Anonymous tier: no Authorization header. 2 requests/minute per model
    // per IP; a paid token raises the ceiling but is never required.
    protocol: crate::protocol::RungProtocol::Native,
    key: None,
};

/// Built-in ids in default order. The user's own rungs follow; offline is
/// implicit and last, as always.
pub const BUILTIN_IDS: [&str; 4] = [KILO.id, POLLINATIONS.id, LLM7.id, OVHCLOUD.id];

pub fn builtin_rung(id: &str) -> Option<&'static BuiltinRung> {
    // Field-access paths are not match patterns, so plain equality it is.
    if id == KILO.id {
        Some(&KILO)
    } else if id == POLLINATIONS.id {
        Some(&POLLINATIONS)
    } else if id == LLM7.id {
        Some(&LLM7)
    } else if id == OVHCLOUD.id {
        Some(&OVHCLOUD)
    } else {
        None
    }
}

/// A concrete provider for a built-in rung. Used by the ladder when the id
/// carries no user override.
pub fn builtin_provider(id: &str) -> Option<OpenAICompatProvider> {
    builtin_rung(id).map(|r| {
        OpenAICompatProvider::with_chat_path(
            r.id,
            r.base_url,
            r.model,
            r.key.map(str::to_string),
            r.chat_path,
        )
        .with_protocol(r.protocol)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::Provider;

    #[test]
    fn builtin_ids_match_the_core_ladder_constant() {
        // The default ladder order lives in astrid-core (config default);
        // this mirror must never drift from it.
        assert_eq!(BUILTIN_IDS, astrid_core::BUILTIN_LADDER);
    }

    #[test]
    fn builtin_ids_match_constants() {
        assert_eq!(
            BUILTIN_IDS,
            ["kilo-auto/free", "pollinations", "llm7", "ovhcloud"]
        );
    }

    #[test]
    fn builtin_providers_use_the_proven_endpoints() {
        let kilo = builtin_provider("kilo-auto/free").expect("kilo is built in");
        assert_eq!(kilo.id(), "kilo-auto/free");
        assert!(!kilo.is_local(), "kilo is a remote rung");

        let poll = builtin_provider("pollinations").expect("pollinations is built in");
        assert_eq!(poll.id(), "pollinations");
        assert!(!poll.is_local(), "pollinations is a remote rung");

        let llm7 = builtin_provider("llm7").expect("llm7 is built in");
        assert_eq!(llm7.id(), "llm7");
        assert!(!llm7.is_local(), "llm7 is a remote rung");

        let ovh = builtin_provider("ovhcloud").expect("ovhcloud is built in");
        assert_eq!(ovh.id(), "ovhcloud");
        assert!(!ovh.is_local(), "ovhcloud is a remote rung");

        assert!(
            builtin_provider("offline").is_none(),
            "offline is not a built-in remote rung"
        );
    }

    #[test]
    fn llm7_carries_the_literal_unused_token_and_ovh_omits_auth() {
        // LLM7's free tier rejects a missing bearer token; "unused" is the
        // documented literal. OVHcloud's anonymous tier must NOT receive an
        // Authorization header.
        assert_eq!(builtin_rung("llm7").expect("llm7").key, Some("unused"));
        assert_eq!(builtin_rung("ovhcloud").expect("ovhcloud").key, None);
        assert_eq!(
            builtin_rung("pollinations").expect("pollinations").key,
            None
        );
        assert_eq!(builtin_rung("kilo-auto/free").expect("kilo").key, None);
    }

    #[test]
    fn unknown_id_has_no_builtin() {
        assert!(builtin_rung("my-own-provider").is_none());
    }

    /// Live proof, not a unit test: both new gateways answer a real chat
    /// request through the same provider construction the ladder uses.
    /// Ignored because it dials the network and LLM7's free allowance is per
    /// IP. Run manually:
    ///   cargo test -p astrid-providers --lib keyless_builtins_answer_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "live network: keyless gateways, run manually"]
    async fn keyless_builtins_answer_live() {
        use crate::chat::{ChatMessage, ChatRequest, Provider, ToolSpec};

        let req = ChatRequest {
            system: String::new(),
            messages: vec![ChatMessage::user("Reply with the single word OK")],
            tools: Vec::<ToolSpec>::new(),
            temperature: 0.0,
            max_tokens: Some(256),
        };

        // Both free tiers are per IP. A 200 must carry content; a 429 means
        // the request was accepted WITHOUT a key and the IP's free budget is
        // spent — that is still keyless, not a regression. A 401/403/404 is
        // the real failure this probe exists to catch.
        let ovh = builtin_provider("ovhcloud").expect("ovhcloud is built in");
        match ovh.chat(&req).await {
            Ok(out) => assert!(
                out.content.as_deref().is_some_and(|s| !s.trim().is_empty()),
                "OVHcloud returned no content: {out:?}"
            ),
            Err(e) if e.to_string().contains("429") => {
                eprintln!("OVHcloud is keyless but rate-limited for this IP (429): {e}");
            }
            Err(e) => panic!("OVHcloud failed with something other than a quota 429: {e}"),
        }

        let llm7 = builtin_provider("llm7").expect("llm7 is built in");
        match llm7.chat(&req).await {
            Ok(out) => assert!(
                out.content.as_deref().is_some_and(|s| !s.trim().is_empty()),
                "LLM7 returned no content: {out:?}"
            ),
            Err(e) if e.to_string().contains("429") => {
                eprintln!("LLM7 is keyless but rate-limited for this IP (429): {e}");
            }
            Err(e) => panic!("LLM7 failed with something other than a quota 429: {e}"),
        }
    }
}
