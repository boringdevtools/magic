use std::process::Command;

fn msh(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_msh"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn version_and_help_exit_zero() {
    let o = msh(&["--version"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("msh "));
    let o = msh(&["-h"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("usage: msh"));
}

#[test]
fn bad_argv_is_usage_error() {
    for args in [&["--nope"][..], &["-c"][..]] {
        let o = msh(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("usage: msh"));
        assert!(o.stdout.is_empty());
    }
}

// T5: exec, builtins, fns (plan table). Each case runs in a fresh tempdir with its own HOME/XDG and config.
struct Env {
    dir: tempfile::TempDir,
}

const CONFIG: &str = r#"
fallback = "sh"
[fn]
gcaa = 'git add -A && git commit -m "${1:-wip}"'
t = 'tmux new-session -A -s "$1" -c "${2:-$PWD}"'
tp = { sh = 'echo "tp:$1:$0"' }
"#;

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        // stub git/tmux: log argv, one per line, then `---`
        for name in ["git", "tmux"] {
            let p = bin.join(name);
            std::fs::write(&p, "#!/bin/sh\nprintf '%s\\n' \"$@\" --- >> \"$LOG\"\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(dir.path().join("msh.toml"), CONFIG).unwrap();
        Env { dir }
    }

    fn path(&self, f: &str) -> std::path::PathBuf {
        self.dir.path().join(f)
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let d = self.dir.path();
        let mut c = Command::new(env!("CARGO_BIN_EXE_msh"));
        c.args(args)
            .current_dir(d)
            .env("HOME", d)
            .env("XDG_CONFIG_HOME", d.join("config"))
            .env("XDG_STATE_HOME", d.join("state"))
            .env("MSH_CONFIG", d.join("msh.toml"))
            .env("MSH_NO_ATUIN", "1")
            .env("LOG", d.join("log"))
            .env("PATH", format!("{}:/usr/bin:/bin", d.join("bin").display()))
            .env_remove("Y")
            .env_remove("X");
        c
    }

    /// Feed `input` on stdin (C3: non-interactive line mode).
    fn stdin(&self, input: &str) -> Out {
        use std::io::Write;
        let mut c = self.cmd(&[]);
        c.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut ch = c.spawn().unwrap();
        ch.stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        Out::from(ch.wait_with_output().unwrap())
    }

    fn c(&self, args: &[&str]) -> Out {
        Out::from(self.cmd(args).output().unwrap())
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.path("log")).unwrap_or_default()
    }
}

struct Out {
    out: String,
    err: String,
    code: Option<i32>,
}

impl From<std::process::Output> for Out {
    fn from(o: std::process::Output) -> Out {
        Out {
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
            code: o.status.code(),
        }
    }
}

#[track_caller]
fn same(input: &str, out: &str) {
    let o = Env::new().stdin(input);
    assert_eq!(o.out, out, "input {input:?}, stderr {:?}", o.err);
}

#[test]
fn script_pipes_andor_status_redirects() {
    same("echo a | tr a b\n", "b\n");
    same("false || echo y; true && echo z\n", "y\nz\n");
    same("sh -c 'exit 3'; echo $?\n", "3\n");
    same("echo x > f; echo y >> f; cat < f\n", "x\ny\n");
    same("ls /nope 2>&1 | wc -l\n", "1\n");
    let o = Env::new().stdin("ls /nope 2> e; cat e\n");
    assert!(o.out.contains("/nope"), "{:?}", o.out);
    assert!(o.err.is_empty(), "{:?}", o.err);
}

#[test]
fn script_vars_export_unset() {
    same("X=1 sh -c 'echo $X'; echo \"[$X]\"\n", "1\n[]\n");
    same(
        "export Y=2; sh -c 'echo $Y'\nunset Y; sh -c 'echo \"[$Y]\"'\n",
        "2\n[]\n",
    );
    same("Z=3\nsh -c 'echo $Z'\n", "3\n");
}

#[test]
fn script_cd() {
    let e = Env::new();
    let d = e.dir.path().canonicalize().unwrap();
    let o = e.stdin("cd /tmp; pwd; cd -; cd ..; pwd\n");
    let parent = d.parent().unwrap().display();
    assert_eq!(
        o.out,
        format!("/tmp\n{}\n{parent}\n", d.display()),
        "{}",
        o.err
    );
}

#[test]
fn script_not_found_and_sigpipe() {
    let o = Env::new().stdin("nosuchcmd\n");
    assert_eq!(o.err, "msh: command not found: nosuchcmd\n");
    assert_eq!(o.code, Some(127));
    let o = Env::new().stdin("yes | head -1\n");
    assert_eq!((o.out.as_str(), o.code), ("y\n", Some(0)), "{}", o.err);
}

#[test]
fn script_fallback_and_dash_c() {
    let o = Env::new().stdin("for i in 1 2; do echo $i; done\n");
    assert_eq!(o.out, "1\n2\n");
    assert!(!o.err.contains("sh:"), "{:?}", o.err);
    let o = Env::new().c(&["-c", "echo $0 $1", "n", "a"]);
    assert_eq!(o.out, "n a\n");
}

#[test]
fn script_fns() {
    let e = Env::new();
    let o = e.stdin("gcaa\ngcaa \"x y\"\n");
    assert_eq!(
        e.log(),
        "add\n-A\n---\ncommit\n-m\nwip\n---\nadd\n-A\n---\ncommit\n-m\nx y\n---\n",
        "{}",
        o.err
    );
    let e = Env::new();
    e.stdin("t s\n");
    let d = e.dir.path().display();
    assert_eq!(e.log(), format!("new-session\n-A\n-s\ns\n-c\n{d}\n---\n"));
    let o = Env::new().stdin("tp foo\n");
    assert_eq!(o.out, "tp:foo:tp\n", "{}", o.err);
    let o = Env::new().stdin("gcaa | cat\n");
    assert_eq!(o.err, "msh: gcaa: not allowed in a pipeline (v1)\n");
    assert_eq!(o.code, Some(2));
    // D5: a one-command fn is spliced into a pipeline
    let e = Env::new();
    let o = e.stdin("t a b | cat\n");
    assert_eq!(e.log(), "new-session\n-A\n-s\na\n-c\nb\n---\n", "{}", o.err);
}

#[test]
fn script_alias_source_exit() {
    same("alias x='echo hi'\nx\n", "hi\n");
    let e = Env::new();
    std::fs::write(
        e.path("envfile"),
        "# c\nexport A='x y'\nB=\"q'q\"\nexport D=~/x\n",
    )
    .unwrap();
    let o = e.stdin("source envfile; echo \"$A-$B\"; echo $D\n");
    assert_eq!(
        o.out,
        format!("x y-q'q\n{}/x\n", e.dir.path().display()),
        "{}",
        o.err
    );
    std::fs::write(e.path("bad"), "export C=1\nls\n").unwrap();
    let o = e.stdin(". bad; echo $?; echo \"[$C]\"\n");
    assert_eq!(o.out, "1\n[]\n");
    assert_eq!(o.err, "msh: source: bad:2: not supported in msh: ls\n");
    let o = Env::new().stdin("exit 4\necho no\n");
    assert_eq!((o.out.as_str(), o.code), ("", Some(4)));
    assert_eq!(Env::new().c(&["-c", "exit 5"]).code, Some(5));
}

#[test]
fn script_subst_capture() {
    same("echo \"[$(echo a; echo b)]\"\n", "[a\nb]\n");
    same("cd /tmp; echo $(pwd)\n", "/tmp\n");
}

#[test]
fn script_review_fixes() {
    // `$(…)` is a subshell: exit, cd, vars do not leak
    let o = Env::new().c(&["-c", "echo $(exit 3); echo after"]);
    assert_eq!(
        (o.out.as_str(), o.code),
        ("\nafter\n", Some(0)),
        "{}",
        o.err
    );
    same(
        "cd /tmp; x=$(cd /; X=9); pwd; echo \"[$X]\"\n",
        "/tmp\n[]\n",
    );
    // no read-ahead: the script's next line is stdin for head
    same("head -1\nfoo\n", "foo\n");
    // a builtin's own assignment survives the `VAR=x builtin` restore
    same("X=1 export X=2; echo $X\n", "2\n");
    // fn stdout redirect; other redirects on builtins are refused
    let e = Env::new();
    let o = e.stdin("t a > out; cat out; cd /nope 2> e\necho st=$?\n");
    assert_eq!(o.out, "st=2\n", "{}", o.err);
    assert!(e.path("out").exists());
    assert!(
        o.err.contains("cd: only > and >> redirects (v1)"),
        "{}",
        o.err
    );
}

#[test]
fn script_fn_recursion_is_bounded() {
    let e = Env::new();
    std::fs::write(e.path("msh.toml"), "[fn]\nf = 'f'\n").unwrap();
    let o = e.stdin("f\necho alive\n");
    assert_eq!(o.out, "alive\n");
    assert!(o.err.contains("f: fn calls nested too deep"), "{}", o.err);
}

// T9: ee/eee wrappers against a stub `magic` (mode = first arg after `env`/`repo`).
fn stub_magic(e: &Env) {
    use std::os::unix::fs::PermissionsExt;
    let body = r#"#!/bin/sh
{ printf 'argv:%s\n' "$*"; printf 'wrap=%s initv=%s shell=%s\n' "${MAGIC_EE_WRAP-}" "${MAGIC_INIT_V-}" "${MAGIC_SHELL-}"; } >> "$LOG"
case "$2" in
ok) printf "export A='x y'\n"; printf 'export B="q'"'"'q"\n' ;;
fail) echo 'export A=z'; exit 3 ;;
empty) ;;
decrypt) echo 'export C=1' ;;
new) cat > "$LOG.stdin" ;;
cd) printf "cd '%s'\n" "$CDDIR" ;;
esac
"#;
    let p = e.path("bin/magic");
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn script_ee_eee_wrappers() {
    let e = Env::new();
    stub_magic(&e);
    let o = e.stdin("ee ok\necho \"A=[$A] B=[$B]\"\n");
    assert_eq!(o.out, "A=[x y] B=[q'q]\n", "{}", o.err);
    let o = e.stdin("ee fail\necho \"s=$? A=[$A]\"\n");
    assert_eq!(o.out, "s=3 A=[]\n", "{}", o.err);
    let o = e.stdin("ee empty\necho \"s=$?\"\n");
    assert_eq!(o.out, "s=0\n", "{}", o.err);
    let o = e.stdin("ee decrypt x\necho \"C=[$C]\"\n");
    assert_eq!(o.out, "export C=1\nC=[]\n", "{}", o.err);
    // stdin
    std::fs::write(e.path("in.txt"), "secret\n").unwrap();
    let o = e.stdin("ee new x --from - < in.txt\necho \"s=$?\"\n");
    assert_eq!(o.out, "s=0\n", "{}", o.err);
    assert_eq!(
        std::fs::read_to_string(e.path("log.stdin")).unwrap(),
        "secret\n"
    );
    // eee cd
    std::fs::create_dir(e.path("a b")).unwrap();
    let mut c = e.cmd(&[]);
    c.env("CDDIR", e.path("a b")).env("MAGIC_SHELL", "zsh");
    c.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    use std::io::Write;
    let mut ch = c.spawn().unwrap();
    ch.stdin
        .take()
        .unwrap()
        .write_all(b"eee cd\npwd\nee ok\nee decrypt y\n")
        .unwrap();
    let o = Out::from(ch.wait_with_output().unwrap());
    assert_eq!(
        o.out.lines().next().unwrap_or_default(),
        e.path("a b").canonicalize().unwrap().display().to_string()
    );
    let log = e.log();
    assert!(log.contains("wrap=2 initv=2 shell=\n"), "{log}");
    assert!(
        log.contains("argv:repo cd\nwrap= initv=2 shell=\n"),
        "{log}"
    );
    assert!(log.contains("argv:env decrypt y\n"), "{log}");
    assert!(!log.contains("shell=zsh"), "{log}");
}
