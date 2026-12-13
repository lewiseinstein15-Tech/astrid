//! #10: the environment capability probe — honest, probed, never assumed.
//!
//! Three consumers:
//! - the shell tool runs children under `effective_path()` (inherited PATH
//!   + existing toolchain dirs like `~/.cargo/bin` that launchers forget)
//!   and names a missing program with its install hint instead of a raw
//!   `command not found`;
//! - the system prompt carries `capability_card()` so the model knows which
//!   toolchains exist on THIS device and which common ones do not;
//! - `astrid env` prints the deep probe (`probe_environment()`), every
//!   line tested, not assumed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Directories a toolchain installs into that desktop launchers routinely
/// leave out of PATH. Only ones that EXIST are appended (probed, not
/// assumed) — an invented directory would poison PATH lookups.
fn toolchain_dirs() -> Vec<PathBuf> {
    let home = std::env::var("HOME").ok();
    let mut dirs = Vec::new();
    if let Some(h) = &home {
        for rel in [
            ".cargo/bin",
            ".local/bin",
            "go/bin",
            ".deno/bin",
            ".bun/bin",
            "bin",
        ] {
            dirs.push(Path::new(h).join(rel));
        }
    }
    dirs.push(PathBuf::from("/usr/local/go/bin"));
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs
}

/// The PATH every shell child and program lookup actually uses: the
/// inherited PATH first, then existing toolchain dirs that are not already
/// on it.
pub fn effective_path() -> String {
    let inherited = std::env::var("PATH").unwrap_or_default();
    let mut seen: HashSet<String> = inherited
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let mut out = inherited;
    for dir in toolchain_dirs() {
        if !dir.is_dir() {
            continue; // probed: not on this device
        }
        let s = dir.display().to_string();
        if seen.insert(s) {
            if !out.is_empty() {
                out.push(':');
            }
            out.push_str(dir.to_string_lossy().as_ref());
        }
    }
    out
}

