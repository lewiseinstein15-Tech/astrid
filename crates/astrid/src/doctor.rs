//! `astrid doctor`: live health of config, memory, tools, skills, workforce,
//! providers, hooks. Problems are printed with reasons and exit non-zero.

use anyhow::Result;

pub async fn run_doctor() -> Result<bool> {
    let data_dir = std::env::var("ASTRID_DATA_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from(".astrid"));
    let mut problems = Vec::new();

    println!("astrid doctor — data dir: {}", data_dir.display());

    // config
    match astrid_core::AstridConfig::load(&data_dir) {
        Ok((cfg, warnings)) => {
            for w in &warnings {
                println!("  warn   config: {w}");
            }
            if let Err(e) = cfg.validate() {
                problems.push(format!("config invalid: {e}"));
            } else {
                println!("  ok     config (profile {})", cfg.permissions.as_str());
            }

            // memory
            match astrid_memory::MemoryKernel::open(&data_dir.join("memory")) {
                Ok(mem) => {
                    match mem.verify() {
                        Ok(drift) if drift.is_empty() => {
                            println!("  ok     memory ({} pages)", mem.page_count())
                        }
                        Ok(drift) => {
                            for d in &drift {
                                println!("  warn   memory: {d}");
                            }
                        }
                        Err(e) => problems.push(format!("memory verify: {e}")),
                    }
                }
                Err(e) => problems.push(format!("memory open: {e}")),
            }

            let openhands_mode = cfg.agent.backend == astrid_core::AgentBackend::Openhands;

            // tools
            if openhands_mode {
                println!(
                    "  info   tools (managed by OpenHands: {})",
                    cfg.openhands.tools.join(", ")
                );
            } else {
                let registry = astrid_tools::ToolRegistry::with_builtins();
                println!("  ok     tools ({} builtin registered)", registry.names().len());
            }

            if openhands_mode {
                match astrid_openhands::OpenHandsClient::new(cfg.openhands.clone()) {
                    Ok(client) => match client.server_info().await {
                        Ok(info) => {
                            let title = info
                                .get("title")
                                .and_then(|v| v.as_str())
                                .unwrap_or("agent-server");
                            let version = info
                                .get("version")
                                .and_then(|v| v.as_str())
                                .unwrap_or("?");
                            println!(
                                "  ok     openhands ({title} v{version} @ {})",
                                cfg.openhands.base_url
                            );
                        }
                        Err(e) => problems.push(format!("openhands server: {e}")),
                    },
                    Err(e) => problems.push(format!("openhands: {e}")),
                }
                println!("  info   skills/mcp/plugins (managed by OpenHands)");
                for p in &cfg.openhands.skills {
                    let file = if p.is_dir() { p.join("SKILL.md") } else { p.clone() };
                    if file.is_file() {
                        println!("  ok     skill {}", file.display());
                    } else {
                        problems.push(format!("skill {}: missing SKILL.md", file.display()));
                    }
                }
            } else {
                // plugins
                let (plugins, plugin_problems) = astrid_tools::PluginTool::scan(&data_dir);
                if plugin_problems.is_empty() {
                    println!("  ok     plugins ({} loaded)", plugins.len());
                } else {
                    for p in &plugin_problems {
                        println!("  warn   plugins: {p}");
                    }
                }

                // mcp servers: real handshake against each configured server
                if !cfg.mcp.enabled || cfg.mcp.servers.is_empty() {
                    println!("  info   mcp (no servers configured)");
                } else {
                    for s in &cfg.mcp.servers {
                        if !s.enabled {
                            println!("  info   mcp {}: disabled", s.name);
                            continue;
                        }
                        match tokio::time::timeout(
                            std::time::Duration::from_millis(cfg.mcp.timeout_ms.min(5_000)),
                            astrid_mcp::connect_and_adapt(s, cfg.mcp.timeout_ms),
                        )
                        .await
                        {
                            Ok(Ok((_, adapters))) => {
                                println!("  ok     mcp {} ({} tools)", s.name, adapters.len())
                            }
                            Ok(Err(e)) => problems.push(format!("mcp {}: {e}", s.name)),
                            Err(_) => problems.push(format!("mcp {}: connect timed out", s.name)),
                        }
                    }
                }

                // skills + workforce
                match astrid_workforce::SkillIndex::load(Some(&data_dir.join("skills"))) {
                    Ok(s) => println!("  ok     skills ({} indexed)", s.list().len()),
                    Err(e) => problems.push(format!("skills: {e}")),
                }
                let roster = astrid_workforce::Roster::bundled();
                println!(
                    "  ok     workforce ({} agents, {} divisions)",
                    roster.agents().len(),
                    roster.divisions().len()
                );
            }

            // providers
            if openhands_mode {
                println!(
                    "  info   provider openhands @ {} ({})",
                    cfg.openhands.base_url, cfg.openhands.model
                );
            } else {
                let ladder = astrid_providers::ProviderLadder::from_config(&cfg.providers);
                for rung in ladder.rung_summary() {
                    println!("  info   provider {rung}");
                }
            }

            // hooks
            match astrid_core::HookRegistry::load(&data_dir) {
                Ok(h) if h.is_empty() => println!("  info   hooks (none registered)"),
                Ok(h) => println!("  ok     hooks ({} registered)", h.specs.len()),
                Err(e) => problems.push(format!("hooks: {e}")),
            }
        }
        Err(e) => problems.push(format!("config load: {e}")),
    }

    if problems.is_empty() {
        println!("\nall checks passed");
        Ok(true)
    } else {
        println!("\n{} problem(s):", problems.len());
        for p in &problems {
            println!("  - {p}");
        }
        Ok(false)
    }
}

/// `astrid env` (#10): the deep environment probe — exactly what the tool
/// execution path sees. Every line is probed, not assumed: the effective
/// PATH (inherited + toolchain dirs), each common toolchain with its real
/// version line, honest `unavailable` + why + the exact install command,
/// network egress, and the writable roots.
pub async fn run_env() -> Result<()> {
    println!("astrid env — the execution environment as the tools see it");
    let inherited = std::env::var("PATH").unwrap_or_default();
    let effective = astrid_tools::env::effective_path();
    println!("  PATH (inherited)  {inherited}");
    println!("  PATH (effective)  {effective}");

    println!("  toolchains (probed):");
    let report = astrid_tools::env::probe_environment();
    for tool in &report.found {
        let version = probe_version(&tool.path.display().to_string()).await;
        println!("    {:<8} ok       {} {}", tool.name, tool.path.display(), version);
    }
    for tool in &report.missing {
        println!(
            "    {:<8} unavailable — PATH searched above. Install: {}",
            tool,
            astrid_tools::env::install_hint(tool)
        );
    }

    // Network egress, probed honestly (never assumed from config).
    print!("  egress             ");
    match tokio::time::timeout(
        std::time::Duration::from_millis(2_000),
        tokio::net::TcpStream::connect("1.1.1.1:443"),
    )
    .await
    {
        Ok(Ok(_)) => println!("ok (1.1.1.1:443 reachable)"),
        Ok(Err(e)) => println!("blocked ({e})"),
        Err(_) => println!("blocked (timeout after 2s)"),
    }

    // Writable roots the tools actually use.
    let sandbox = std::env::current_dir()?.join(".astrid");
    let tmp = std::env::temp_dir();
    for (label, dir) in [("sandbox", sandbox.display().to_string()), ("tmp", tmp.display().to_string())] {
        println!("  writable {label:<12} {dir}");
    }
    println!(
        "  The system prompt carries the capability card: {}",
        astrid_tools::env::capability_card()
    );
    Ok(())
}

/// Run `<path> --version` with a bounded timeout; the first non-empty line
/// of stdout or stderr, or "version unknown" when the probe fails. Never
/// blocks the report.
async fn probe_version(path: &str) -> String {
    let out = tokio::time::timeout(
        std::time::Duration::from_millis(2_000),
        tokio::process::Command::new(path).arg("--version").output(),
    )
    .await;
    match out {
        Ok(Ok(o)) => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let stderr = String::from_utf8_lossy(&o.stderr);
            let line = stdout
                .lines()
                .chain(stderr.lines())
                .find(|l| !l.trim().is_empty());
            match line {
                Some(l) => format!("({})", l.trim().chars().take(80).collect::<String>()),
                None => "(version unknown)".to_string(),
            }
        }
        _ => "(version probe failed)".to_string(),
    }
}
