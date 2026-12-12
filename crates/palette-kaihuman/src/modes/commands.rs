//! Mode: commands (`x`).
//!
//! Owner: T4.6 (docs/plans/palette-3-plan.md). Port of the `>x` items of REF `actions.ts`
//! (`commandItems`, `commandChoices`) and of `commands.rs` (how a command is run), on the same
//! `*.commands.md` cache pattern as prompts.
//!
//! Every row lists the actions `copy`, `terminal`, `background`; Enter is `default` = copy (copy
//! first, so a quick second Enter copies rather than runs). A command with `{{name}}`
//! placeholders answers any of them with a `prompt` (one text step per name, action and item
//! echoed); the follow-up `action` carries `inputs` and fills the command.

use std::collections::HashMap;

use palette_core::proto::{Effect, Item, ItemAction, PromptStep, StepKind};

use crate::formats::commands::{CommandEntry, command_parameters, fill_command, parse_commands};
use crate::modes::prompts::{RepoFile, repo_files, subtitle};
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};

const MODE: &str = "commands";
const SUFFIX: &str = ".commands.md";
const CACHE_FILE: &str = "commands.json";

fn entries(files: &[RepoFile]) -> Vec<(&str, usize, CommandEntry)> {
    files
        .iter()
        .flat_map(|f| {
            parse_commands(&f.content)
                .into_iter()
                .enumerate()
                .map(|(i, e)| (f.path.as_str(), i, e))
        })
        .collect()
}

fn item(path: &str, index: usize, e: &CommandEntry) -> Item {
    let action = |id: &str, title: &str| ItemAction {
        id: id.into(),
        title: title.into(),
        key: None,
        ..ItemAction::default()
    };
    Item {
        subtitle: Some(subtitle(&e.tags, &e.command)),
        actions: vec![
            action("copy", "Copy"),
            action("terminal", "Run in terminal"),
            action("background", "Run in the background"),
        ],
        ..Item::new(item_id(MODE, &format!("{path}:{index}")), &e.title)
    }
}

fn steps(names: &[String]) -> Vec<PromptStep> {
    names
        .iter()
        .map(|n| PromptStep {
            name: n.clone(),
            label: n.clone(),
            kind: StepKind::Text,
            placeholder: None,
            value: None,
            choices: Vec::new(),
            word: None,
        })
        .collect()
}

/// `sh -c <command>`, as the host's runner expects (same as core's runner items).
fn argv(command: &str) -> Vec<String> {
    vec!["sh".into(), "-c".into(), command.into()]
}

struct Commands;

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Commands)
}

impl KMode for Commands {
    fn query(&self, cx: &Cx, req: &Req, _q: &Query) -> Result<(), String> {
        let files = repo_files(cx, cx.gh()?, SUFFIX, CACHE_FILE)?;
        if files.is_empty() {
            return Err("No .commands.md files in this repository yet".into());
        }
        let items = entries(&files)
            .iter()
            .map(|(path, i, e)| item(path, *i, e))
            .collect();
        req.items_full(
            items,
            false,
            false,
            Some("No commands in the .commands.md files yet".into()),
        );
        Ok(())
    }

    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        if !matches!(
            act.action.as_str(),
            "default" | "copy" | "terminal" | "background"
        ) {
            return Err(format!("unknown action {}", act.action));
        }
        let rest = act.item.as_deref().ok_or("no command chosen")?;
        let (path, index) = rest
            .rsplit_once(':')
            .and_then(|(p, i)| Some((p, i.parse::<usize>().ok()?)))
            .ok_or("unknown command")?;
        let files = repo_files(cx, cx.gh()?, SUFFIX, CACHE_FILE)?;
        let entry = files
            .iter()
            .filter(|f| f.path == path)
            .find_map(|f| parse_commands(&f.content).into_iter().nth(index))
            .ok_or("That command is gone")?;

        let names = command_parameters(&entry.command);
        if names.iter().any(|n| !act.inputs.contains_key(n)) {
            req.prompt(
                &entry.title,
                &act.action,
                Some(item_id(MODE, rest)),
                steps(&names),
            );
            return Ok(());
        }
        let values: HashMap<String, String> = act
            .inputs
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let command = fill_command(&entry.command, &values);
        match act.action.as_str() {
            "terminal" => {
                cx.effect(Effect::RunTerminal {
                    argv: argv(&command),
                });
                req.done(Some("Running in the terminal".into()));
            }
            "background" => {
                cx.effect(Effect::RunBackground {
                    argv: argv(&command),
                    notify: true,
                });
                req.done(Some("Running: a notification says how it ended".into()));
            }
            _ => {
                cx.effect(Effect::Copy {
                    text: command,
                    keep: false,
                    secret: false,
                });
                req.done(Some("Copied".into()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "## List a folder #files\n```sh\nls -la {{folder}}\n```\n\n## Wi-Fi on\nnmcli radio wifi on";

    fn list() -> Vec<Item> {
        let files = vec![RepoFile {
            path: "ops.commands.md".into(),
            content: FILE.into(),
        }];
        entries(&files)
            .iter()
            .map(|(p, i, e)| item(p, *i, e))
            .collect()
    }

    // REF actions.test.ts `commandsMode`
    #[test]
    fn lists_each_command_with_its_tags_and_first_line() {
        let items = list();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "commands:ops.commands.md:0");
        assert_eq!(items[0].title, "List a folder");
        assert_eq!(
            items[0].subtitle.as_deref(),
            Some("#files ls -la {{folder}}")
        );
        assert_eq!(items[1].title, "Wi-Fi on");
        assert_eq!(items[1].subtitle.as_deref(), Some("nmcli radio wifi on"));
    }

    #[test]
    fn offers_copy_first_then_the_two_runners() {
        let l = list();
        let titles: Vec<&str> = l[0].actions.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["Copy", "Run in terminal", "Run in the background"]);
        let ids: Vec<&str> = l[0].actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["copy", "terminal", "background"]);
        assert!(!l[0].host_enter(), "Enter must come back to the plugin");
    }

    #[test]
    fn one_text_step_per_parameter_in_first_use_order() {
        let names = command_parameters("scp {{src}} {{host}}:{{src}}");
        let s = steps(&names);
        assert_eq!(
            s.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["src", "host"]
        );
        assert!(s.iter().all(|s| s.kind == StepKind::Text));
        assert!(steps(&command_parameters("nmcli radio wifi on")).is_empty());
    }

    #[test]
    fn runs_through_sh_c() {
        assert_eq!(argv("ls -la /tmp"), ["sh", "-c", "ls -la /tmp"]);
    }
}
