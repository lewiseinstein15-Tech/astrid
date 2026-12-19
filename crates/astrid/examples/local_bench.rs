//! Times an on-device GGUF on this machine: load, first token, tokens/s, and
//! whether a tool-call prompt comes back parseable. Not shipped — the numbers
//! in the release notes come from here.
//!
//! cargo run -q --release --example local_bench -- <gguf> <tokenizer> [text|hermes]

use std::time::Instant;

use astrid_local_llm::{chat_template, chatml_prompt, render_chat, LocalEngine, TextGen, TurnRole};
use astrid_providers::{parse_hermes_tool_calls, parse_text_tool_call, HERMES_TOOL_PROTOCOL_PROMPT};

const TOOL_SPEC: &str = r#"[{"name":"shell_run","description":"Run a shell command","parameters":{"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}}]"#;

struct Case {
    label: &'static str,
    system: String,
    user: &'static str,
    wants_tool: bool,
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (Some(gguf), Some(tok)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: local_bench <gguf> <tokenizer.json> [text|hermes]");
        std::process::exit(2);
    };
    let hermes = args.get(3).map(|s| s == "hermes").unwrap_or(false);

    let template = chat_template(gguf.as_ref()).ok().flatten();
    if std::env::var("PRINT_TEMPLATE").is_ok() {
        println!(
            "template:\n{}",
            template.as_deref().unwrap_or("<none in metadata>")
        );
    }

    let load_start = Instant::now();
    let temp: f32 = std::env::var("TEMP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.2);
    let mut engine = LocalEngine::load(gguf.as_ref(), tok.as_ref(), 2048)?;
    let load_secs = load_start.elapsed().as_secs_f32();
    println!("load: {load_secs:.1} s");

    let base = "You are Astrid, a coding agent on a phone.";
    let tool_system = if template.is_some() {
        base.to_string()
    } else {
        format!(
            "{base}{}",
            HERMES_TOOL_PROTOCOL_PROMPT.replace("{tools}", TOOL_SPEC)
        )
    };
    let cases = [
        Case {
            label: "chat/one-line",
            system: base.to_string(),
            user: "What is the capital of France? One sentence.",
            wants_tool: false,
        },
        Case {
            label: "tool/list-files",
            system: tool_system.clone(),
            user: "List the files in the current directory.",
            wants_tool: true,
        },
        Case {
            label: "tool/explicit",
            system: tool_system.clone(),
            user: "Run the shell command: ls -la",
            wants_tool: true,
        },
        Case {
            label: "code/reverse",
            system: base.to_string(),
            user: "Write a Rust function that reverses a string.",
            wants_tool: false,
        },
        Case {
            label: "reason/wifi",
            system: base.to_string(),
            user: "My phone will not join my home Wi-Fi. Give the single most likely cause.",
            wants_tool: false,
        },
    ];

    println!(
        "\n{:<16} {:>8} {:>9} {:>8} {:>7}  tool-call",
        "case", "ttft", "tok/s", "out-tok", "secs"
    );
    for case in &cases {
        let turns = [
            (TurnRole::System, case.system.clone()),
            (TurnRole::User, case.user.to_string()),
        ];
        let tools: Vec<serde_json::Value> = if case.wants_tool {
            serde_json::from_str(TOOL_SPEC).unwrap_or_default()
        } else {
            Vec::new()
        };
        let prompt = match &template {
            Some(t) => render_chat(t, &turns, &tools, false)?,
            None => chatml_prompt(&case.system, &[(TurnRole::User, case.user.to_string())]),
        };
        if std::env::var("PRINT_PROMPT").is_ok() {
            println!("\n--- prompt for {} ---\n{}", case.label, prompt);
        }
        let start = Instant::now();
        let mut first: Option<f32> = None;
        let out = engine.generate_stream(&prompt, 192, temp, 42, &mut |_delta| {
            if first.is_none() {
                first = Some(start.elapsed().as_secs_f32());
            }
            true
        })?;
        let secs = start.elapsed().as_secs_f32();
        let toks = out.completion_tokens.max(1) as f32;
        let ttft = first.unwrap_or(secs);
        let verdict = if case.wants_tool {
            let hermes_calls = parse_hermes_tool_calls(&out.text);
            let text_call = parse_text_tool_call(&out.text);
            match (hermes_calls.first(), text_call) {
                (Some((name, args)), _) => format!("hermes {name}({})", &args[..args.len().min(48)]),
                (None, Some((name, _))) => format!("text-fallback {name}"),
                _ => "MISS".to_string(),
            }
        } else {
            String::new()
        };
        println!(
            "{:<16} {:>7.2}s {:>9.1} {:>8} {:>7.1}  {}",
            case.label,
            ttft,
            toks / secs,
            out.completion_tokens,
            secs,
            verdict
        );
        if case.wants_tool || case.label == "chat/one-line" {
            println!("    reply: {}", out.text.trim().replace('\n', " ").chars().take(160).collect::<String>());
        }
    }
    println!("\nprotocol: {}", if hermes { "hermes" } else { "text" });
    Ok(())
}
