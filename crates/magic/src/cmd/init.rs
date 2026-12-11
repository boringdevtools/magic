//! `magic init <shell>`: print shell integration.

use anyhow::bail;

pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    let shell = args.first().map(String::as_str).unwrap_or("");
    print!("{}", script(shell)?);
    Ok(())
}

const BASH: &str = r#"ee() {
  case "${1-}" in exec|decrypt) command magic env "$@"; return;; esac
  local __ee_x='' __ee_rc=0 __ee_out=''
  case $- in *x*) __ee_x=1; set +x;; esac
  if __ee_out="$(MAGIC_EE_WRAP=2 command magic env "$@")"; then
    [ -z "$__ee_out" ] || { eval "$__ee_out"; __ee_rc=$?; }
  else __ee_rc=$?; fi
  __ee_out=''; [ -z "$__ee_x" ] || set -x
  return $__ee_rc
}
eee() { eval "$(command magic repo "$@")"; }
export MAGIC_INIT_V=2
alias rr='magic run'
alias bt='magic term'
alias pp='magic power'
alias ap='magic apps'
alias bk='magic backup'
alias sy='magic sync'
alias slk='magic slack'
alias tch='magic teach'
"#;

const FISH: &str = r#"function ee
    contains -- "$argv[1]" exec decrypt; and begin; command magic env $argv; return; end
    set -l fish_trace
    set -l __ee_out
    env MAGIC_EE_WRAP=2 MAGIC_SHELL=fish magic env $argv | read -z __ee_out
    set -l __ee_rc $pipestatus[1]
    test $__ee_rc -eq 0; or return $__ee_rc
    test -n "$__ee_out"; or return 0
    printf '%s' $__ee_out | source
end
function eee; eval (env MAGIC_SHELL=fish magic repo $argv); end
set -gx MAGIC_INIT_V 2
alias rr='magic run'
alias bt='magic term'
alias pp='magic power'
alias ap='magic apps'
alias bk='magic backup'
alias sy='magic sync'
alias slk='magic slack'
alias tch='magic teach'
"#;

const MSH: &str = r#"# magic init msh: merge into $XDG_CONFIG_HOME/magic/msh.toml (msh reads TOML; nothing to eval).
# ee and eee are msh builtins; msh exports MAGIC_INIT_V=2 itself.
[alias]
rr = "magic run"
bt = "magic term"
pp = "magic power"
ap = "magic apps"
bk = "magic backup"
sy = "magic sync"
slk = "magic slack"
tch = "magic teach"
"#;

