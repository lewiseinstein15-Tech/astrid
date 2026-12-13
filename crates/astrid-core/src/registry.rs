//! radar-K capability registry (docs/AGENTIC_OS_CAPABILITY_RADAR_MASTER.md §K).
//!
//! §K: every registered capability carries id/name/category/description,
//! implementation module and entrypoint, platform, permissions and risk,
//! local/offline behavior, tests, availability state, enabled/disabled state,
//! update timestamp… and "capability discovery should be dynamic, but
//! execution must be governed". Astrid's registry is the governed half: a
//! snapshot of what EXISTS, built by `build_registry()` with the TRUE
//! statuses of docs/audit.md. Fields the code cannot measure are left empty —
//! never invented (docs/audit.md rules). Synced into the store at boot; the
//! Android Capabilities screen renders it.

use crate::ids::now_iso;
use serde::{Deserialize, Serialize};

/// Status vocabulary — identical to docs/radar/decisions.md.
pub const STATUS_BUILT: &str = "built";
pub const STATUS_PARTIAL: &str = "partial";
pub const STATUS_MINIMAL: &str = "minimal";
pub const STATUS_ABSENT: &str = "absent";

/// One registry entry: the radar-K fields Astrid can fill truthfully.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CapabilityEntry {
    pub id: String,
    pub name: String,
    /// Radar taxonomy section, e.g. "A.8" (docs/radar/decisions.md).
    pub category: String,
    pub description: String,
    /// Implementation module (crate::path).
    pub module: String,
    /// The function/composable that makes it real ("-" when nothing does).
    pub entrypoint: String,
    /// "linux-tui", "android", or "both".
    pub platform: String,
    /// built | partial | minimal | absent.
    pub status: String,
    /// Risk classification under the ladder ("-" when not applicable).
    pub risk: String,
    /// Local/cloud/offline behavior ("-" when not applicable).
    pub offline: String,
    /// Executable tests proving the status (empty only for absent).
    pub tests: Vec<String>,
    /// Where the claim is audited ("docs/audit.md #N" or decisions §).
    pub evidence: String,
    pub enabled: bool,
    pub updated_at: String,
}

// A flat data-entry helper: 12 positional fields mirror the registry
// row exactly; a struct here would just restate the same 12 fields.
#[allow(clippy::too_many_arguments)]
fn entry(
    id: &str,
    name: &str,
    category: &str,
    description: &str,
    module: &str,
    entrypoint: &str,
    platform: &str,
    status: &str,
    risk: &str,
    offline: &str,
    tests: &[&str],
    evidence: &str,
) -> CapabilityEntry {
    CapabilityEntry {
        id: id.to_string(),
        name: name.to_string(),
        category: category.to_string(),
        description: description.to_string(),
        module: module.to_string(),
        entrypoint: entrypoint.to_string(),
        platform: platform.to_string(),
        status: status.to_string(),
        risk: risk.to_string(),
        offline: offline.to_string(),
        tests: tests.iter().map(|t| t.to_string()).collect(),
        evidence: evidence.to_string(),
        enabled: status != STATUS_ABSENT,
        updated_at: now_iso(),
    }
}

