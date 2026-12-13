//! Typed configuration. Every key in `config.toml` is parsed into this struct;
//! unknown keys are reported as warnings at startup, never silently ignored.

use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Permission profile (docs/PROTOCOLS.md §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    /// Safe tools only.
    ReadOnly,
    /// Safe + medium run; high and external ask for approval.
    #[default]
    Auto,
    /// Everything runs; developer profile.
    Full,
}

impl Profile {
    pub fn as_str(&self) -> &'static str {
        match self {
            Profile::ReadOnly => "readonly",
            Profile::Auto => "auto",
            Profile::Full => "full",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    /// OpenAI-compatible base URL, e.g. `http://127.0.0.1:11434/v1`.
    pub base_url: Option<String>,
    /// Model id as the provider names it.
    pub model: Option<String>,
    /// Environment-variable NAME holding the key. Never the key itself.
    pub key_ref: Option<String>,
    /// Runtime-only key material (FFI/Android). NEVER serialized to disk and
    /// never accepted from `config.toml`; the ladder prefers this over
    /// `key_ref` when set. This is what lets the bridge hand the key to the
    /// provider directly instead of parking it in the process environment,
    /// where every child process could read it.
    #[serde(skip)]
    pub key: Option<String>,
    /// 0.1.6.2: tool protocol for this rung — "native" (default) or "text"
    /// for weak models that cannot emit OpenAI tool_calls. Empty/absent =
    /// native.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            base_url: None,
            model: None,
            key_ref: None,
            key: None,
            protocol: None,
        }
    }
}

impl std::fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("key_ref", &self.key_ref)
            .field("key", &self.key.as_ref().map(|_| "[REDACTED]"))
            .field("protocol", &self.protocol)
            .finish()
    }
}

/// Built-in keyless rung ids, in default try-order. Canonically defined here
/// (the config crate cannot depend on providers); astrid-providers::builtin
/// mirrors this list and its tests assert the two never drift apart.
pub const BUILTIN_LADDER: [&str; 4] = ["kilo-auto/free", "pollinations", "llm7", "ovhcloud"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProvidersConfig {
    /// Provider ids in try-order. The offline provider is implicit and last.
    pub ladder: Vec<String>,
    /// When true, only loopback endpoints are allowed (hermetic mode).
    pub local_only: bool,
    /// Per-provider settings keyed by provider id.
    pub providers: BTreeMap<String, ProviderConfig>,
    /// 0.1.6.2: a rung that has not produced its FIRST stream item within
    /// this many seconds is narrated as failed and the ladder slides. The
    /// 0.1.6.x phone stuck on `thinking` for up to REQUEST_TIMEOUT (300 s)
    /// per rung; this bounds every wait to something a user can see.
    #[serde(default = "default_first_token_timeout_secs", skip_serializing_if = "is_default_first_token_timeout_secs")]
    pub first_token_timeout_secs: u64,
    /// On-device rungs pay model load and CPU prefill before their first
    /// token, which a phone cannot do inside the network budget above. They
    /// get their own, longer bound instead of being slid past as "failed".
    #[serde(default = "default_local_first_token_secs", skip_serializing_if = "is_default_local_first_token_secs")]
    pub local_first_token_secs: u64,
    /// 0.2.5: on-device GGUF model (tiny, offline). Absent = disabled.
    pub local: LocalModelConfig,
}

/// On-device model settings. The app writes `model_path` and
/// `tokenizer_path` after downloading a catalog entry; the TUI can point them
/// at any GGUF + `tokenizer.json` pair. Everything runs in-process on the CPU.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LocalModelConfig {
    /// Catalog id of the installed model ("hammer2.1-1.5b", …). Decides the
    /// tool protocol: agent-tuned entries speak hermes, chat entries text.
    /// Absent for a hand-pointed GGUF (TUI), which defaults to text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokenizer_path: Option<PathBuf>,
    /// Context window; prompts longer than this are trimmed from the front.
    pub n_ctx: u32,
    /// Cap on generated tokens per reply.
    pub max_tokens: u32,
    pub temperature: f32,
}

fn default_local_n_ctx() -> u32 {
    4096
}

fn default_local_max_tokens() -> u32 {
    512
}

fn default_local_temperature() -> f32 {
    0.7
}

