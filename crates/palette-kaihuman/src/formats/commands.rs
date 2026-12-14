//! `.commands.md`: the prompts grammar, one command per entry. REF `formats/commands.ts`.
//!
//! An entry's command is its first fenced code block, or its whole text when it has none;
//! `{{port}}` is a parameter, and every `$` is the shell's.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::prompts::{add_prompt, parse_prompts, remove_prompt, serialize_prompts};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandEntry {
    pub title: String,
    pub tags: Vec<String>,
    pub command: String,
    /// Whatever the entry says besides the command, when the command is in a code block.
    pub note: String,
}

/// The first match of ```` ```[^\n]*\n([\s\S]*?)\n?``` ````: (start, end, capture start, capture end).
fn find_fence(text: &str) -> Option<(usize, usize, usize, usize)> {
    let mut from = 0;
    while let Some(at) = text[from..].find("```") {
        let start = from + at;
        let Some(nl) = text[start + 3..].find('\n') else {
            return None; // no later start can have a newline after it either
        };
        let cap_start = start + 3 + nl + 1;
        let mut q = cap_start;
        while q <= text.len() {
            let tail = &text[q..];
            if tail.starts_with("```") {
                return Some((start, q + 3, cap_start, q));
            }
            if tail.starts_with("\n```") {
                return Some((start, q + 4, cap_start, q));
            }
            q += tail.chars().next().map_or(1, char::len_utf8);
        }
        from = start + 1;
    }
    None
}

pub fn parse_commands(content: &str) -> Vec<CommandEntry> {
    parse_prompts(content)
        .into_iter()
        .map(|prompt| match find_fence(&prompt.body) {
            None => CommandEntry {
                command: prompt.body.trim().to_string(),
                title: prompt.title,
                tags: prompt.tags,
                note: String::new(),
            },
            Some((start, end, cap_start, cap_end)) => {
                let mut note = String::from(&prompt.body[..start]);
                note.push_str(&prompt.body[end..]);
                CommandEntry {
                    command: prompt.body[cap_start..cap_end].trim().to_string(),
                    note: note.trim().to_string(),
                    title: prompt.title,
                    tags: prompt.tags,
                }
            }
        })
        .filter(|entry| !entry.command.is_empty())
        .collect()
}

/// Every `{{ name }}` (name `[A-Za-z_][\w-]*`, ASCII): (start, end, name), non-overlapping.
fn placeholders(command: &str) -> Vec<(usize, usize, &str)> {
    let mut found = Vec::new();
    let mut i = 0;
    while let Some(at) = command[i..].find("{{") {
        let start = i + at;
        let mut j = start + 2;
        let skip_ws = |j: usize| {
            let rest = &command[j..];
            j + (rest.len() - rest.trim_start().len())
        };
        j = skip_ws(j);
        let name_start = j;
        let bytes = command.as_bytes();
        if j < bytes.len() && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
            while j < bytes.len()
                && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-')
            {
                j += 1;
            }
            let name_end = j;
            j = skip_ws(j);
            if command[j..].starts_with("}}") {
                found.push((start, j + 2, &command[name_start..name_end]));
                i = j + 2;
                continue;
            }
        }
        i = start + 1;
    }
    found
}

