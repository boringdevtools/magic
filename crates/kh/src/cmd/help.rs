//! `kh help [noun…] [--agent]`. Owner: T0. `--agent`: one line per command, walked from the
//! clap tree, so every lane's verbs show up without editing this file.

use clap::CommandFactory;
use palette_kaihuman::error::KhError;

use crate::cli::Cli;
use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Compact list for agents: `kh <noun> <verb> <args>  # about`
    #[arg(long)]
    agent: bool,
    /// Limit to this noun (and verb)
    path: Vec<String>,
}

fn walk(cmd: &clap::Command, prefix: &str, out: &mut Vec<String>) {
    let subs: Vec<_> = cmd.get_subcommands().filter(|s| !s.is_hide_set()).collect();
    if subs.is_empty() {
        let args: Vec<String> = cmd
            .get_arguments()
            .filter(|a| !a.is_hide_set() && !a.is_global_set())
            .filter(|a| !matches!(a.get_id().as_str(), "help" | "version"))
            .map(|a| {
                let name = match (a.get_long(), a.get_value_names()) {
                    (Some(l), Some(v)) if a.get_num_args().is_some_and(|n| n.takes_values()) => {
                        format!("--{l} <{}>", v[0])
                    }
                    (Some(l), _) => format!("--{l}"),
                    (None, _) => format!("<{}>", a.get_id()),
                };
                if a.is_required_set() {
                    name
                } else {
                    format!("[{name}]")
                }
            })
            .collect();
        let about = cmd.get_about().map(|a| a.to_string()).unwrap_or_default();
        let line = [prefix.to_string(), args.join(" ")]
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        out.push(format!("{line}  # {about}"));
        return;
    }
    for s in subs {
        walk(s, &format!("{prefix} {}", s.get_name()), out);
    }
}

pub fn run(_cx: &Ctx, args: Args) -> Result<(), KhError> {
    let mut root = Cli::command();
    root.build();
    let mut cmd = &root;
    for p in &args.path {
        cmd = cmd
            .find_subcommand(p)
            .ok_or_else(|| KhError::Usage(format!("no such command: {p}")))?;
    }
    if !args.agent {
        let mut c = cmd.clone();
        let _ = c.print_long_help();
        return Ok(());
    }
    let prefix = std::iter::once("kh".to_string())
        .chain(args.path.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    let mut lines = Vec::new();
    walk(cmd, &prefix, &mut lines);
    for l in lines {
        println!("{l}");
    }
    Ok(())
}
