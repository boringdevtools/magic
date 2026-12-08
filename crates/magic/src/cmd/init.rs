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
             alias ap='magic apps'\n\
             alias bk='magic backup'\n"
        }
        "fish" => {
            "function ee; eval (command magic env $argv); end\n\
             function eee; eval (command magic repo $argv); end\n\
             alias rr='magic run'\n\
             alias bt='magic term'\n\
             alias pp='magic power'\n\
             alias ap='magic apps'\n\
             alias bk='magic backup'\n"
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
            for a in ["rr", "bt", "pp", "ap", "bk"] {
                assert!(s.contains(&format!("alias {a}=")), "{sh} missing {a}");
            }
        }
        assert!(script("nu").is_err());
    }

    /// The wrappers must eval the binary's stdout so `cd` really changes `$PWD`.
    #[test]
    fn wrapper_evals_cd() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("magic-init-{}", std::process::id()));
        let target = dir.join("target dir");
        std::fs::create_dir_all(&target).unwrap();
        let stub = dir.join("magic");
        let body = format!("#!/bin/sh\necho \"cd '{}'\"\n", target.display());
        std::fs::write(&stub, body).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
        for sh in ["bash", "zsh"] {
            let mut probe = std::process::Command::new(sh);
            if probe.arg("-c").arg(":").status().is_err() {
                continue;
            }
            let code = format!("{}\neee >/dev/null; pwd -P", script(sh).unwrap());
            let out = std::process::Command::new(sh)
                .args(["-c", &code])
                .env("PATH", &path)
                .output()
                .unwrap();
            let want = std::fs::canonicalize(&target).unwrap();
            assert_eq!(
                String::from_utf8_lossy(&out.stdout).trim(),
                want.to_string_lossy(),
                "{sh}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