pub fn script(shell: &str) -> anyhow::Result<&'static str> {
    Ok(match shell {
        "bash" | "zsh" => BASH,
        "fish" => FISH,
        "msh" => MSH,
        other => bail!("unknown shell '{other}' (use bash, zsh, fish, msh)"),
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
            for a in ["rr", "bt", "pp", "ap", "bk", "sy", "slk", "tch"] {
                assert!(s.contains(&format!("alias {a}=")), "{sh} missing {a}");
            }
        }
        let e = script("nu").unwrap_err().to_string();
        assert_eq!(e, "unknown shell 'nu' (use bash, zsh, fish, msh)");
    }

    #[test]
    fn msh_matches_bash_aliases() {
        let t: toml::Table = script("msh").unwrap().parse().unwrap();
        let got: std::collections::BTreeMap<String, String> = t["alias"]
            .as_table()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
            .collect();
        let want: std::collections::BTreeMap<String, String> = BASH
            .lines()
            .filter_map(|l| l.strip_prefix("alias "))
            .map(|l| {
                let (k, v) = l.split_once('=').unwrap();
                (k.to_string(), v.trim_matches('\'').to_string())
            })
            .collect();
        assert_eq!(got, want);
        assert!(!got.contains_key("ee") && !got.contains_key("eee"));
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

    fn have(sh: &str) -> bool {
        let ok = std::process::Command::new(sh)
            .args(["-c", ":"])
            .status()
            .is_ok_and(|s| s.success());
        assert!(
            ok || std::env::var("MAGIC_REQUIRE_SHELLS").as_deref() != Ok("1"),
            "{sh} is required (MAGIC_REQUIRE_SHELLS=1) but missing"
        );
        ok
    }

    /// Runs `body` after the `magic init` text in `sh`, with a stub `magic` on PATH.
    /// Returns (stdout, stderr).
    fn run_stub(sh: &str, mode: &str, body: &str) -> (String, String) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("magic");
        let stale = dir.path().join("stale");
        std::fs::write(&stale, format!("{}\n", super::super::env::STALE_LINE)).unwrap();
        // The stale line is read from a file: printing it through printf would
        // let its quotes break out of the stub's own quoting.
        let script = format!(
            "#!/bin/sh\n\
             case \"$STUB_MODE\" in\n\
             ok) printf '%s\\n' \"export A='x y'\" '# comment' \"export B=\\\"q'q\\\"\";;\n\
             fail) echo \"export A=1\"; exit 3;;\n\
             empty) ;;\n\
             stale) cat '{}';;\n\
             trace) echo 'export C=s3cr3t-trace';;\n\
             stdin) printf 'export A=%s\\n' \"$(cat)\";;\n\
             bypass) echo 'export A=bypassed';;\n\
             esac\n",
            stale.display()
        );
        std::fs::write(&stub, script).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!(
            "{}:{}",
            dir.path().display(),
            std::env::var("PATH").unwrap()
        );
        let code = format!("{}\n{body}", script_for(sh));
        let out = std::process::Command::new(sh)
            .args(["-c", &code])
            .env("PATH", path)
            .env("HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path().join("cfg"))
            .env("STUB_MODE", mode)
            .output()
            .unwrap();
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn script_for(sh: &str) -> &'static str {
        script(sh).unwrap()
    }

    #[test]
    fn script_marks_v2() {
        for sh in ["bash", "zsh", "fish"] {
            let s = script(sh).unwrap();
            assert!(s.contains("MAGIC_EE_WRAP=2"), "{sh}");
            assert!(
                s.contains("MAGIC_INIT_V=2") || s.contains("MAGIC_INIT_V 2"),
                "{sh}"
            );
        }
    }

    /// The wrapper must hand its own stdin to `magic env` (`--passphrase-stdin`, `new --from -`).
    #[test]
    fn wrapper_passes_stdin() {
        for sh in ["bash", "zsh", "fish"] {
            if !have(sh) {
                continue;
            }
            let (o, e) = run_stub(
                sh,
                "stdin",
                "echo piped-in > $HOME/in.txt; ee new x --from - < $HOME/in.txt; echo \"A=[$A]\"",
            );
            assert!(o.contains("A=[piped-in]"), "{sh}: {o} / {e}");
        }
    }

    #[test]
    fn ee_wrapper_v2() {
        for sh in ["bash", "zsh", "fish"] {
            if !have(sh) {
                continue;
            }
            let fish = sh == "fish";
            let call = |c: &str| {
                if fish {
                    format!("{c}; set rc $status; echo \"A=[$A] B=[$B] C=[$C] rc=$rc\"")
                } else {
                    format!("{c}; rc=$?; echo \"A=[$A] B=[$B] C=[$C] rc=$rc\"")
                }
            };
            // ok: multi-line text with quotes and a comment.
            let (o, e) = run_stub(sh, "ok", &call("ee prod"));
            assert!(
                o.contains("A=[x y] B=[q'q] C=[] rc=0"),
                "{sh} ok: {o} / {e}"
            );
            // fail: output then exit 3 -> nothing evaluated, status 3.
            let (o, e) = run_stub(sh, "fail", &call("ee prod"));
            assert!(o.contains("A=[] B=[] C=[] rc=3"), "{sh} fail: {o} / {e}");
            // empty: status 0.
            let (o, e) = run_stub(sh, "empty", &call("ee prod"));
            assert!(o.contains("A=[] B=[] C=[] rc=0"), "{sh} empty: {o} / {e}");
            // stale: the line runs, message on stderr, status 1.
            let (o, e) = run_stub(sh, "stale", &call("ee prod"));
            assert!(o.contains("rc=1"), "{sh} stale: {o} / {e}");
            assert!(e.contains("old ee wrapper"), "{sh} stale stderr: {e}");
            // bypass: decrypt output is printed, never evaluated.
            let (o, e) = run_stub(sh, "bypass", &call("ee decrypt x"));
            assert!(o.contains("export A=bypassed"), "{sh} bypass: {o} / {e}");
            assert!(o.contains("A=[] B=[] C=[] rc=0"), "{sh} bypass: {o} / {e}");
            // trace: the value never shows up in the trace.
            let traced = if fish {
                "set fish_trace 1; ee prod; set -e fish_trace"
            } else {
                "set -x; ee prod; set +x"
            };
            let (o, e) = run_stub(sh, "trace", &format!("{traced}\necho \"C=[$C]\""));
            assert!(o.contains("C=[s3cr3t-trace]"), "{sh} trace: {o} / {e}");
            assert!(!e.contains("s3cr3t-trace"), "{sh} leaked into trace: {e}");
        }
    }
}