impl Default for LocalModelConfig {
    fn default() -> Self {
        Self {
            model_id: None,
            model_path: None,
            tokenizer_path: None,
            n_ctx: default_local_n_ctx(),
            max_tokens: default_local_max_tokens(),
            temperature: default_local_temperature(),
        }
    }
}

impl LocalModelConfig {
    /// Both files present and readable — the only state in which the rung is
    /// offered. A half-finished download must not shadow the network rungs.
    pub fn is_ready(&self) -> bool {
        matches!(
            (&self.model_path, &self.tokenizer_path),
            (Some(m), Some(t)) if m.is_file() && t.is_file()
        )
    }
}

fn default_first_token_timeout_secs() -> u64 {
    30
}

fn is_default_first_token_timeout_secs(v: &u64) -> bool {
    *v == 30
}

/// 180 s: a 1.5B Q4 model on a mid-range phone can spend tens of seconds
/// loading and prefilling before it emits anything.
fn default_local_first_token_secs() -> u64 {
    180
}

fn is_default_local_first_token_secs(v: &u64) -> bool {
    *v == 180
}

impl Default for ProvidersConfig {
    /// A fresh install gets the built-in keyless rungs first (proven
    /// endpoints — see astrid-providers/src/builtin.rs), the user's own
    /// providers after, and the offline agent is implicit and last.
    fn default() -> Self {
        Self {
            ladder: BUILTIN_LADDER
                .iter()
                .map(|id| id.to_string())
                .collect(),
            local_only: false,
            providers: BTreeMap::new(),
            first_token_timeout_secs: default_first_token_timeout_secs(),
            local_first_token_secs: default_local_first_token_secs(),
            local: LocalModelConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HooksConfig {
    pub enabled: bool,
    /// Default per-hook timeout.
    pub timeout_ms: u64,
}

impl Default for HooksConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            timeout_ms: 10_000,
        }
    }
}

/// TUI appearance. Themes live in `astrid-tui/src/theme.rs`; `/theme` switches
/// live (TUI-side), the config value is the startup default.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TuiConfig {
    /// One of: `midnight` (default), `nordic`, `ember`.
    pub theme: String,
}

impl Default for TuiConfig {
    fn default() -> Self {
        Self {
            theme: "midnight".to_string(),
        }
    }
}

/// One stdio MCP server to launch and wire at startup. The server speaks
/// JSON-RPC 2.0 over stdin/stdout (MCP `stdio` transport).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerConfig {
    /// Unique short id, used in tool names (`mcp_{server}_{tool}`).
    pub name: String,
    /// Executable to spawn.
    pub command: String,
    /// Argument vector for the executable.
    pub args: Vec<String>,
    /// Extra environment for the server process.
    pub env: BTreeMap<String, String>,
    /// Skip this server without spawning it.
    pub enabled: bool,
    /// Risk class override for this server's tools
    /// (`safe|medium|high|external`). Default `high`: external code is
    /// untrusted (MCP spec: clients SHOULD confirm sensitive operations).
    pub default_risk: Option<String>,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            command: String::new(),
            args: Vec::new(),
            env: BTreeMap::new(),
            enabled: true,
            default_risk: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    pub enabled: bool,
    pub servers: Vec<McpServerConfig>,
    /// Per-request timeout for tools/list and tools/call.
    pub timeout_ms: u64,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            servers: Vec::new(),
            timeout_ms: 15_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PluginsConfig {
    pub enabled: bool,
}

/// Which agent runtime drives a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AgentBackend {
    /// Astrid's built-in loop: ladder, roster, skills, MCP client, plugins.
    #[default]
    Native,
    /// An OpenHands agent server owns the loop, tools, skills, MCP and plugins.
    Openhands,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    pub backend: AgentBackend,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            backend: AgentBackend::Native,
        }
    }
}