/// The parameters' names, each once, in the order they first appear.
pub fn command_parameters(command: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (_, _, name) in placeholders(command) {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// Each `{{name}}` replaced by its value as typed; one without a value stays as written.
pub fn fill_command(command: &str, values: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut last = 0;
    for (start, end, name) in placeholders(command) {
        out.push_str(&command[last..start]);
        match values.get(name) {
            Some(value) => out.push_str(value),
            None => out.push_str(&command[start..end]),
        }
        last = end;
    }
    out.push_str(&command[last..]);
    out
}

/// Appends an entry, the command in a `sh` code block under its note; the file is rewritten whole.
pub fn add_command(
    content: &str,
    title: &str,
    tags: &[String],
    command: &str,
    note: &str,
) -> String {
    let note = note.trim();
    let lead = if note.is_empty() {
        String::new()
    } else {
        format!("{note}\n\n")
    };
    let body = format!("{lead}```sh\n{}\n```", command.trim());
    let text = serialize_prompts(&add_prompt(&parse_prompts(content), title, tags, &body));
    match text.strip_prefix("# Prompts\n") {
        Some(rest) => format!("# Commands\n{rest}"),
        None => text,
    }
}

/// The file content without the command titled `title`; `None` when there is none. Rewrites the
/// file in canonical form (`# Commands`, then one `## Title #tags` section each).
pub fn remove_command(content: &str, title: &str) -> Option<String> {
    let next = remove_prompt(&parse_prompts(content), title)?;
    let text = serialize_prompts(&next);
    Some(match text.strip_prefix("# Prompts\n") {
        Some(rest) => format!("# Commands\n{rest}"),
        None => text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str, tags: &[&str], command: &str, note: &str) -> CommandEntry {
        CommandEntry {
            title: title.into(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            command: command.into(),
            note: note.into(),
        }
    }

    fn s(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn first_code_block_or_whole_text() {
        let md = "# Commands\n\n## List a folder #files\nWith hidden files.\n```sh\nls -la {{folder}}\n```\n\n## Wi-Fi on #network\n\nnmcli radio wifi on\n\n## Empty\n";
        assert_eq!(
            parse_commands(md),
            vec![
                entry(
                    "List a folder",
                    &["files"],
                    "ls -la {{folder}}",
                    "With hidden files."
                ),
                entry("Wi-Fi on", &["network"], "nmcli radio wifi on", ""),
            ]
        );
    }

    #[test]
    fn fence_edge_cases() {
        // Unclosed fence: whole text is the command.
        let got = parse_commands("## A\n\n```sh\nls\n");
        assert_eq!(got[0].command, "```sh\nls");
        // Text before and after the fence goes to the note, only the first block is the command.
        let got = parse_commands("## A\n\nbefore\n```\none\n```\nafter\n```\ntwo\n```\n");
        assert_eq!(got[0].command, "one");
        assert_eq!(got[0].note, "before\n\nafter\n```\ntwo\n```");
        // Empty block: no command, entry dropped.
        assert_eq!(parse_commands("## A\n\n```\n```\n"), vec![]);
    }

    #[test]
    fn parameters_and_fill() {
        let command = "awk '{print $1}' {{file}} | head -{{count}} > {{file}}.top";
        assert_eq!(command_parameters(command), ["file", "count"]);
        assert!(command_parameters("sudo kill -9 `sudo lsof -t -i:\\$1`").is_empty());
        assert!(command_parameters("docker ps --format '{{.Name}}' {{ 1x }}").is_empty());
        assert_eq!(command_parameters("{{ a-b }} {{_c}}"), ["a-b", "_c"]);
        let mut values = HashMap::new();
        values.insert("file".to_string(), "f.txt".to_string());
        values.insert("count".to_string(), "5".to_string());
        assert_eq!(
            fill_command(command, &values),
            "awk '{print $1}' f.txt | head -5 > f.txt.top"
        );
        values.remove("count");
        assert!(fill_command(command, &values).contains("head -{{count}}"));
    }

    #[test]
    fn add_appends_in_sh_block() {
        let next = add_command(
            "# Commands\n\n## Up\n\nuptime\n",
            "List #files",
            &s(&["shell"]),
            "ls $1",
            "",
        );
        assert!(next.starts_with("# Commands\n"));
        assert_eq!(
            parse_commands(&next),
            vec![
                entry("Up", &[], "uptime", ""),
                entry("List", &["shell", "files"], "ls $1", ""),
            ]
        );
        assert!(next.contains("## List #shell #files\n\n```sh\nls $1\n```"));
    }

    #[test]
    fn add_puts_note_above_command() {
        let next = add_command("", "Pull", &[], "git pull", "In the repo you are in.");
        let got = parse_commands(&next);
        assert_eq!(got[0].command, "git pull");
        assert_eq!(got[0].note, "In the repo you are in.");
    }

    #[test]
    fn removes_a_command_by_title() {
        let file = add_command("# Commands\n", "Run", &[], "echo 1", "");
        let file = add_command(&file, "Other", &s(&["t"]), "echo 2", "note");
        let left = remove_command(&file, "run").unwrap();
        assert!(left.starts_with("# Commands\n"));
        let kept = parse_commands(&left);
        assert_eq!(kept, vec![entry("Other", &["t"], "echo 2", "note")]);
        assert_eq!(remove_command(&file, "Nope"), None);
        assert_eq!(remove_command(&left, "Other").unwrap(), "# Commands\n");
    }
}
