//! `magic init <shell>`: print shell integration.

use anyhow::bail;

pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    let shell = args.first().map(String::as_str).unwrap_or("");
    print!("{}", script(shell)?);
    Ok(())
}

pub fn script(shell: &str) -> anyhow::Result<&'static str> {
    Ok(match shell {
        "bash" | "zsh" => {
            "ee() { eval \"$(command magic env \"$@\")\"; }\n\
             eee() { eval \"$(command magic repo \"$@\")\"; }\n\
             alias rr='magic run'\n\
             alias bt='magic term'\n\
             alias pp='magic power'\n\
             alias ap='magic apps'\n"
        }
        "fish" => {
            "function ee; eval (command magic env $argv); end\n\
             function eee; eval (command magic repo $argv); end\n\
             alias rr='magic run'\n\
             alias bt='magic term'\n\
             alias pp='magic power'\n\
             alias ap='magic apps'\n"
        }
        other => bail!("unknown shell '{other}' (use bash, zsh, fish)"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shells() {
        assert!(script("bash").unwrap().contains("ee()"));
        assert!(script("fish").unwrap().contains("function ee"));
        for sh in ["bash", "zsh", "fish"] {
            let s = script(sh).unwrap();
            for a in ["rr", "bt", "pp", "ap"] {
                assert!(s.contains(&format!("alias {a}=")), "{sh} missing {a}");
            }
        }
        assert!(script("nu").is_err());
    }
}
