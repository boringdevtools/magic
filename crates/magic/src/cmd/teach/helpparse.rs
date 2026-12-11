//! Reads the "…ommands:" blocks of `--help` text (clap, cobra and look-alikes). Pure.
//! Only subcommand names and one-line summaries are taken (teach-2-eval.md 2.8, C12).

/// A subcommand listed in a help text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sub {
    pub name: String,
    pub summary: String,
}

/// `[a-z][a-z0-9_-]*`
pub fn valid_sub_name(s: &str) -> bool {
    let mut b = s.bytes();
    b.next().is_some_and(|c| c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// `name`, `a, b  summary` (alias list: first name wins) → (name, summary).
fn entry(line: &str) -> Option<(String, String)> {
    let mut rest = line.trim();
    let mut first: Option<&str> = None;
    loop {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let tok = &rest[..end];
        rest = rest[end..].trim_start();
        let alias_follows = tok.ends_with(',');
        let tok = tok.trim_end_matches(',');
        if first.is_none() {
            first = Some(tok);
        }
        if !alias_follows || rest.is_empty() {
            break;
        }
    }
    let name = first.filter(|n| valid_sub_name(n))?;
    Some((name.to_string(), rest.to_string()))
}

/// Subcommands of the "…ommands:" blocks, in order, duplicates and `help` dropped.
pub fn parse_commands(text: &str) -> Vec<Sub> {
    let mut out: Vec<Sub> = Vec::new();
    let mut in_block = false;
    let mut entry_indent: Option<usize> = None;
    for line in text.lines() {
        let t = line.trim();
        if t.ends_with("ommands:") && !t.contains("  ") && t.len() <= 40 {
            in_block = true;
            entry_indent = None;
            continue;
        }
        if !in_block {
            continue;
        }
        if t.is_empty() || indent(line) == 0 {
            in_block = false;
            continue;
        }
        let ind = indent(line);
        match entry_indent {
            None => entry_indent = Some(ind),
            Some(e) if ind > e => continue, // wrapped summary
            Some(_) => {}
        }
        if let Some((name, summary)) = entry(line)
            && name != "help"
            && !out.iter().any(|s| s.name == name)
        {
            out.push(Sub { name, summary });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[Sub]) -> Vec<&str> {
        v.iter().map(|s| s.name.as_str()).collect()
    }

    const CLAP: &str = "A tool\n\nUsage: t [OPTIONS] <COMMAND>\n\nCommands:\n  apps, a    Manage apps\n  login      Log in to the\n             tenant\n  help       Print this message\n  Bad        Not a name\n  x_y-1      Odd but valid\n\nOptions:\n  -h, --help  Print help\n";

    const COBRA: &str = "Does things.\n\nUsage:\n  t [command]\n\nAvailable Commands:\n  completion  Generate the autocompletion script\n  deploy      Deploy it\n  help        Help about any command\n\nFlags:\n  -h, --help   help for t\n\nAdditional help topics:\n  t foo  bar\n";

    #[test]
    fn clap_shape() {
        let v = parse_commands(CLAP);
        assert_eq!(names(&v), ["apps", "login", "x_y-1"]);
        assert_eq!(v[0].summary, "Manage apps");
        assert_eq!(v[1].summary, "Log in to the");
    }

    #[test]
    fn cobra_shape() {
        let v = parse_commands(COBRA);
        assert_eq!(names(&v), ["completion", "deploy"]);
        assert_eq!(v[1].summary, "Deploy it");
    }

    #[test]
    fn alias_list_with_spaces() {
        let v = parse_commands("Commands:\n  list, ls, l  List things\n");
        assert_eq!(names(&v), ["list"]);
        assert_eq!(v[0].summary, "List things");
    }

    #[test]
    fn other_text_ignored() {
        assert!(parse_commands("Usage: t\n\nOptions:\n  deploy  nope\n").is_empty());
        assert!(parse_commands("").is_empty());
    }

    #[test]
    fn name_rule() {
        assert!(valid_sub_name("a1_b-c"));
        for bad in ["", "A", "1a", "-a", "a.b", "a b"] {
            assert!(!valid_sub_name(bad), "{bad}");
        }
    }
}
