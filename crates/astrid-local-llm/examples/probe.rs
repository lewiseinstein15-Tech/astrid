use astrid_local_llm::{chatml_prompt, LocalEngine, TextGen, TurnRole};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let gguf = std::env::args().nth(1).expect("gguf path");
    let tok = std::env::args().nth(2).expect("tokenizer path");
    let max_tokens: usize = std::env::args()
        .nth(3)
        .and_then(|t| t.parse().ok())
        .unwrap_or(320);
    let load_started = std::time::Instant::now();
    let mut engine = LocalEngine::load(std::path::Path::new(&gguf), std::path::Path::new(&tok), 4096)?;
    println!("model load: {:.1}s", load_started.elapsed().as_secs_f64());
    let system = "You are Astrid, a TUI-native agent operating system. Today is 2026-12-06. \
Working directory: /data/user/0/ai.astrid.app/files/core/agent-sandbox.
Behavior contract: use tools for anything that touches the machine; never claim a tool ran unless you called it; \
if you cannot complete the task, say exactly what stopped you.
Tools:
- shell — run a shell command in the sandbox
- read_file — read a file
- write_file — write a file
- memory — five-verb memory store

Skills available via skills_load: summarize, translate";
    for user in [
        "what can you do?",
        "explain what a monad is in two sentences",
        "list three ways to keep a cat entertained",
    ] {
        let prompt = chatml_prompt(system, &[(TurnRole::User, user.to_string())]);
        let gen_started = std::time::Instant::now();
        let out = engine.generate(&prompt, max_tokens, 0.7, 42)?;
        let secs = gen_started.elapsed().as_secs_f64();
        let tps = if secs > 0.0 { out.completion_tokens as f64 / secs } else { 0.0 };
        println!(
            "=== {user} ===\n{}\n--- end ({} tok, {:.2}s, {:.1} tok/s) ---\n",
            out.text, out.completion_tokens, secs, tps
        );
    }
    Ok(())
}
