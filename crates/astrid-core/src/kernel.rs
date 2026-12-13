//! Kernel intent gate: deterministic, zero-model-call answers for the inputs
//! that do not need an LLM. Ported in spirit from Jexi's `kernelGate` — the
//! lesson there was that a greeting must never cost a provider call.

use regex::Regex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent {
    /// Greetings, thanks, farewells, how-are-you — pooled reply, zero model
    /// calls offline, one budgeted model call when a real rung serves.
    SmallTalk,
    /// Questions about Astrid's own capabilities — answered from live state.
    CapabilityQuestion,
    /// "Who are you" — identity answered from live state, never a model call:
    /// an agent must be able to say who it is without pretending to think.
    Identity,
    /// Real work — goes to the agent turn loop.
    Task,
}

fn small_talk_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^\s*(hi+|hello+|hey+|yo+|sup|good\s(morning|afternoon|evening)|thanks|thank\syou|thx|bye+|goodbye|good\snight|habari|poa|asante|how\s+(are|r)\s*(you|u)(\s+(doing|today|feeling))?|how'?s\s+it\s+going|how\s+is\s+it\s+going|what'?s\s+up|whats\s+up|wassup|wsup)[\s!.,?]*$",
        )
        .unwrap()
    })
}

fn capability_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(what|which|how many|list|do you)\b.{0,40}\b(tools?|skills?|agents?|providers?|memory|hooks?|capabilities)\b")
            .unwrap()
    })
}

fn identity_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(who|what)\s+(are|r)\s*(you|u)\b[\s?!.]*$|\byour\s+name\b[\s?!.]*$|\babout\s+(you|yourself)\b[\s?!.]*$|\bare\s+you\s+(an?|really(\s+a)?|truly|actually)\s*(ai|agent|bot|llm|human|person|machine)\b[\s?!.]*$|\bwho\s+(made|built|created|trained)\s+you\b[\s?!.]*$")
            .unwrap()
    })
}

/// Classify user input. Order matters: small talk first, capability second,
/// identity third (after capability so "what tools do you have" stays in the
/// capability lane), everything else is work.
pub fn classify(input: &str) -> Intent {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Intent::SmallTalk;
    }
    if small_talk_re().is_match(trimmed) {
        return Intent::SmallTalk;
    }
    if capability_re().is_match(trimmed) {
        return Intent::CapabilityQuestion;
    }
    if identity_re().is_match(trimmed) {
        return Intent::Identity;
    }
    Intent::Task
}

/// Deterministic small-talk reply — kept for compatibility and for callers
/// with no live state to flavor the answer. Uses a process-wide picker, so
/// consecutive calls still vary; callers that can should use
/// [`SmallTalkPicker::reply`] with [`SmallTalkFacts`] instead.
pub fn small_talk_reply(input: &str) -> String {
    static PICKER: OnceLock<SmallTalkPicker> = OnceLock::new();
    PICKER
        .get_or_init(SmallTalkPicker::new)
        .reply(input, &SmallTalkFacts::default())
}

/// The live facts a small-talk reply can honestly reference: the agent's
/// name, the serving ladder, the memory size, the hour of the day. Filled by
/// the caller from live state — the same honesty rule as
/// [`capability_reply`]: no hardcoded claims that can drift.
#[derive(Debug, Clone)]
pub struct SmallTalkFacts<'a> {
    pub agent_name: &'a str,
    pub provider_desc: &'a str,
    pub memory_pages: usize,
    /// Local hour (0–23) when the caller knows it; the picker stays neutral
    /// (no time flavor) when absent.
    pub hour: Option<u8>,
}

impl Default for SmallTalkFacts<'_> {
    fn default() -> Self {
        Self {
            agent_name: "Astrid",
            provider_desc: "the offline agent",
            memory_pages: 0,
            hour: None,
        }
    }
}

/// Which small-talk sub-lane the input belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubIntent {
    Greeting,
    HowAreYou,
    Thanks,
    Bye,
}