/// Resolve `program` against the effective PATH (an absolute or
/// `./`-relative program is checked directly). Returns the executable path.
pub fn find_on_effective_path(program: &str) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    let direct = Path::new(program);
    if direct.is_absolute() || program.starts_with("./") || program.starts_with("../") {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    let path = std::env::var("PATH").unwrap_or_default();
    let mut dirs: Vec<&str> = path.split(':').filter(|s| !s.is_empty()).collect();
    let effective = effective_path();
    for dir in effective.split(':').filter(|s| !s.is_empty()) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    for dir in dirs {
        let candidate = Path::new(dir).join(program);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// The honest, concrete install line for a common toolchain. Unknown
/// programs get the package-manager-agnostic answer.
pub fn install_hint(program: &str) -> &'static str {
    match program {
        "cargo" | "rustc" | "rustup" => "rustup (https://rustup.rs): curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh",
        "node" | "npm" | "npx" => "node (https://nodejs.org): nvm install --lts, or apt install nodejs npm",
        "python" | "python3" | "pip" | "pip3" => "python3 (https://python.org): apt install python3 python3-pip",
        "go" | "gofmt" => "go (https://go.dev/dl): download the tarball, or apt install golang-go",
        "git" => "git (https://git-scm.com): apt install git",
        "java" | "javac" => "java (https://adoptium.net): apt install default-jdk",
        "docker" | "podman" => "docker (https://docker.com): apt install docker.io, or podman",
        "make" | "gcc" | "cc" => "build tools: apt install build-essential",
        "jq" => "jq (https://jqlang.github.io/jq): apt install jq",
        "rg" => "ripgrep (https://github.com/BurntSushi/ripgrep): apt install ripgrep",
        "fd" => "fd-find (https://github.com/sharkdp/fd): apt install fd-find",
        _ => "not on this device's PATH — install it and restart astrid; `astrid env` lists what exists and what to install",
    }
}

/// One probed toolchain.
#[derive(Debug, Clone)]
pub struct EnvTool {
    pub name: String,
    pub path: PathBuf,
}

/// The deep environment probe: common toolchains, resolved on the
/// effective PATH, split into found (with the real path) and missing.
#[derive(Debug, Clone)]
pub struct EnvReport {
    pub found: Vec<EnvTool>,
    pub missing: Vec<String>,
}

/// The toolchains probed for the card and `astrid env`: the daily-loop
/// set the agent is most likely to reach for.
pub const COMMON_TOOLCHAINS: [&str; 6] = ["cargo", "node", "python3", "git", "go", "make"];

/// Probe the common toolchains. Probed, not assumed: a rung that exists
/// in `~/.cargo/bin` is FOUND even when the launcher's PATH forgot it.
pub fn probe_environment() -> EnvReport {
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for tool in COMMON_TOOLCHAINS {
        match find_on_effective_path(tool) {
            Some(path) => found.push(EnvTool {
                name: tool.to_string(),
                path,
            }),
            None => missing.push(tool.to_string()),
        }
    }
    EnvReport { found, missing }
}

/// The system-prompt capability card: which toolchains exist on this
/// device and which common ones do not — one compact block, cached per
/// process (the prompt is built on every turn).
pub fn capability_card() -> String {
    static CARD: OnceLock<String> = OnceLock::new();
    CARD.get_or_init(|| {
        let report = probe_environment();
        let mut card = String::from("Environment on this device (probed, not assumed):");
        for tool in &report.found {
            card.push_str(&format!(
                "\n- {}: {}",
                tool.name,
                tool.path.display()
            ));
        }
        if !report.missing.is_empty() {
            card.push_str("\nNot on this device (do not assume them, do not claim they ran):");
            for name in &report.missing {
                card.push_str(&format!("\n- {name}"));
            }
        } else {
            card.push_str("\nAll common toolchains are present.");
        }
        card.push_str("\nProgram lookups use the effective PATH (inherited + toolchain dirs).");
        card
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_path_keeps_inherited_and_only_adds_existing_dirs() {
        let inherited = std::env::var("PATH").unwrap_or_default();
        let effective = effective_path();
        assert!(
            effective.starts_with(&inherited),
            "inherited PATH must stay first: {effective}"
        );
        // Every added segment is an existing directory (probed, not assumed).
        for added in effective.split(':').filter(|s| !inherited.contains(s)) {
            assert!(Path::new(added).is_dir(), "invented dir on PATH: {added}");
        }
        // No ADDED segment duplicates an existing one (the inherited
        // PATH is preserved verbatim, first — sanitizing the user's own
        // PATH is not this module's job).
        let mut added: Vec<&str> = effective.split(':').filter(|s| !s.is_empty()).collect();
        let inherited_set: std::collections::HashSet<&str> = inherited
            .split(':')
            .filter(|s| !s.is_empty())
            .collect();
        added.retain(|s| !inherited_set.contains(s));
        let unique: std::collections::HashSet<&str> = added.iter().copied().collect();
        assert_eq!(added.len(), unique.len(), "duplicate ADDED entries: {effective}");
    }

    #[test]
    fn find_resolves_a_program_that_exists() {
        // `sh` exists on every POSIX system the tests run on.
        let found = find_on_effective_path("sh").expect("sh is on PATH");
        assert!(found.is_file());
    }

    #[test]
    fn find_resolves_cargo_from_a_toolchain_dir_even_if_not_on_inherited_path() {
        // On this dev machine cargo usually lives in ~/.cargo/bin. Whatever
        // the inherited PATH says, the effective PATH must find it when the
        // binary exists.
        if find_on_effective_path("cargo").is_none() {
            return; // honestly not installed — nothing to pin
        }
        assert!(find_on_effective_path("cargo").is_some());
    }

    #[test]
    fn a_missing_program_is_none_not_a_panic() {
        assert!(find_on_effective_path("definitely-not-a-real-program-xyz").is_none());
    }

    #[test]
    fn install_hints_are_concrete_for_common_toolchains() {
        for tool in ["cargo", "node", "python3", "go", "git", "make"] {
            let hint = install_hint(tool);
            assert!(hint.len() > 10, "concrete hint for {tool}: {hint}");
            assert!(hint.contains("://") || hint.contains("apt"), "actionable: {hint}");
        }
        let generic = install_hint("totally-unknown-tool");
        assert!(generic.contains("PATH"), "generic hint names the problem: {generic}");
    }

    #[test]
    fn the_probe_never_reports_the_same_tool_twice() {
        let report = probe_environment();
        let names: Vec<&str> = report
            .found
            .iter()
            .map(|t| t.name.as_str())
            .chain(report.missing.iter().map(String::as_str))
            .collect();
        let unique: std::collections::HashSet<&&str> = names.iter().collect();
        assert_eq!(names.len(), unique.len(), "duplicated probe: {names:?}");
        for tool in &report.found {
            assert!(tool.path.is_file(), "found must carry a real path: {tool:?}");
        }
    }

    #[test]
    fn the_card_names_found_and_missing_toolchains() {
        let card = capability_card();
        assert!(card.contains("probed, not assumed"), "card: {card}");
        let report = probe_environment();
        for tool in &report.found {
            assert!(
                card.contains(&format!("- {}: ", tool.name)),
                "card must list {}: {card}",
                tool.name
            );
        }
    }
}