/// Connection and agent settings for the OpenHands backend. Secrets are
/// referenced by ENV VAR NAME or a key file, never stored inline (same rule
/// as `key_ref`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenHandsConfig {
    /// Base URL of an OpenHands agent server, e.g. `http://127.0.0.1:3000`.
    pub base_url: String,
    /// Env var holding the agent-server session key (`X-Session-API-Key`).
    pub session_api_key_env: String,
    /// File holding the session key; used when the env var is unset or empty.
    /// Relative paths resolve against the data dir.
    pub session_api_key_file: Option<PathBuf>,
    /// Env var holding the LLM API key passed to the server.
    pub llm_api_key_env: String,
    /// File holding the LLM API key; used when the env var is unset or empty.
    /// Relative paths resolve against the data dir.
    pub llm_api_key_file: Option<PathBuf>,
    /// Optional OpenAI-compatible base URL for the LLM.
    pub llm_base_url: Option<String>,
    /// Model id, e.g. `openhands/deepseek-v4.1-flash`.
    pub model: String,
    /// Workspace the agent operates in; empty = the session's cwd.
    pub workspace: Option<PathBuf>,
    /// OpenHands tool class names.
    pub tools: Vec<String>,
    /// AgentSkills to load: each path is a `SKILL.md` or a directory holding one.
    pub skills: Vec<PathBuf>,
    /// Let the server load `~/.openhands/skills` automatically.
    pub load_user_skills: bool,
    /// MCP servers passed verbatim as `agent.mcp_config`.
    pub mcp_servers: serde_json::Value,
    /// Plugin sources (`github:owner/repo`, git URL, or local path).
    pub plugins: Vec<String>,
    /// `NeverConfirm`, `ConfirmRisky`, `AlwaysConfirm`, ...
    pub confirmation_policy: String,
    /// Hard cap for one turn (send → idle).
    pub timeout_secs: u64,
    /// Poll interval while a turn runs.
    pub poll_interval_ms: u64,
    /// Max agent iterations for the conversation.
    pub max_iterations: usize,
}

impl Default for OpenHandsConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:3000".to_string(),
            session_api_key_env: "OPENHANDS_SESSION_API_KEY".to_string(),
            session_api_key_file: None,
            llm_api_key_env: "LLM_API_KEY".to_string(),
            llm_api_key_file: None,
            llm_base_url: None,
            model: "gpt-5.5".to_string(),
            workspace: None,
            tools: vec![
                "TerminalTool".to_string(),
                "FileEditorTool".to_string(),
                "TaskTrackerTool".to_string(),
            ],
            skills: Vec::new(),
            load_user_skills: true,
            mcp_servers: serde_json::json!({}),
            plugins: Vec::new(),
            confirmation_policy: "NeverConfirm".to_string(),
            timeout_secs: 600,
            poll_interval_ms: 500,
            max_iterations: 100,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AstridConfig {
    /// Where Astrid keeps its state. Default `./.astrid`.
    pub data_dir: PathBuf,
    pub permissions: Profile,
    /// Hard bound on think→act steps per turn.
    pub max_turn_steps: usize,
    /// Prefix used in narration lines.
    pub agent_name: String,
    /// Which agent runtime drives turns.
    pub agent: AgentConfig,
    /// OpenHands backend settings (used when `agent.backend = "openhands"`).
    pub openhands: OpenHandsConfig,
    pub providers: ProvidersConfig,
    pub hooks: HooksConfig,
    pub tui: TuiConfig,
    pub mcp: McpConfig,
    pub plugins: PluginsConfig,
}

impl Default for AstridConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from(".astrid"),
            permissions: Profile::Auto,
            max_turn_steps: 8,
            agent_name: "Astrid".to_string(),
            agent: AgentConfig::default(),
            openhands: OpenHandsConfig::default(),
            providers: ProvidersConfig::default(),
            hooks: HooksConfig::default(),
            tui: TuiConfig::default(),
            mcp: McpConfig::default(),
            plugins: PluginsConfig::default(),
        }
    }
}

impl AstridConfig {
    /// Resolve the effective data dir: env `ASTRID_DATA_DIR` overrides config.
    pub fn effective_data_dir(&self) -> PathBuf {
        if let Ok(d) = std::env::var("ASTRID_DATA_DIR") {
            if !d.trim().is_empty() {
                return PathBuf::from(d);
            }
        }
        self.data_dir.clone()
    }