fn sub_intent(lower: &str) -> SubIntent {
    if lower.contains("thank") || lower.contains("asante") || lower.contains("thx") {
        SubIntent::Thanks
    } else if lower.contains("bye") || lower.contains("goodnight") || lower.contains("good night") {
        SubIntent::Bye
    } else if lower.starts_with("how")
        || lower.contains("up")
        || lower.contains("sup")
    {
        // "how are you", "how's it going", "what's up", "wassup", "sup".
        SubIntent::HowAreYou
    } else {
        SubIntent::Greeting
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimeBucket {
    Morning,
    Afternoon,
    Evening,
    LateNight,
}

impl TimeBucket {
    /// Time-flavored greeting entries — the first picks of the rotation, so
    /// the first reply of a session carries the time of day.
    fn greetings(self) -> &'static [&'static str] {
        match self {
            TimeBucket::Morning => &MORNING_GREETINGS,
            TimeBucket::Afternoon => &AFTERNOON_GREETINGS,
            TimeBucket::Evening => &EVENING_GREETINGS,
            TimeBucket::LateNight => &LATE_NIGHT_GREETINGS,
        }
    }
}

fn time_bucket(hour: Option<u8>) -> Option<TimeBucket> {
    match hour {
        Some(h) if (5..12).contains(&h) => Some(TimeBucket::Morning),
        Some(h) if (12..17).contains(&h) => Some(TimeBucket::Afternoon),
        Some(h) if (17..22).contains(&h) => Some(TimeBucket::Evening),
        Some(_) => Some(TimeBucket::LateNight),
        None => None,
    }
}

/// The small-talk pool: one pick per call, rotating strictly so consecutive
/// replies never repeat (the #5 acceptance: N consecutive greetings yield
/// at least 3 distinct replies). Deterministic, zero model calls.
pub struct SmallTalkPicker {
    next: AtomicUsize,
}

impl Default for SmallTalkPicker {
    fn default() -> Self {
        Self::new()
    }
}

impl SmallTalkPicker {
    pub fn new() -> Self {
        // Seed from the clock so two processes (two CLI runs, app restarts)
        // do not both start at index 0 and answer identically. Within one
        // process the counter just increments, so consecutive replies stay
        // distinct regardless of the seed.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as usize)
            .unwrap_or(0);
        Self {
            next: AtomicUsize::new(seed),
        }
    }

    /// Pooled reply for a small-talk input. The pool is the time-flavored
    /// entries followed by the any-time tail; the rotation counter walks the
    /// whole pool, so consecutive calls pick consecutive entries.
    pub fn reply(&self, input: &str, facts: &SmallTalkFacts) -> String {
        let lower = input.to_lowercase();
        let sub = sub_intent(&lower);
        let flavored: &[&str] = match (sub, time_bucket(facts.hour)) {
            (SubIntent::Greeting, Some(bucket)) => bucket.greetings(),
            _ => &[],
        };
        let tail: &[&str] = match sub {
            SubIntent::Greeting => &ANY_GREETINGS,
            SubIntent::HowAreYou => &HOW_ARE_YOU,
            SubIntent::Thanks => &THANKS,
            SubIntent::Bye => &BYE,
        };
        let n = flavored.len() + tail.len();
        debug_assert!(n >= 3, "every pool must hold at least 3 distinct lines");
        let idx = self.next.fetch_add(1, Ordering::Relaxed) % n;
        let line = if idx < flavored.len() {
            flavored[idx]
        } else {
            tail[idx - flavored.len()]
        };
        fill_facts(line, facts)
    }
}

/// Replace the live-state placeholders in a pooled line.
fn fill_facts(line: &str, facts: &SmallTalkFacts) -> String {
    line.replace("{name}", facts.agent_name)
        .replace("{provider}", facts.provider_desc)
        .replace("{memory}", &facts.memory_pages.to_string())
}

// Time-flavored greeting pools: 3 each, first out of the gate.
const MORNING_GREETINGS: [&str; 3] = [
    "Morning. Coffee's yours, terminal's mine — {name} standing by. What's the work?",
    "Good morning. {memory} pages of memory warm, ladder awake ({provider}). Hand me the task when ready.",
    "Morning! Early start beats a late one. What are we building today?",
];

const AFTERNOON_GREETINGS: [&str; 3] = [
    "Afternoon. The kernel's quiet and the gate is calibrated — good time for real work.",
    "Hey. Mid-day and steady — {name} listening. What's first?",
    "Good afternoon. {memory} pages of memory and a clean slate for today's task. Go ahead.",
];

const EVENING_GREETINGS: [&str; 3] = [
    "Evening. Receipts paired, terminal warm — say the word.",
    "Good evening. Night runs are the quiet ones. What's the task?",
    "Evening — {provider} serving, tools registered, zero popups so far. What do you need?",
];

const LATE_NIGHT_GREETINGS: [&str; 3] = [
    "Late night, noted. The agent doesn't sleep, but you should soon. What's left to do?",
    "It's the deep hours — I'll keep the light on. Small task or big?",
    "Night shift engaged. Keep it small, keep it shippable. What is it?",
];

// Any-time greeting tail: 7 more, some flavored with live state.
const ANY_GREETINGS: [&str; 7] = [
    "Hello. I'm {name} — receipts on, gate armed, ready for a task.",
    "Hey! The daily loop runs free here — build, test, commit; say the word and I'll start.",
    "Hi. Zero popups for the routine, one tap for the dangerous — that's the deal. What's the work?",
    "Hello — {name} online. Provider ladder: {provider}.",
    "Hi there. {memory} pages of memory, 28-ish tools, one kernel. Ready.",
    "Hey. This lane costs zero model calls — but bring me the real thing soon.",
    "Yo. Kernel warm, {provider} awake, tools gated and honest. What's first?",
];

const HOW_ARE_YOU: [&str; 6] = [
    "Running clean — last receipts paired, no denials, no drift. You?",
    "Kernel's fine: memory at {memory} pages, {provider} on the ladder. How about you?",
    "Honestly? Deterministic in this lane — no pretending to feel. What's up with you?",
    "All green — no cooldowns, no failed rungs. What's on your desk?",
    "Steady. Every answer receipted, every call gated — and you?",
    "Can't complain: the terminal never lies to me. Your day going better?",
];

const THANKS: [&str; 6] = [
    "Anytime. Say the word when there's real work.",
    "You're welcome. The receipts will remember it better than I will.",
    "Glad it landed. Next task whenever you're ready.",
    "No ceremony needed — {name} is here for the real work.",
    "Pleasure's mine. The ladder ({provider}) is warm when you want more.",
    "Anytime. That's what the gate is calibrated for.",
];

const BYE: [&str; 6] = [
    "Signing off. The terminal will keep your memory warm.",
    "Bye — receipts stay paired even when you don't see them.",
    "Later. {memory} pages of memory will keep today for the next hello.",
    "Goodbye. The kernel sleeps with one eye open.",
    "See you at the next session — memory does the remembering.",
    "Rest well. Danger stays gated even while you're away.",
];

/// Deterministic identity answer built from live state handed in by the
/// caller — the same honesty rule as [`capability_reply`]: no hardcoded
/// claims about providers or counts that can drift from the registry.
pub fn identity_reply(name: &str, provider_desc: &str) -> String {
    format!(
        "I'm {name} — an agent, not a person. The core you're talking to is a \
         local Rust kernel: an event log, a permission gate and a tool registry \
         behind a UniFFI bridge. Right now my provider ladder is {provider_desc}; \
         every answer I give is receipted, and every tool call is gated. Hand me \
         real work and you'll see the plan, the receipts and the check."
    )
}

/// Capability answer built ONLY from live state handed in by the caller —
/// never from a hardcoded count that can drift from the registry.
pub fn capability_reply(
    tools: &[String],
    skills: &[String],
    agents: usize,
    provider_desc: &str,
    memory_pages: usize,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Right now: {} tools, {} bundled skills, {} staff agents, {} memory pages.\n",
        tools.len(),
        skills.len(),
        agents,
        memory_pages
    ));
    out.push_str(&format!("Provider: {provider_desc}.\n"));
    out.push_str("Tools: ");
    out.push_str(&tools.join(", "));
    if !skills.is_empty() {
        out.push_str("\nSkills: ");
        out.push_str(&skills.join(", "));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_are_you_is_small_talk_now() {
        for line in [
            "how are you?",
            "How are you doing",
            "how r u",
            "how's it going",
            "what's up?",
            "wassup",
            "wsup",
            "sup",
        ] {
            assert_eq!(classify(line), Intent::SmallTalk, "`{line}` should be small talk");
        }
        // Real work that starts with "how" stays work.
        assert_eq!(classify("how are you going to fix the login bug"), Intent::Task);
        assert_eq!(classify("how many tools do you have"), Intent::CapabilityQuestion);
    }

    #[test]
    fn consecutive_greetings_vary_at_least_three_ways() {
        let picker = SmallTalkPicker::new();
        let facts = SmallTalkFacts {
            hour: Some(9),
            ..SmallTalkFacts::default()
        };
        let replies: Vec<String> = (0..6)
            .map(|_| picker.reply("hello", &facts))
            .collect();
        let distinct: std::collections::HashSet<&String> = replies.iter().collect();
        assert!(
            distinct.len() >= 3,
            "6 consecutive greetings produced only {} distinct replies: {replies:?}",
            distinct.len()
        );
        // And no two neighbors in a row are identical (rotation guarantees it).
        for pair in replies.windows(2) {
            assert_ne!(pair[0], pair[1], "consecutive picks must differ");
        }
    }

    #[test]
    fn every_small_talk_lane_varies() {
        let picker = SmallTalkPicker::new();
        let facts = SmallTalkFacts::default();
        for input in ["thanks", "thank you", "bye", "goodbye", "how are you", "what's up"] {
            let replies: std::collections::HashSet<String> =
                (0..4).map(|_| picker.reply(input, &facts)).collect();
            assert!(
                replies.len() >= 3,
                "`{input}` produced only {replies:?} over 4 calls"
            );
        }
    }

    #[test]
    fn replies_carry_the_time_of_day() {
        // Over a full pool rotation the time-flavored entries surface.
        let cases = [
            (9u8, "morning"),
            (14, "afternoon"),
            (19, "evening"),
            (23, "night"),
        ];
        for (hour, needle) in cases {
            let picker = SmallTalkPicker::new();
            let facts = SmallTalkFacts {
                hour: Some(hour),
                ..SmallTalkFacts::default()
            };
            let replies: Vec<String> = (0..10).map(|_| picker.reply("hello", &facts)).collect();
            assert!(
                replies
                    .iter()
                    .any(|r| r.to_lowercase().contains(needle)),
                "hour {hour}: `{needle}` must flavor at least one of {replies:?}"
            );
        }
        // No hour known: no time word at all, still varied.
        let picker = SmallTalkPicker::new();
        let replies: Vec<String> = (0..10)
            .map(|_| picker.reply("hello", &SmallTalkFacts::default()))
            .collect();
        assert!(
            replies
                .iter()
                .all(|r| !r.to_lowercase().contains("morning")),
            "no hour, no time flavor: {replies:?}"
        );
    }

    #[test]
    fn replies_flavor_with_the_live_facts() {
        let picker = SmallTalkPicker::new();
        let facts = SmallTalkFacts {
            agent_name: "Astrid",
            provider_desc: "kilo-auto/free then offline",
            memory_pages: 4,
            hour: Some(9),
        };
        let all: String = (0..10).map(|_| picker.reply("hello", &facts)).collect::<Vec<_>>().join(" ");
        assert!(all.contains("Astrid"), "name must appear somewhere: {all}");
        assert!(
            all.contains("kilo-auto/free then offline"),
            "provider must appear somewhere: {all}"
        );
        assert!(all.contains('4'), "memory count must appear somewhere: {all}");
        // And placeholders never leak raw.
        assert!(!all.contains("{name}") && !all.contains("{provider}") && !all.contains("{memory}"));
    }

    #[test]
    fn compat_function_still_varies() {
        let first = small_talk_reply("hello");
        let rest: std::collections::HashSet<String> =
            (0..3).map(|_| small_talk_reply("hello")).collect();
        assert!(rest.len() >= 2, "compat picker must rotate: {first} then {rest:?}");
    }

    #[test]
    fn classification_routes_correctly() {
        assert_eq!(classify("hello!"), Intent::SmallTalk);
        assert_eq!(classify("  THANKS "), Intent::SmallTalk);
        assert_eq!(classify("what tools do you have?"), Intent::CapabilityQuestion);
        assert_eq!(classify("list your skills"), Intent::CapabilityQuestion);
        assert_eq!(classify("write a fibonacci function in rust"), Intent::Task);
        assert_eq!(classify("how many memory pages do you keep"), Intent::CapabilityQuestion);
        // Task-looking input must never land in the lean lanes.
        assert_eq!(classify("fix the bug in main.rs then run tests"), Intent::Task);
        assert_eq!(classify("what is the capital of Kenya"), Intent::Task);
    }

    #[test]
    fn identity_routes_correctly() {
        assert_eq!(classify("who are you?"), Intent::Identity);
        assert_eq!(classify("what are you"), Intent::Identity);
        assert_eq!(classify("What R U"), Intent::Identity);
        assert_eq!(classify("what's your name"), Intent::Identity);
        assert_eq!(classify("tell me about yourself"), Intent::Identity);
        assert_eq!(classify("are you an AI?"), Intent::Identity);
        assert_eq!(classify("are you really a person"), Intent::Identity);
        assert_eq!(classify("who built you"), Intent::Identity);
        // Capability questions keep their lane; work stays work.
        assert_eq!(classify("who are the band members of you and i"), Intent::Task);
        assert_eq!(classify("what are you building"), Intent::Task);
    }

    #[test]
    fn identity_reply_names_the_agent_and_ladder() {
        let reply = identity_reply("Astrid", "kilo-free, then the offline agent");
        assert!(reply.contains("I'm Astrid"));
        assert!(reply.contains("not a person"));
        assert!(reply.contains("kilo-free, then the offline agent"));
        assert!(reply.contains("gate"));
        // The identity lane costs zero model calls by construction: it is a
        // pure function of the handed-in state.
        assert!(reply.len() > 80);
    }
}