/// Build the registry: one entry per audited capability. Statuses come
/// verbatim from docs/audit.md; if the audit says partial, the registry says
/// partial. ABSENT entries are listed on purpose — the app reports its gaps.
pub fn build_registry() -> Vec<CapabilityEntry> {
    vec![
        entry("event-taxonomy", "Frozen 14-event receipt taxonomy", "A.10",
            "Every observable fact is one of 14 typed events; nothing ships that is not fired.",
            "astrid-core::events", "Event", "both", STATUS_BUILT, "-", "-",
            &["event_roundtrips_with_type_tag"], "docs/audit.md #1"),
        entry("receipt-redaction", "Receipt redaction (200-char + secret keys)", "A.19",
            "Strings truncated to 200 chars; key/token/secret/password/authorization fields blanked.",
            "astrid-core::events", "redact_args", "both", STATUS_BUILT, "-", "-",
            &["redaction_blanks_keys_and_truncates"], "docs/audit.md #2"),
        entry("radar-q-envelope", "Normalized radar-Q event envelope", "A.14",
            "The radar §Q 15-field envelope with all 14 channels; taxonomy events fold into it; redacted at rest.",
            "astrid-core::envelope", "RadarEnvelope::from_taxonomy", "both", STATUS_BUILT, "-", "-",
            &["the_envelope_has_all_fifteen_radar_q_fields", "from_taxonomy_maps_channels_steps_and_terminal"],
            "docs/audit.md #6 (Build 1)"),
        entry("radar-k-registry", "Capability registry (this snapshot)", "A.20",
            "radar-K registry with TRUE audit statuses; synced to the store at boot, rendered by the app.",
            "astrid-core::registry", "build_registry", "both", STATUS_BUILT, "-", "-",
            &["registry_statuses_are_true_to_the_vocabulary", "registry_ids_are_unique"],
            "docs/audit.md #6 (Build 1)"),
        entry("kernel-intent-gate", "Kernel intent gate", "A.12",
            "Greetings, identity and capability questions answer deterministically — zero model calls.",
            "astrid-core::kernel", "classify", "both", STATUS_BUILT, "-", "works offline",
            &["classification_routes_correctly"], "docs/audit.md #3"),
        entry("hook-contract", "Hook contract (9 events)", "A.10",
            "External scripts answer by exit code (0 allow / 2 block / other warn); spawn failure fails open.",
            "astrid-core::hooks", "run_hook", "both", STATUS_BUILT, "-", "-",
            &["exit_code_contract", "spawn_failure_fails_open"], "docs/audit.md #4"),
        entry("config-keyref", "Config with keyRef discipline", "A.19",
            "Keys live in environment variables; inline keys are rejected at load.",
            "astrid-core::config", "AstridConfig::validate", "both", STATUS_BUILT, "-", "-",
            &["key_ref_validation_rejects_inline_keys"], "docs/audit.md #5"),
        entry("memory-five-verb", "Five-verb memory protocol", "A.13",
            "Remember / Recall / Entity / Synthesize / Forget, versioned 1.0 with envelope errors.",
            "astrid-memory::protocol", "Verb", "both", STATUS_BUILT, "-", "local markdown store",
            &["protocol_version_is_frozen_at_1_0"], "docs/audit.md #7"),
        entry("memory-store", "Markdown memory store with tombstones", "A.13",
            "Pages under notes/entities/summaries; forget tombstones — content is never deleted; sha256 manifest.",
            "astrid-memory::store", "MemoryKernel", "both", STATUS_BUILT, "-", "local files",
            &["diff_reports_missing_changed_untracked"], "docs/audit.md #8"),
        entry("memory-search", "Hybrid memory retrieval", "A.13",
            "BM25-lite + recency + exact phrase fused with RRF; per-stage scores exposed.",
            "astrid-memory::search", "search_pages", "both", STATUS_BUILT, "-", "local",
            &["phrase_stage_is_case_insensitive_substring"], "docs/audit.md #9"),
        entry("workforce-roster", "Curated agent roster", "A.2",
            "12 agents across 5 divisions, bundled metadata with capability lookup; delegation, not parallel workers.",
            "astrid-workforce::roster", "Roster::bundled", "both", STATUS_PARTIAL, "-", "-",
            &["bundled_roster_shape_is_12_agents_5_divisions"], "docs/audit.md #11"),
        entry("skills-index", "Skills with progressive disclosure", "A.5",
            "8 bundled SKILL.md; project overrides by rank; list() metadata, body() on demand. No install/remove lifecycle.",
            "astrid-workforce::skills", "SkillIndex", "both", STATUS_PARTIAL, "-", "-",
            &["project_skills_override_bundled_and_invalid_is_skipped"], "docs/audit.md #12"),
        entry("provider-ladder", "Provider ladder with honest rungs", "A.15",
            "Config-ordered rungs, trailing offline rung, honest per-rung summary, hermetic set_ladder.",
            "astrid-providers::ladder", "ProviderLadder::chat_stream", "both", STATUS_BUILT, "-", "offline rung always last",
            &["builtin_rungs_lead_the_default_ladder_and_hermetic_mode_skips_them"], "docs/audit.md #13"),
        entry("timeout-slide", "First-token timeout slide", "A.15",
            "A hung rung slides to the next after first_token_timeout_secs (default 30 s).",
            "astrid-providers::ladder", "first_token_timeout", "both", STATUS_BUILT, "-", "-",
            &["first_token_timeout_slides_to_the_next_rung"], "docs/audit.md #14"),
        entry("sse-streaming", "SSE streaming with thinking", "B.26",
            "stream=true, data: pump, reasoning_content → Thinking, deltas → answer. Caveat: parses only delta.reasoning_content (audit #16).",
            "astrid-providers::openai", "OpenAICompatProvider::chat_stream", "both", STATUS_BUILT, "-", "-",
            &["sse_stream_emits_deltas_then_final_with_assembled_tool_calls"], "docs/audit.md #16"),
        entry("tool-call-reassembly", "Streamed tool-call reassembly", "A.8",
            "delta.tool_calls fragments re-assembled by index into complete calls.",
            "astrid-providers::openai", "chat_stream", "both", STATUS_BUILT, "-", "-",
            &["sse_stream_emits_deltas_then_final_with_assembled_tool_calls"], "docs/audit.md #17"),
        entry("text-tool-protocol", "Text tool protocol", "A.8",
            "Rungs without native tools get the teaching prompt; one fenced JSON command per reply.",
            "astrid-providers::protocol", "parse_text_tool_call", "both", STATUS_BUILT, "-", "-",
            &["text_protocol_rung_gets_the_teaching_prompt_and_no_native_tools"], "docs/audit.md #18"),
        entry("offline-agent", "Offline agent as a first-class rung", "A.25",
            "Exact-pattern planners + per-tool answer composer; receipts honestly labeled provider: offline.",
            "astrid-providers::offline", "OfflineProvider::chat", "both", STATUS_BUILT, "-", "fully offline",
            &["offline_describes_itself_as_local"], "docs/audit.md #19"),
        entry("builtin-tools", "15 builtin tools behind one registry", "A.8",
            "fs_read/write/edit/ls/grep, shell_run, mem_remember/recall/forget/dream, agent_delegate, capability_report, skills_list/load, web_fetch/search, github_repo/issues/comment.",
            "astrid-tools::builtin", "ToolRegistry::with_builtins", "both", STATUS_BUILT, "-", "web_* are the only egress",
            &["receipt_pairing_invariant_over_success_and_denial"], "docs/audit.md #21"),
        entry("dispatch-pipeline", "Eight-stage dispatch pipeline", "A.8",
            "unknown check → started receipt → RiskGuard → hooks → gate → approval → execute → terminal receipt.",
            "astrid-tools::registry", "ToolRegistry::dispatch", "both", STATUS_BUILT, "-", "-",
            &["pre_tool_use_hook_block_refuses_and_fires", "approval_ask_then_approve_runs_the_tool"], "docs/audit.md #22"),
        entry("permission-gate", "Risk ladder × permission profiles", "A.19",
            "ReadOnly/Auto/Full × Safe/Medium/High/External; deny by default; RiskGuard argument refinement wins.",
            "astrid-tools::gate", "PermissionGate::decision", "both", STATUS_BUILT, "-", "-",
            &["the_five_approval_patterns_ask_first"], "docs/audit.md #23"),
        entry("path-confinement", "Path confinement", "A.19",
            "resolve_within: canonicalize, refuse .. escape, resolve symlinks.",
            "astrid-tools::confinement", "resolve_within", "both", STATUS_BUILT, "-", "-",
            &["parent_escape_refused"], "docs/audit.md #25"),
        entry("plugins", "Manifest plugins", "A.7",
            "plugin.toml scan at session start; same pipeline and receipts. No signing, no marketplace, no hot reload.",
            "astrid-tools::plugin", "PluginTool::scan", "both", STATUS_PARTIAL, "-", "-",
            &["scan_picks_up_valid_manifests_and_reports_broken_ones"], "docs/audit.md #26"),
        entry("mcp-client", "MCP stdio client + adapters", "A.18",
            "JSON-RPC over stdio, handshake, tools/list, tools/call; adapters in the same pipeline (risk defaults High). The ONE protocol Astrid speaks; A2A/ACP/AG-UI/A2UI/UCP/AP2 are absent.",
            "astrid-mcp", "connect_and_adapt", "both", STATUS_PARTIAL, "-", "external servers are untrusted code",
            &["handshake_lists_and_calls"], "docs/audit.md #27-28"),
        entry("agent-turn-loop", "Single-agent turn loop", "A.1",
            "Bounded tool loop (max 8 steps) over the ladder; multi-agent execution is not built.",
            "astrid::session", "agent_turn", "both", STATUS_MINIMAL, "-", "-",
            &["native_tool_calls_run_and_complete"], "docs/audit.md #29"),
        entry("narration-engine", "Narration engine", "B.27",
            "Five narration kinds (Ack/Decision/Progress/Finding/Completion); word-paced reveal for non-SSE answers.",
            "astrid::session", "narrate", "both", STATUS_BUILT, "-", "-",
            &["approval_wait_is_visible_as_an_event"], "docs/audit.md #30"),
        entry("eval-doctor", "Honest eval + doctor", "A.20",
            "EvalCheck{AnswerRegex, FileContains, ToolUsed}; doctor live health report; net_selftest per rung.",
            "astrid::eval", "eval_main", "linux-tui", STATUS_BUILT, "-", "-",
            &["text_protocol_model_still_runs_ls_and_shows_output"], "docs/audit.md #31"),
        entry("approval-lock-free", "Lock-free approval surface", "A.19",
            "Approvals readable and answerable while the turn holds the core mutex; 120 s timeout denies instead of hanging.",
            "astrid-ffi", "Bridge::resolve_approval", "android", STATUS_BUILT, "-", "-",
            &["approval_reads_answer_while_the_turn_holds_the_core_mutex"], "docs/audit.md #33"),
        entry("shell-surface", "Direct shell surface + sandbox", "A.19",
            "shell_command classifies, asks, denies or runs inside agent-sandbox (30 s kill-on-timeout).",
            "astrid-ffi", "Bridge::shell_command", "android", STATUS_BUILT, "high risk, asks first", "-",
            &["the_shell_surface_asks_denies_runs_and_refuses_outside_paths"], "docs/audit.md #33"),
        entry("stream-ring", "Live stream ring + coalescing", "B.30",
            "Cap-800 ring, 1-based sequence, drop-oldest with truncation marker, ≤100 ms delta coalescing.",
            "astrid-ffi", "StreamRing::poll_json", "android", STATUS_BUILT, "-", "-",
            &["coalesce_push_accumulates_text_into_one_event", "drop_oldest_marks_truncation_for_late_pollers"], "docs/audit.md #34"),
        entry("audit-store", "Audit events store + envelope persistence", "A.10",
            "SQLite events table (WAL) fed by the taxonomy→dotted-kind mapping; radar-Q envelopes persisted redacted, replayable.",
            "astrid-ffi::store", "Store::append / append_envelope", "both", STATUS_BUILT, "-", "-",
            &["a_turns_audit_rows_are_visible_the_moment_send_returns"], "docs/audit.md #34"),
        entry("android-foreground-service", "Foreground turn service", "A.22",
            "specialUse foreground service (subtype declared), approval notifications, WorkManager task worker.",
            "ai.astrid.app.TurnService", "TurnService.onStartCommand", "android", STATUS_BUILT, "-", "-",
            &["manifestDeclaresSpecialUseServiceWithSubtype"], "docs/audit.md #35"),
        entry("android-diagnostics", "Diagnostics (crash / watchdog / exit info)", "A.20",
            "Crash files, 3 s-block watchdog thread dumps, ApplicationExitInfo read on start; report copyable in-app.",
            "ai.astrid.app.Diagnostics", "Diagnostics.install", "android", STATUS_BUILT, "-", "-",
            &["watchdogDumpCarriesAllThreadStacks"], "docs/audit.md #35"),
        entry("turn-stream-ui", "Live turn streaming UI", "B.34",
            "Ring events fold into one growing bubble: THINKING block, narration, tool cards, streamed answer, honest status line.",
            "ai.astrid.app.ui.TurnStream", "pollTurnStream", "android", STATUS_BUILT, "-", "-",
            &["statusLineShowsRungAndSecondsWhileWorking", "neverAnswersRungTimesOutAndTheNextRungServes"], "docs/audit.md #36"),
        entry("scheduling", "Interval scheduling", "A.11",
            "tasks(name, every_minutes) + WorkManager worker writing audit rows. No cron syntax, no timezone, no missed-run recovery.",
            "astrid-ffi::store", "Store::add_task", "both", STATUS_MINIMAL, "-", "-",
            &["schedulerTaskIsPersistedAndWorkerFiresIntoTheAuditLog"], "docs/audit.md #36 (A.11)"),
        entry("multimodal-understanding", "Multimodal understanding", "A.17",
            "Upload ingestion with sha256 dedupe and photo records only — no vision, audio, or generation.",
            "astrid-ffi::store", "Store::insert_upload", "android", STATUS_MINIMAL, "-", "-",
            &["sendMessageWithFilesIngestsLinksAndDedupes"], "docs/audit.md #36 (A.17)"),
        entry("computer-use", "Computer use / GUI automation", "A.16",
            "Not built — deliberate cut (docs/PORT-MAP.md Cut table). shell_run in a sandbox is the only environment action.",
            "-", "-", "both", STATUS_ABSENT, "-", "-",
            &[], "docs/radar/decisions.md §A.16"),
        entry("cross-device", "Cross-device and distributed agents", "A.24",
            "Not built — no discovery, no shared registry, no sync. Envelope run_id/agent_id fields are the future wire vocabulary.",
            "-", "-", "both", STATUS_ABSENT, "-", "-",
            &[], "docs/radar/decisions.md §A.24"),
        entry("self-improvement", "Self-improvement and adaptation", "A.21",
            "Not built — deliberate posture; the radar's own gating (sandbox + staged rollout + rollback) does not exist yet.",
            "-", "-", "both", STATUS_ABSENT, "-", "-",
            &[], "docs/radar/decisions.md §A.21"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The registry must never lie upward: statuses use the frozen vocabulary,
    /// and a "built" claim without a named test is not a built claim.
    #[test]
    fn registry_statuses_are_true_to_the_vocabulary() {
        const VOCAB: [&str; 4] = [STATUS_BUILT, STATUS_PARTIAL, STATUS_MINIMAL, STATUS_ABSENT];
        for e in build_registry() {
            assert!(VOCAB.contains(&e.status.as_str()), "{}: bad status {}", e.id, e.status);
            if e.status == STATUS_BUILT {
                assert!(!e.tests.is_empty(), "{}: built without tests", e.id);
                assert!(e.enabled, "{}: built but disabled", e.id);
            }
            if e.status == STATUS_ABSENT {
                assert!(!e.enabled, "{}: absent but enabled", e.id);
                assert!(e.entrypoint == "-", "{}: absent with an entrypoint", e.id);
            }
            assert!(e.evidence.starts_with("docs/"), "{}: evidence must point at docs/", e.id);
            assert!(e.category.starts_with("A.") || e.category.starts_with("B."),
                "{}: category must cite a radar section", e.id);
        }
    }

    #[test]
    fn registry_ids_are_unique() {
        let reg = build_registry();
        let mut ids: Vec<&str> = reg.iter().map(|e| e.id.as_str()).collect();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "duplicate registry ids");
        assert!(total >= 30, "the registry shrank? {total} entries");
    }

    #[test]
    fn registry_entries_carry_the_radar_k_fields() {
        for e in build_registry() {
            let raw = serde_json::to_value(&e).unwrap();
            for field in ["id", "name", "category", "description", "module", "entrypoint",
                          "platform", "status", "risk", "offline", "tests", "evidence",
                          "enabled", "updated_at"] {
                assert!(raw.get(field).is_some(), "{}: missing radar-K field {field}", e.id);
            }
        }
    }

    #[test]
    fn absent_rows_cover_the_honest_gaps() {
        let reg = build_registry();
        for expected in ["computer-use", "cross-device", "self-improvement"] {
            let e = reg.iter().find(|e| e.id == expected)
                .unwrap_or_else(|| panic!("{expected} missing from the registry"));
            assert_eq!(e.status, STATUS_ABSENT, "{expected} must be reported absent");
        }
    }
}