    /// Load config from `<data_dir>/config.toml`, creating a default file on
    /// first run. Returns warnings for unknown keys.
    pub fn load(data_dir: &Path) -> Result<(Self, Vec<String>)> {
        let path = data_dir.join("config.toml");
        if !path.exists() {
            let cfg = Self {
                data_dir: data_dir.to_path_buf(),
                ..Self::default()
            };
            let raw = toml::to_string_pretty(&cfg)
                .map_err(|e| Error::Config(format!("serialize default config: {e}")))?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, raw)?;
            return Ok((cfg, vec![]));
        }
        let raw = std::fs::read_to_string(&path)?;
        let value: toml::Value = toml::from_str(&raw)?;
        let mut warnings = Vec::new();
        if let Some(table) = value.as_table() {
            let known = ["data_dir", "permissions", "max_turn_steps", "agent_name", "agent", "openhands", "providers", "hooks", "tui", "mcp", "plugins"];
            for key in table.keys() {
                if !known.contains(&key.as_str()) {
                    warnings.push(format!("unknown config key `{key}` (ignored)"));
                }
            }
        }
        let mut cfg: Self = value.try_into()?;
        cfg.data_dir = data_dir.to_path_buf();
        // Key files are relative to the data dir so a config can travel with
        // the state (the Android app ships both in app-private storage).
        for path in [
            &mut cfg.openhands.session_api_key_file,
            &mut cfg.openhands.llm_api_key_file,
        ] {
            if let Some(file) = path {
                if file.is_relative() {
                    *file = data_dir.join(&*file);
                }
            }
        }
        Ok((cfg, warnings))
    }

    /// Write the config back to `<data_dir>/config.toml`. Runtime-only
    /// secrets (`ProviderConfig::key`) are skipped by serde, so saving never
    /// puts a key on disk.
    pub fn save(&self) -> Result<()> {
        let dir = if self.data_dir.as_os_str().is_empty() {
            PathBuf::from(".astrid")
        } else {
            self.data_dir.clone()
        };
        let path = dir.join("config.toml");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let raw = toml::to_string_pretty(self)
            .map_err(|e| Error::Config(format!("serialize config: {e}")))?;
        std::fs::write(&path, raw)?;
        Ok(())
    }

    /// Validate `key_ref` fields: an env-var NAME or empty — never an inline key.
    pub fn validate(&self) -> Result<()> {
        for (id, p) in &self.providers.providers {
            if let Some(kr) = &p.key_ref {
                if kr.is_empty() {
                    continue;
                }
                let is_env_name = {
                    let mut cs = kr.chars();
                    let first_ok = cs.next().map(|c| c.is_ascii_uppercase() || c == '_').unwrap_or(false);
                    first_ok && cs.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                };
                let looks_inline = kr.starts_with("sk-")
                    || kr.starts_with("ghp_")
                    || kr.starts_with("AIza")
                    || kr.contains(' ');
                if !is_env_name || looks_inline {
                    return Err(Error::Config(format!(
                        "provider `{id}`: key_ref must be an ENV VAR NAME (A-Z, 0-9, _), never an inline key"
                    )));
                }
            }
        }
        if self.agent.backend == AgentBackend::Openhands {
            if self.openhands.base_url.trim().is_empty() {
                return Err(Error::Config(
                    "agent.backend = \"openhands\" requires openhands.base_url".to_string(),
                ));
            }
            if self.openhands.model.trim().is_empty() {
                return Err(Error::Config(
                    "agent.backend = \"openhands\" requires openhands.model".to_string(),
                ));
            }
            for (field, value) in [
                ("session_api_key_env", &self.openhands.session_api_key_env),
                ("llm_api_key_env", &self.openhands.llm_api_key_env),
            ] {
                if value.trim().is_empty() {
                    // No source at all is legal: an agent server started
                    // without OH_SESSION_API_KEYS_0 needs no key.
                    continue;
                }
                let mut cs = value.chars();
                let first_ok = cs
                    .next()
                    .map(|c| c.is_ascii_uppercase() || c == '_')
                    .unwrap_or(false);
                let rest_ok =
                    cs.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                if !first_ok || !rest_ok {
                    return Err(Error::Config(format!(
                        "openhands.{field} must be an ENV VAR NAME, never an inline key"
                    )));
                }
            }
            for (field, file) in [
                (
                    "session_api_key_file",
                    &self.openhands.session_api_key_file,
                ),
                ("llm_api_key_file", &self.openhands.llm_api_key_file),
            ] {
                if let Some(path) = file {
                    if path.as_os_str().is_empty() {
                        return Err(Error::Config(format!(
                            "openhands.{field} must not be empty"
                        )));
                    }
                }
            }
            if !self.openhands.mcp_servers.is_object() {
                return Err(Error::Config(
                    "openhands.mcp_servers must be a table of server-name → config".to_string(),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_provider_key_is_never_serialized_or_printed() {
        let cfg = ProviderConfig {
            base_url: Some("http://127.0.0.1:1/v1".into()),
            key: Some("sk-secret".into()),
            ..ProviderConfig::default()
        };
        let toml = toml::to_string(&cfg).unwrap();
        assert!(!toml.contains("sk-secret"));
        let debug = format!("{cfg:?}");
        assert!(!debug.contains("sk-secret"));
        assert!(debug.contains("REDACTED"));

        // An inline key in config.toml is ignored, never accepted.
        let parsed: ProviderConfig = toml::from_str("key = 'sk-inline'").unwrap();
        assert!(parsed.key.is_none());
    }

    #[test]
    fn default_config_roundtrips() {
        let cfg = AstridConfig::default();
        let raw = toml::to_string_pretty(&cfg).unwrap();
        let back: AstridConfig = toml::from_str(&raw).unwrap();
        assert_eq!(back.agent_name, "Astrid");
        assert_eq!(back.permissions, Profile::Auto);
    }

    #[test]
    fn local_model_section_roundtrips() {
        let mut cfg = AstridConfig::default();
        cfg.providers.local.model_path = Some(PathBuf::from("/data/models/m.gguf"));
        cfg.providers.local.tokenizer_path = Some(PathBuf::from("/data/models/tokenizer.json"));
        let raw = toml::to_string_pretty(&cfg).unwrap();
        let back: AstridConfig = toml::from_str(&raw).unwrap();
        assert_eq!(back.providers.local, cfg.providers.local);

        // Defaults must serialize: TOML has no null, so an unset path has to
        // be absent or `save()` fails and the app cannot boot.
        let raw = toml::to_string_pretty(&AstridConfig::default()).unwrap();
        assert!(!raw.contains("model_path"));
        assert!(!raw.contains("tokenizer_path"));
    }

    #[test]
    fn key_files_resolve_against_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            r#"
[agent]
backend = "openhands"

[openhands]
base_url = "http://127.0.0.1:3000"
model = "test/model"
session_api_key_file = "secrets/session.key"
llm_api_key_file = "/abs/llm.key"
"#,
        )
        .unwrap();
        let (cfg, warnings) = AstridConfig::load(dir.path()).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(
            cfg.openhands.session_api_key_file.as_deref(),
            Some(dir.path().join("secrets/session.key").as_path())
        );
        assert_eq!(
            cfg.openhands.llm_api_key_file.as_deref(),
            Some(std::path::Path::new("/abs/llm.key"))
        );
        cfg.validate().unwrap();
    }

    #[test]
    fn save_roundtrips_and_never_writes_runtime_keys() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = AstridConfig::default();
        cfg.data_dir = dir.path().to_path_buf();
        cfg.providers.providers.insert(
            "groq".into(),
            ProviderConfig {
                key: Some("sk-secret".into()),
                ..ProviderConfig::default()
            },
        );
        cfg.openhands.session_api_key_file = Some(dir.path().join("secrets/session.key"));
        cfg.save().unwrap();

        let raw = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!raw.contains("sk-secret"));
        let (back, _) = AstridConfig::load(dir.path()).unwrap();
        assert_eq!(
            back.openhands.session_api_key_file,
            Some(dir.path().join("secrets/session.key"))
        );
    }

    #[test]
    fn key_ref_validation_rejects_inline_keys() {
        let mut cfg = AstridConfig::default();
        cfg.providers.providers.insert(
            "groq".into(),
            ProviderConfig {
                key_ref: Some("sk-inline-key-123".into()),
                ..Default::default()
            },
        );
        assert!(cfg.validate().is_err());

        cfg.providers.providers.get_mut("groq").unwrap().key_ref = Some("GROQ_API_KEY".into());
        assert!(cfg.validate().is_ok());
    }
}
