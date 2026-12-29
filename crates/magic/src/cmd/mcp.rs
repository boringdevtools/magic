//! `magic mcp`: an MCP server on stdio with which the user's own agent changes the settings of cospace and magic and
//! works the desktop. An agent in cospace's sandbox has `cospace mcp` instead, which asks the user.

mod commands;
mod desktop;
mod find;
mod setup;
mod tools;

use std::io::{BufRead, Write};

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use serde_json::{Value as Json, json};

use tools::Tools;

/// Newest first. Later ones have no `initialize`; their clients fall back to these.
const PROTOCOLS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

#[derive(Parser)]
#[command(
    name = "magic mcp",
    about = "Let your own AI agent change the settings of cospace and magic and work the desktop",
    after_help = "Without a command it is an MCP server on stdin and stdout. `magic mcp setup` gives it to Claude Code; \
any other MCP client starts `magic mcp` itself. An agent without MCP uses `magic mcp tools` and `magic mcp call`.
Exit: 0 ok, 1 error, 2 usage."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Give the tools to Claude Code, in each of your Claude profiles
    Setup,
    /// Print the tools as JSON
    Tools,
    /// Use one tool and print its answer, such as: call settings '{"find":"blur"}'
    Call {
        tool: String,
        #[arg(default_value = "{}")]
        arguments: String,
    },
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = Cli::parse_from(std::iter::once("magic mcp".to_owned()).chain(args));
    if std::env::var_os("COSPACE_SOCKET").is_some() {
        bail!(
            "this agent has a screen of its own; its tools are `cospace mcp`, and the desktop stays with the user"
        );
    }
    match cli.command {
        None => serve(&mut Tools::from_env()?),
        Some(Cmd::Setup) => setup::run(),
        Some(Cmd::Tools) => {
            println!(
                "{:#}",
                json!({ "instructions": tools::INSTRUCTIONS, "tools": tools::list() })
            );
            Ok(())
        }
        Some(Cmd::Call { tool, arguments }) => {
            let arguments = serde_json::from_str(&arguments)
                .map_err(|e| anyhow::anyhow!("the arguments are no JSON: {e}"))?;
            match Tools::from_env()?.call(&tool, &arguments) {
                Ok(answer) => println!("{answer}"),
                Err(why) => bail!("{why}"),
            }
            Ok(())
        }
    }
}

fn serve(tools: &mut Tools) -> Result<()> {
    for line in std::io::stdin().lock().split(b'\n') {
        let line = line?;
        if line.trim_ascii().is_empty() {
            continue;
        }
        if let Some(answer) = message(tools, &line) {
            let mut out = std::io::stdout().lock();
            writeln!(out, "{answer}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// The answer to one line; none for a notification.
fn message(tools: &mut Tools, line: &[u8]) -> Option<Json> {
    let error = |id: &Json, code: i32, message: &str| {
        Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))
    };
    let Ok(message) = serde_json::from_slice::<Json>(line) else {
        return error(&Json::Null, -32700, "parse error");
    };
    if !message.is_object() {
        return error(&Json::Null, -32600, "one request per line");
    }
    let id = message.get("id")?;
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": PROTOCOLS
                .into_iter()
                .find(|v| params["protocolVersion"] == *v)
                .unwrap_or(PROTOCOLS[0]),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "magic", "version": env!("CARGO_PKG_VERSION") },
            "instructions": tools::INSTRUCTIONS,
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools::list() }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            if !tools::known(name) {
                return error(id, -32602, "unknown tool");
            }
            let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            let (text, wrong) = match tools.call(name, &arguments) {
                Ok(answer) => (answer.to_string(), false),
                Err(why) => (why, true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": wrong })
        }
        _ => return error(id, -32601, "method not found"),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}
