//! `magic voice` against fake ffmpeg and parecord.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

use crate::common::{code, err, out};

const RATE: u32 = 8000;
const PERMISSION: &str = "Only add your own voice, or a voice you have permission to use.";

struct W {
    tmp: TempDir,
}

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A 16-bit mono WAV alternating seconds of speech-like level and near silence.
fn wav(seconds: u32, loud: i16) -> Vec<u8> {
    let len = seconds * RATE * 2;
    let mut b = b"RIFF".to_vec();
    b.extend((36 + len).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(RATE.to_le_bytes());
    b.extend((RATE * 2).to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend(len.to_le_bytes());
    for i in 0..seconds * RATE {
        let a: i16 = if (i / RATE).is_multiple_of(2) {
            loud
        } else {
            20
        };
        b.extend(if i % 2 == 0 { a } else { -a }.to_le_bytes());
    }
    b
}

impl W {
    fn new() -> W {
        let w = W {
            tmp: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(w.p("home")).unwrap();
        let log = |n: &str| w.p(n).display().to_string();
        script(
            &w.p("bin/ffmpeg"),
            &format!(
                "echo \"$@\" >> {}\n\
                 case \"$*\" in *'-f null'*) cat {} >&2; exit;; esac\n\
                 while [ $# -gt 1 ]; do [ \"$1\" = -i ] && in=\"$2\"; shift; done\ncp \"$in\" \"$1\"",
                log("ffmpeg.log"),
                log("loudnorm.txt")
            ),
        );
        script(
            &w.p("bin/parecord"),
            &format!(
                "echo \"$@\" >> {}\nfor a; do w=\"$a\"; done\ncp {} \"$w\"\necho $$ > {}\nexec sleep 30",
                log("rec.log"),
                log("mic.wav"),
                log("rec.pid"),
            ),
        );
        w.file("mic.wav", &wav(30, 8000));
        w.file("good.wav", &wav(30, 8000));
        w
    }

    fn p(&self, n: &str) -> PathBuf {
        self.tmp.path().join(n)
    }

    fn file(&self, n: &str, bytes: &[u8]) -> PathBuf {
        let p = self.p(n);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    }

    fn read(&self, n: &str) -> String {
        fs::read_to_string(self.p(n)).unwrap_or_default()
    }

    fn voice(&self, rel: &str) -> PathBuf {
        self.p("data/magic/voice/voices").join(rel)
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("voice")
            .args(args)
            .current_dir(self.tmp.path())
            .env_clear()
            .env("HOME", self.p("home"))
            .env("XDG_CONFIG_HOME", self.p("config"))
            .env("XDG_DATA_HOME", self.p("data"))
            .env("XDG_CACHE_HOME", self.p("cache"))
            .env("PATH", format!("{}:/usr/bin:/bin", self.p("bin").display()))
            .stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn add(&self, name: &str, file: &str, lang: &str) -> Output {
        self.run(&["add", name, file, "--lang", lang, "--yes"])
    }

    fn list(&self) -> serde_json::Value {
        let o = self.run(&["list", "--json"]);
        assert_eq!(code(&o), 0, "{}", err(&o));
        serde_json::from_str(out(&o).trim()).unwrap()
    }

    /// Everything below the data directory that is not a directory.
    fn data_files(&self) -> Vec<PathBuf> {
        fn walk(d: &Path, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    walk(&e.path(), out);
                } else {
                    out.push(e.path());
                }
            }
        }
        let mut all = vec![];
        walk(&self.p("data"), &mut all);
        all
    }
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn ok(o: &Output) {
    assert_eq!(code(o), 0, "{}", err(o));
}

#[test]
fn import_writes_private_sample_and_default() {
    let w = W::new();
    let o = w.add("me", "good.wav", "en");
    ok(&o);
    assert!(err(&o).starts_with(PERMISSION), "{}", err(&o));
    assert!(err(&o).contains("magic voice add me --lang de"));
    assert!(
        w.read("ffmpeg.log")
            .contains("-ac 1 -ar 44100 -c:a pcm_s16le")
    );
    let meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(w.voice("me/en/voice.json")).unwrap()).unwrap();
    assert_eq!(
        (meta["v"].as_u64(), meta["lang"].as_str()),
        (Some(1), Some("en"))
    );
    assert_eq!(meta["seconds"].as_f64(), Some(30.0));
    assert!(meta["created"].as_u64().unwrap() > 0);
    for d in ["me", "me/en"] {
        assert_eq!(mode(&w.voice(d)), 0o700, "{d}");
    }
    assert_eq!(mode(&w.p("data/magic/voice")), 0o700);
    assert_eq!(mode(&w.voice("")), 0o700);
    for f in ["me/en/sample.wav", "me/en/voice.json"] {
        assert_eq!(mode(&w.voice(f)), 0o600, "{f}");
    }
    assert_eq!(w.data_files().len(), 2, "{:?}", w.data_files());
    assert_eq!(mode(&w.p("config/magic/voice.toml")), 0o600);
    assert!(w.read("config/magic/voice.toml").contains("voice = \"me\""));
}

#[test]
fn second_language_keeps_first_and_list_shows_both() {
    let w = W::new();
    w.file(
        "config/magic/voice.toml",
        b"# mine\nlufs = -18.0\nvoice = \"\" # pick\n",
    );
    ok(&w.add("me", "good.wav", "en"));
    let first = fs::read(w.voice("me/en/sample.wav")).unwrap();
    let o = w.add("me", "good.wav", "de");
    ok(&o);
    assert!(!err(&o).contains("--lang en"), "{}", err(&o));
    ok(&w.add("other", "good.wav", "de"));
    assert_eq!(fs::read(w.voice("me/en/sample.wav")).unwrap(), first);
    assert_eq!(
        w.read("config/magic/voice.toml"),
        "# mine\nlufs = -18.0\nvoice = \"me\" # pick\n"
    );
    let l = w.list();
    assert_eq!(l[0]["name"], "me");
    assert_eq!(l[0]["default"], true);
    assert_eq!(l[0]["languages"][0]["lang"], "en");
    assert_eq!(l[0]["languages"][1]["lang"], "de");
    assert_eq!(l[0]["languages"][1]["seconds"], 30.0);
    assert_eq!(
        (l[1]["name"].as_str(), l[1]["default"].as_bool()),
        (Some("other"), Some(false))
    );
    let o = w.run(&["list"]);
    ok(&o);
    assert_eq!(out(&o), "me  en 30s, de 30s  (default)\nother  de 30s\n");
}

#[test]
fn permission_text_without_yes_and_no_tty_is_2() {
    let w = W::new();
    let o = w.run(&["add", "me", "good.wav", "--lang", "en"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert_eq!(err(&o).lines().next(), Some(PERMISSION));
    assert!(err(&o).contains("--yes"));
    assert!(w.data_files().is_empty());
    assert_eq!(w.read("ffmpeg.log"), "");
}

#[test]
fn usage_errors_are_2() {
    let w = W::new();
    for args in [
        &["add", "../x", "good.wav", "--lang", "en", "--yes"][..],
        &["add", "Me", "good.wav", "--lang", "en", "--yes"],
        &["add", "me", "good.wav", "--yes"],
        &["add", "me", "good.wav", "--lang", "fr", "--yes"],
        &["rm", "../x", "--yes"],
        &["bogus"],
    ] {
        assert_eq!(code(&w.run(args)), 2, "{args:?}");
    }
    assert!(!w.p("data/magic/voice/x").exists());
    assert_eq!(code(&w.add("me", "missing.wav", "en")), 1);
}

#[test]
fn rejected_sample_is_4_unless_forced() {
    let w = W::new();
    w.file("clipped.wav", &wav(30, i16::MAX));
    let o = w.add("me", "clipped.wav", "en");
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(
        err(&o).contains("clipped: lower the input level"),
        "{}",
        err(&o)
    );
    assert!(w.data_files().is_empty());
    assert!(!w.voice("me").exists());
    assert!(!w.p("config/magic/voice.toml").exists());

    w.file("short.wav", &wav(5, 8000));
    assert_eq!(code(&w.add("me", "short.wav", "en")), 4);
    let o = w.run(&["add", "me", "short.wav", "--lang", "en", "--yes", "--force"]);
    ok(&o);
    assert!(w.voice("me/en/sample.wav").exists());

    w.file("shortish.wav", &wav(15, 8000));
    let o = w.add("me", "shortish.wav", "de");
    ok(&o);
    assert!(
        err(&o).contains("warning: shorter than 25 s"),
        "{}",
        err(&o)
    );
}

#[test]
fn rejected_re_record_keeps_the_good_sample_even_with_force() {
    let w = W::new();
    ok(&w.add("me", "good.wav", "en"));
    let first = fs::read(w.voice("me/en/sample.wav")).unwrap();
    fs::write(w.voice("me/en/embedding.json"), "{}").unwrap();
    w.file("clipped.wav", &wav(30, i16::MAX));
    let o = w.run(&[
        "add",
        "me",
        "clipped.wav",
        "--lang",
        "en",
        "--yes",
        "--force",
    ]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(
        err(&o).contains("magic voice rm me --lang en"),
        "{}",
        err(&o)
    );
    assert_eq!(fs::read(w.voice("me/en/sample.wav")).unwrap(), first);
    assert!(w.voice("me/en/embedding.json").exists());
}

#[test]
fn typed_ahead_enter_does_not_end_the_recording() {
    let w = W::new();
    // A real terminal, from util-linux `script`.
    let line = format!("'{}' voice add me --lang en", env!("CARGO_BIN_EXE_magic"));
    let mut command = Command::new("script");
    command
        .args(["-qec", &line, "/dev/null"])
        .env_clear()
        .envs([("SHELL", "/bin/sh")])
        .envs([
            ("HOME", w.p("home")),
            ("XDG_CONFIG_HOME", w.p("config")),
            ("XDG_DATA_HOME", w.p("data")),
        ])
        .envs([("PATH", format!("{}:/usr/bin:/bin", w.p("bin").display()))])
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    let mut child = command.spawn().unwrap();
    let mut keys = child.stdin.take().unwrap();
    keys.write_all(b"y\n\n").unwrap();
    wait_for(|| w.read("rec.pid").ends_with('\n'));
    std::thread::sleep(Duration::from_millis(500));
    assert!(child.try_wait().unwrap().is_none(), "stopped by itself");
    assert!(!w.voice("me").exists());
    keys.write_all(b"\n").unwrap();
    wait_for(|| child.try_wait().unwrap().is_some());
    assert!(w.voice("me/en/sample.wav").exists());
}

#[test]
fn long_sample_is_cut_to_60_s_before_the_checks() {
    let w = W::new();
    // Clipped only after the first minute.
    let mut long = wav(70, 8000);
    let tail = long.len() - (5 * RATE * 2) as usize;
    long[tail..]
        .chunks_exact_mut(2)
        .for_each(|s| s.copy_from_slice(&i16::MAX.to_le_bytes()));
    w.file("long.wav", &long);
    let o = w.add("me", "long.wav", "en");
    ok(&o);
    assert!(err(&o).contains("keeping the first 60 s"), "{}", err(&o));
    let len = fs::metadata(w.voice("me/en/sample.wav")).unwrap().len();
    assert_eq!(len, 44 + u64::from(60 * RATE * 2));
}

#[test]
fn never_overwrites_without_force_and_force_drops_embedding() {
    let w = W::new();
    ok(&w.add("me", "good.wav", "en"));
    let first = fs::read(w.voice("me/en/sample.wav")).unwrap();
    fs::write(w.voice("me/en/embedding.json"), "{}").unwrap();
    w.file("new.wav", &wav(40, 6000));
    let o = w.add("me", "new.wav", "en");
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("--force"));
    assert_eq!(fs::read(w.voice("me/en/sample.wav")).unwrap(), first);
    assert!(w.voice("me/en/embedding.json").exists());

    ok(&w.run(&["add", "me", "new.wav", "--lang", "en", "--yes", "--force"]));
    assert_ne!(fs::read(w.voice("me/en/sample.wav")).unwrap(), first);
    assert!(!w.voice("me/en/embedding.json").exists());
    assert_eq!(w.data_files().len(), 2, "{:?}", w.data_files());
}

#[test]
fn rm_one_language_then_the_voice() {
    let w = W::new();
    assert_eq!(code(&w.run(&["rm", "me", "--yes"])), 3);
    ok(&w.add("me", "good.wav", "en"));
    ok(&w.add("me", "good.wav", "de"));
    assert_eq!(code(&w.run(&["rm", "me"])), 2);
    assert!(w.voice("me/en").exists());
    ok(&w.run(&["rm", "me", "--lang", "de", "--yes"]));
    assert_eq!(code(&w.run(&["rm", "me", "--lang", "de", "--yes"])), 3);
    assert!(w.voice("me/en").exists() && !w.voice("me/de").exists());
    assert!(w.read("config/magic/voice.toml").contains("voice = \"me\""));
    ok(&w.run(&["rm", "me", "--lang", "en", "--yes"]));
    assert!(!w.voice("me").exists());
    assert!(w.read("config/magic/voice.toml").contains("voice = \"\""));
    let o = w.run(&["rm", "me", "--yes"]);
    assert_eq!(code(&o), 3);
    assert!(err(&o).contains("magic voice list"), "{}", err(&o));
    assert_eq!(w.list(), serde_json::json!([]));
}

fn recording(w: &W, more: &[&str]) -> std::process::Child {
    let child = w
        .cmd(&[&["add", "me", "--lang", "de", "--yes"], more].concat())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for(|| w.read("rec.pid").ends_with('\n'));
    child
}

fn wait_for(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "timed out");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn records_until_enter() {
    let w = W::new();
    let mut child = recording(&w, &[]);
    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    let o = child.wait_with_output().unwrap();
    ok(&o);
    assert!(
        w.read("rec.log")
            .contains("--channels=1 --rate=44100 --format=s16le")
    );
    // The German text and the advice.
    assert!(
        err(&o).contains("Mikrofon") || err(&o).contains("Aufnahme"),
        "{}",
        err(&o)
    );
    assert!(err(&o).contains("15-20 cm"));
    assert!(w.voice("me/de/sample.wav").exists());
    assert_eq!(w.data_files().len(), 2, "{:?}", w.data_files());
}

#[test]
fn missing_tools_are_named_before_the_recording() {
    let w = W::new();
    for (tool, why) in [
        ("ffmpeg", "ffmpeg"),
        ("parecord", "magic voice add me <file>"),
    ] {
        fs::rename(w.p("bin").join(tool), w.p(tool)).unwrap();
        let o = w
            .cmd(&["add", "me", "--lang", "en", "--yes"])
            .env("PATH", w.p("bin"))
            .output()
            .unwrap();
        assert_eq!(code(&o), 1, "{}", err(&o));
        assert!(err(&o).contains(why), "{}", err(&o));
        assert!(!err(&o).contains("Recording"), "{}", err(&o));
        fs::rename(w.p(tool), w.p("bin").join(tool)).unwrap();
    }
}

#[test]
fn rejected_recording_asks_for_a_new_one() {
    let w = W::new();
    ok(&w.add("me", "good.wav", "de"));
    w.file("mic.wav", &wav(5, 8000));
    fs::remove_dir_all(w.voice("me/de")).unwrap();
    for old in [false, true] {
        let mut child = recording(&w, if old { &["--force"] } else { &[] });
        child.stdin.take().unwrap().write_all(b"\n").unwrap();
        let o = child.wait_with_output().unwrap();
        assert_eq!(code(&o), 4, "{}", err(&o));
        assert!(err(&o).contains("record again"), "{}", err(&o));
        assert!(!err(&o).contains("voice rm"), "{}", err(&o));
        fs::remove_file(w.p("rec.pid")).unwrap();
        if !old {
            ok(&w.add("me", "good.wav", "de"));
        }
    }
}

#[test]
fn interrupted_recording_leaves_no_voice() {
    let w = W::new();
    let mut child = recording(&w, &[]);
    let stdin = child.stdin.take();
    let kill = |sig: &str, pid: &str| {
        Command::new("kill")
            .args([sig, pid])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(kill("-INT", &child.id().to_string()));
    wait_for(|| child.try_wait().unwrap().is_some());
    drop(stdin);
    let o = child.wait_with_output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("interrupted"), "{}", err(&o));
    assert!(!w.voice("me").exists());
    assert!(w.data_files().is_empty(), "{:?}", w.data_files());
    assert_eq!(fs::read_dir(w.p("data/magic/voice")).unwrap().count(), 0);
    // The recorder is gone too.
    assert!(!kill("-0", w.read("rec.pid").trim()));
    assert!(!w.p("config/magic/voice.toml").exists());
}

#[test]
fn config_init_never_overwrites_and_alias_works() {
    let w = W::new();
    ok(&w.run(&["config", "--init"]));
    assert!(w.read("config/magic/voice.toml").contains("guidance = 3.0"));
    assert_eq!(code(&w.run(&["config", "--init"])), 1);
    let o = w.run(&["config"]);
    ok(&o);
    assert!(out(&o).contains("lufs = -16.0"), "{}", out(&o));
    let o = Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(["vo", "list", "--json"])
        .env_clear()
        .env("HOME", w.p("home"))
        .output()
        .unwrap();
    ok(&o);
    assert_eq!(out(&o), "[]\n");
}

const REVISION: &str = "e39d30df560125d9c434acd5cb0e83e4c2d64e0d";

/// Fake `uv`: `venv` makes a `bin/python` that logs and "downloads" the model; `pip sync`
/// fails while `fail-sync` exists.
fn fake_uv(w: &W) {
    let at = |n: &str| w.p(n).display().to_string();
    w.file(
        "python",
        format!(
            "#!/bin/sh\necho \"$@\" >> {}\n\
             echo \"$HF_HOME $HF_HUB_CACHE $HF_HUB_DISABLE_TELEMETRY ${{HF_HUB_OFFLINE-unset}} $HF_HUB_DISABLE_IMPLICIT_TOKEN\" >> {}\n\
             [ -f {} ] && exit 1\n\
             for rev; do :; done\n\
             d=\"$HF_HUB_CACHE/models--Zyphra--ZONOS3-Mini-hf/snapshots/$rev\"\n\
             mkdir -p \"$d\" && echo '{{}}' > \"$d/config.json\"\n",
            at("py.log"),
            at("env.log"),
            at("fail-download"),
        )
        .as_bytes(),
    );
    script(
        &w.p("bin/uv"),
        &format!(
            "echo \"$@\" >> {}\n\
             for last; do :; done\n\
             if [ \"$1\" = venv ]; then mkdir -p \"$last/bin\" && cp {} \"$last/bin/python\" && chmod 755 \"$last/bin/python\"\n\
             elif [ -f {} ]; then echo 'hash mismatch' >&2; exit 1; fi",
            at("uv.log"),
            at("python"),
            at("fail-sync"),
        ),
    );
}

#[test]
fn setup_runs_uv_with_exact_arguments() {
    let w = W::new();
    fake_uv(&w);
    let o = w
        .cmd(&["setup", "--yes"])
        .env("HF_HUB_OFFLINE", "1")
        .output()
        .unwrap();
    ok(&o);
    let data = w.p("data/magic/voice").display().to_string();
    assert_eq!(
        w.read("uv.log"),
        format!(
            "venv --python 3.12 --relocatable {data}/venv.new\n\
             pip sync --python {data}/venv.new/bin/python --torch-backend cpu \
             --require-hashes {data}/venv.new/requirements.txt\n"
        )
    );
    let download = w.read("py.log");
    assert!(download.starts_with("-I -c "), "{download}");
    assert!(download.contains(&format!("Zyphra/ZONOS3-Mini-hf {REVISION}")));
    assert_eq!(
        w.read("env.log"),
        format!("{data}/hf {data}/hf/hub 1 unset 1\n")
    );
    let state: serde_json::Value =
        serde_json::from_str(&w.read("data/magic/voice/setup.json")).unwrap();
    assert_eq!(state["revision"], REVISION);
    assert_eq!(state["worker"].as_str().unwrap().len(), 64);
    let venv = w.p("data/magic/voice/venv");
    assert!(
        fs::read_to_string(venv.join("worker.py"))
            .unwrap()
            .contains("trust_remote_code")
    );
    assert!(
        fs::read_to_string(venv.join("requirements.txt"))
            .unwrap()
            .contains("--hash=sha256:")
    );
    assert!(!w.p("data/magic/voice/venv.new").exists());
    assert_eq!(mode(&w.p("data/magic/voice")), 0o700);
    assert_eq!(mode(&w.p("data/magic/voice/setup.json")), 0o600);

    // Up to date: nothing runs again without --force.
    let o = w.run(&["setup", "--yes"]);
    ok(&o);
    assert!(err(&o).contains("--force"), "{}", err(&o));
    assert_eq!(w.read("uv.log").lines().count(), 2);
    ok(&w.run(&["setup", "--yes", "--force"]));
    assert_eq!(w.read("uv.log").lines().count(), 4);
    assert!(venv.join("worker.py").exists());
    assert!(!w.p("data/magic/voice/venv.old").exists());
}

#[test]
fn setup_asks_with_sizes() {
    let w = W::new();
    fake_uv(&w);
    let o = w.run(&["setup"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(
        err(&o).contains("1 GB") && err(&o).contains("2.4 GB"),
        "{}",
        err(&o)
    );
    assert_eq!(w.read("uv.log"), "");
}

#[test]
fn failed_setup_keeps_the_old_environment() {
    let w = W::new();
    fake_uv(&w);
    ok(&w.run(&["setup", "--yes"]));
    let marker = w.file("data/magic/voice/venv/marker", b"old");
    let state = w.read("data/magic/voice/setup.json");
    for fail in ["fail-sync", "fail-download"] {
        let flag = w.file(fail, b"");
        let o = w.run(&["setup", "--yes", "--force"]);
        assert_eq!(code(&o), 1, "{}", err(&o));
        assert!(marker.exists(), "{fail}");
        assert_eq!(w.read("data/magic/voice/setup.json"), state);
        assert!(!w.p("data/magic/voice/venv.new").exists(), "{fail}");
        fs::remove_file(flag).unwrap();
    }
}

#[test]
fn setup_puts_back_an_environment_lost_in_a_swap() {
    let w = W::new();
    fake_uv(&w);
    ok(&w.run(&["setup", "--yes"]));
    assert!(w.read("env.log").ends_with(" 1\n"), "{}", w.read("env.log"));
    let (venv, old) = (
        w.p("data/magic/voice/venv"),
        w.p("data/magic/voice/venv.old"),
    );
    fs::rename(&venv, &old).unwrap();
    w.file("fail-sync", b"");
    assert_eq!(code(&w.run(&["setup", "--yes"])), 1);
    assert!(venv.join("worker.py").exists() && !old.exists());
}

/// Two paragraphs, two chunks.
const TEXT: &str = "This is the first part of the talk, and it is long enough.\n\n\
     And that is the second one, which is just a bit longer.";

/// A voice `me` with one sample per language in `langs`, and a worker that logs its
/// environment and requests. It speaks 15 bytes of text per second, except: `FAIL` is an error,
/// `ODD` is far too short with seed 1, and `SLOW` hangs while the file `slow` exists.
fn speaking(langs: &[&str]) -> W {
    let w = W::new();
    for (i, l) in langs.iter().enumerate() {
        w.file("good.wav", &wav(30 + i as u32, 8000));
        ok(&w.add("me", "good.wav", l));
    }
    fs::remove_file(w.p("ffmpeg.log")).unwrap();
    w.file(
        "loudnorm.txt",
        b"[Parsed_loudnorm_0 @ 0x1]\n{\n\"input_i\" : \"-20.50\",\n\"input_tp\" : \"-6.00\",\n\
          \"input_lra\" : \"0.00\",\n\"input_thresh\" : \"-30.60\",\n\"target_offset\" : \"0.10\"\n}\n",
    );
    // The size of `data` is open, so that the script can append any number of samples.
    let mut header = wav(0, 0);
    header[24..28].copy_from_slice(&44_100u32.to_le_bytes());
    header[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    w.file("header", &header);
    let tone: Vec<u8> = (0..44_100 * 20)
        .flat_map(|i| if i % 2 == 0 { 8000i16 } else { -8000 }.to_le_bytes())
        .collect();
    w.file("tone", &tone);
    let at = |n: &str| w.p(n).display().to_string();
    script(
        &w.p("worker"),
        &format!(
            "echo \"$HF_HUB_OFFLINE $HF_HUB_DISABLE_TELEMETRY\" >> {starts}\n\
             read -r l; printf '%s\\n' \"$l\" >> {begin}; echo '{{\"ready\":true}}'\n\
             while read -r l; do\n\
               printf '%s\\n' \"$l\" >> {log}\n\
               n=$(printf '%s' \"$l\" | sed 's/^{{\"n\":\\([0-9]*\\).*/\\1/')\n\
               t=$(printf '%s' \"$l\" | sed 's/.*\"text\":\"\\(.*\\)\",\"lang\".*/\\1/')\n\
               out=$(printf '%s' \"$l\" | sed 's/.*\"out\":\"\\(.*\\)\"}}$/\\1/')\n\
               bytes=$(( ${{#t}} * 5880 ))\n\
               case \"$l\" in\n\
                 *FAIL*) echo \"{{\\\"n\\\":$n,\\\"error\\\":\\\"boom\\\"}}\"; continue;;\n\
                 *ODD*'\"seed\":1,'*) bytes=5880;;\n\
                 *'\"seed\":2,'*) if [ -f {broken} ]; then echo \"{{\\\"n\\\":$n,\\\"error\\\":\\\"broken\\\"}}\"; continue; fi;;\n\
                 *SLOW*) if [ -f {slow} ]; then echo x > \"$out\"; echo $$ > {pid}; exec sleep 30; fi;;\n\
               esac\n\
               {{ cat {header}; head -c $bytes {tone}; }} > \"$out\"\n\
               echo \"{{\\\"n\\\":$n,\\\"seconds\\\":1.0}}\"\n\
             done",
            starts = at("starts.log"),
            begin = at("begin.log"),
            log = at("work.log"),
            slow = at("slow"),
            broken = at("broken"),
            pid = at("worker.pid"),
            header = at("header"),
            tone = at("tone"),
        ),
    );
    w
}

impl W {
    fn say_cmd(&self, args: &[&str]) -> Command {
        let mut c = self.cmd(&[&["say"], args].concat());
        c.env("MAGIC_VOICE_WORKER", self.p("worker"));
        c
    }

    fn say(&self, args: &[&str]) -> Output {
        self.say_cmd(args).output().unwrap()
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        let o = self.say(&[args, &["--json"]].concat());
        ok(&o);
        serde_json::from_str(&out(&o)).unwrap()
    }

    /// `(n, seed)` of every request so far.
    fn rendered(&self) -> Vec<(u64, u64)> {
        self.read("work.log")
            .lines()
            .map(|l| {
                let v: serde_json::Value = serde_json::from_str(l).unwrap();
                (v["n"].as_u64().unwrap(), v["seed"].as_u64().unwrap())
            })
            .collect()
    }

    fn starts(&self) -> usize {
        self.read("starts.log").lines().count()
    }

    /// Names in the chunk cache.
    fn chunk_files(&self) -> Vec<String> {
        fs::read_dir(self.p("cache/magic/voice/chunks"))
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    }
}

#[test]
fn second_run_spawns_no_worker() {
    let w = speaking(&["en"]);
    let o = w.say(&[TEXT, "-o", "talk.wav"]);
    ok(&o);
    assert_eq!(out(&o), "talk.wav\n");
    assert!(
        err(&o).contains("[1/2] 3.9s  This is the first part of the talk, and…"),
        "{}",
        err(&o)
    );
    assert_eq!(w.rendered(), [(1, 1), (2, 1)]);
    // Offline, one worker for all chunks, with the English sample.
    assert_eq!(w.read("starts.log"), "1 1\n");
    assert!(w.read("begin.log").contains("voices/me/en/sample.wav"));
    assert!(w.read("work.log").contains("\"lang\":\"en_us\""));
    let first = fs::read(w.p("talk.wav")).unwrap();
    // Two passes; the second one gets the measured values.
    let log = w.read("ffmpeg.log");
    let passes: Vec<&str> = log.lines().collect();
    assert_eq!(passes.len(), 2, "{log}");
    assert!(passes[0].contains("loudnorm=I=-16:TP=-1.5:LRA=11:print_format=json"));
    assert!(passes[1].contains(
        "loudnorm=I=-16:TP=-1.5:LRA=11:measured_I=-20.5:measured_TP=-6:measured_LRA=0.01:\
         measured_thresh=-30.6:offset=0.1:linear=true,aresample=48000 -ar 48000 -ac 1 \
         -c:a pcm_s16le"
    ));

    // Not even an installed worker is needed.
    let o = w.run(&["say", TEXT, "-o", "talk.wav"]);
    ok(&o);
    assert!(err(&o).contains("[2/2] cached"), "{}", err(&o));
    assert_eq!(w.starts(), 1);
    assert_eq!(fs::read(w.p("talk.wav")).unwrap(), first);

    // Private cache without leftovers.
    let cache = w.p("cache/magic/voice");
    assert_eq!(mode(&cache.join("chunks")), 0o700);
    let files = w.chunk_files();
    assert_eq!(files.len(), 2, "{files:?}");
    for f in &files {
        assert_eq!(mode(&cache.join("chunks").join(f)), 0o600);
    }
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);

    // An unreadable cached chunk is rendered again.
    fs::write(cache.join("chunks").join(&files[0]), "broken").unwrap();
    ok(&w.say(&[TEXT, "-o", "talk.wav"]));
    assert_eq!(w.rendered().len(), 3);
    assert_eq!(fs::read(w.p("talk.wav")).unwrap(), first);
}

#[test]
fn redo_renders_one_chunk_and_is_remembered() {
    let w = speaking(&["en"]);
    ok(&w.say(&[TEXT]));
    ok(&w.say(&[TEXT, "--redo", "2"]));
    assert_eq!(w.rendered(), [(1, 1), (2, 1), (2, 2)]);
    ok(&w.say(&[TEXT]));
    assert_eq!(w.rendered().len(), 3);
    for bad in ["0", "3", "1,3", "x"] {
        let o = w.say(&[TEXT, "--redo", bad]);
        assert_eq!(code(&o), 2, "{bad}: {}", err(&o));
    }
    // Without a worker no new take is remembered.
    assert_eq!(code(&w.run(&["say", TEXT, "--redo", "1"])), 3);
    ok(&w.say(&[TEXT]));
    assert_eq!(w.rendered().len(), 3);
}

#[test]
fn failed_redo_keeps_the_previous_take() {
    let w = speaking(&["en"]);
    ok(&w.say(&[TEXT, "-o", "talk.wav"]));
    w.file("broken", b"");
    assert_eq!(code(&w.say(&[TEXT, "--redo", "2"])), 1);
    ok(&w.say(&[TEXT, "-o", "talk.wav"]));
    assert_eq!(w.rendered(), [(1, 1), (2, 1), (2, 2)]);
}

#[test]
fn language_of_the_text_picks_the_sample() {
    let w = speaking(&["en", "de"]);
    let de = "Das ist der erste Teil, und ich habe ihn nicht geübt.";
    let v = w.json(&[de]);
    assert_eq!(v["lang"], "de");
    assert!(w.read("begin.log").contains("voices/me/de/sample.wav"));
    assert!(w.read("work.log").contains("\"lang\":\"de\""));
    // --lang wins; no evidence = the first language of the voice.
    assert_eq!(w.json(&[de, "--lang", "en"])["lang"], "en");
    assert_eq!(w.json(&["Berlin 2024, Hamburg 2025."])["lang"], "en");
    assert_eq!(code(&w.say(&[de, "--lang", "fr"])), 2);
}

#[test]
fn missing_language_sample_warns_and_uses_the_other() {
    let w = speaking(&["en"]);
    let o = w.say(&["Das ist der erste Teil, und ich habe ihn nicht geübt."]);
    ok(&o);
    assert!(
        err(&o).contains(
            "no German sample for \"me\": likeness will be lower, run magic voice add me --lang de"
        ),
        "{}",
        err(&o)
    );
    assert!(w.read("begin.log").contains("voices/me/en/sample.wav"));
    assert!(w.read("work.log").contains("\"lang\":\"de\""));
}

#[test]
fn failed_chunk_is_1_and_the_others_stay_cached() {
    let w = speaking(&["en"]);
    let text = "This is the first part, and it is a long enough one.\n\n\
                This is the second part, and it will FAIL for sure.\n\n\
                This is the last part, and the others have to stay.";
    let o = w.say(&[text, "-o", "talk.wav"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("boom") && err(&o).contains("chunk 2 failed"));
    assert_eq!(out(&o), "");
    assert!(!w.p("talk.wav").exists());
    assert_eq!(w.rendered(), [(1, 1), (2, 1), (3, 1)]);
    assert_eq!(w.chunk_files().len(), 2, "{:?}", w.chunk_files());
    assert_eq!(code(&w.say(&[text])), 1);
    assert_eq!(w.rendered()[3..], [(2, 1)]);
}

#[test]
fn odd_pace_is_retried_once_and_remembered() {
    let w = speaking(&["en"]);
    let text = "This is an ODD part of the talk.";
    let v = w.json(&[text]);
    assert_eq!(w.rendered(), [(1, 1), (1, 2)]);
    assert!(v["chunks"][0]["warning"].is_null(), "{v}");
    let v = w.json(&[text]);
    assert_eq!(v["chunks"][0]["cached"], true);
    assert_eq!(w.rendered().len(), 2);

    // Still odd: kept, with a warning, also from the cache.
    script(
        &w.p("worker"),
        &fs::read_to_string(w.p("worker"))
            .unwrap()
            .replace("*'\"seed\":1,'*", "*"),
    );
    let text = "This is another ODD part of the talk.";
    for runs in 0..2 {
        let o = w.say(&[text, "--json"]);
        ok(&o);
        assert!(err(&o).contains("--redo 1"), "{}", err(&o));
        let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
        assert!(v["chunks"][0]["warning"].is_string());
        assert_eq!(w.rendered().len(), 4, "{runs}");
    }
}

#[test]
fn a_worse_second_take_is_not_kept() {
    let w = speaking(&["en"]);
    let old = fs::read_to_string(w.p("worker")).unwrap();
    // The second take says nothing.
    script(
        &w.p("worker"),
        &old.replace("*FAIL*)", "*'\"seed\":2,'*) bytes=0;; *FAIL*)"),
    );
    let text = "This is an ODD part of the talk.";
    for _ in 0..2 {
        let v = w.json(&[text]);
        assert!(v["seconds"].as_f64().unwrap() > 0.0, "{v}");
        assert!(v["chunks"][0]["warning"].is_string(), "{v}");
    }
    assert_eq!(w.rendered(), [(1, 1), (1, 2)]);
}

#[test]
fn killed_worker_hints_at_memory_and_unclear_language_is_said() {
    let w = speaking(&["en", "de"]);
    script(&w.p("worker"), "read -r l\nkill -9 $$");
    let o = w.say(&["Hallo zusammen!"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("memory"), "{}", err(&o));
    assert!(err(&o).contains("--lang de"), "{}", err(&o));
}

#[test]
fn json_shape_and_default_names() {
    let w = speaking(&["en"]);
    let v = w.json(&[TEXT]);
    assert_eq!(v["path"], "./this-is-the-first-part.wav");
    assert_eq!(
        (v["voice"].as_str(), v["lang"].as_str()),
        (Some("me"), Some("en"))
    );
    // Both chunks and the paragraph pause; the odd byte count of the fake is cut.
    let c = &v["chunks"];
    assert_eq!(c.as_array().unwrap().len(), 2);
    let sum = c[0]["seconds"].as_f64().unwrap() + c[1]["seconds"].as_f64().unwrap() + 0.7;
    assert!((v["seconds"].as_f64().unwrap() - sum).abs() < 0.03, "{v}");
    assert_eq!(c[1]["n"], 2);
    assert_eq!(
        c[1]["text"],
        "And that is the second one, which is just a bit longer."
    );
    assert_eq!(c[1]["cached"], false);
    assert!(c[1].as_object().unwrap().contains_key("warning"));
    // Never overwritten.
    let v = w.json(&[TEXT]);
    assert_eq!(v["path"], "./this-is-the-first-part-2.wav");
    assert_eq!(v["chunks"][0]["cached"], true);
    assert!(w.p("this-is-the-first-part.wav").exists());
}

#[test]
fn text_from_stdin_and_markdown_files() {
    let w = speaking(&["en"]);
    for args in [&["-o", "a.wav"][..], &["-", "-o", "a.wav"]] {
        let mut child = w
            .say_cmd(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(TEXT.as_bytes())
            .unwrap();
        ok(&child.wait_with_output().unwrap());
    }
    assert_eq!(w.rendered().len(), 2);

    // Code, emoji and rules are skipped; the characters the model rejects are gone.
    w.file(
        "talk.md",
        "\u{feff}# The *title* of this talk\n\n```sh\nrm -rf x\n```\n\n🎉 🎊\n\n---\n\n\
         See the [docs\u{e000} of it](https://example.com/x), they are all here for you to read.\u{e001}\n"
            .as_bytes(),
    );
    let v = w.json(&["-f", "talk.md"]);
    let texts: Vec<&str> = v["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        ["The title of this talk. See the docs of it, they are all here for you to read."]
    );
}

#[test]
fn say_fails_before_rendering() {
    let w = speaking(&["en"]);
    fs::create_dir(w.p("dir")).unwrap();
    for (args, status, why) in [
        (&[TEXT, "-o", "no/talk.wav"][..], 1, "no: no such directory"),
        (&[TEXT, "-o", "dir"], 1, "not a regular file"),
        (&[TEXT, "-f", "good.wav"], 2, ""),
        (&["-f", "missing.txt"], 1, "missing.txt"),
        (&["🎉 ..."], 2, "nothing to say"),
        (&["good.wav"], 2, "-f"),
        (&[TEXT, "-o", "talk.mp3"], 2, ".wav"),
        (&[TEXT, "--speed", "3"], 2, "0.5 to 2"),
        (&[TEXT, "--voice", "you"], 3, "magic voice add"),
        (&[TEXT, "--voice", "../me"], 2, ""),
    ] {
        let o = w.say(args);
        assert_eq!(code(&o), status, "{args:?}: {}", err(&o));
        assert!(err(&o).contains(why), "{args:?}: {}", err(&o));
        assert_eq!(out(&o), "");
    }
    // The current directory, when the file is named after the text.
    let o = w.say_cmd(&[TEXT]).current_dir("/proc").output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    // The input is not overwritten, also not through a link.
    w.file("in.txt", TEXT.as_bytes());
    std::os::unix::fs::symlink("in.txt", w.p("link.wav")).unwrap();
    for (out_file, why) in [("in.txt", ".wav"), ("link.wav", "input file")] {
        let o = w.say(&["-f", "in.txt", "-o", out_file]);
        assert_eq!(code(&o), 2, "{out_file}: {}", err(&o));
        assert!(err(&o).contains(why), "{}", err(&o));
    }
    assert_eq!(w.read("in.txt"), TEXT);
    assert_eq!(w.starts(), 0);
    let o = w.run(&["say", TEXT]);
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(err(&o).contains("magic voice setup"), "{}", err(&o));
}

#[test]
fn interrupted_say_stops_the_worker_and_keeps_finished_chunks() {
    let w = speaking(&["en"]);
    w.file("slow", b"");
    let text = "This is the first part, and it is a long enough one.\n\n\
                This is the SLOW part, and it is stopped by a signal.";
    let mut child = w
        .say_cmd(&[text, "-o", "talk.wav"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for(|| w.read("worker.pid").ends_with('\n'));
    assert!(w.chunk_files().iter().any(|f| f.ends_with(".part")));
    let kill = |sig: &str, pid: &str| {
        Command::new("kill")
            .args([sig, pid])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(kill("-INT", &child.id().to_string()));
    wait_for(|| child.try_wait().unwrap().is_some());
    let o = child.wait_with_output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("interrupted"), "{}", err(&o));
    assert!(!kill("-0", w.read("worker.pid").trim()));
    assert!(!w.p("talk.wav").exists());
    let files = w.chunk_files();
    assert!(files.len() == 1 && files[0].ends_with(".wav"), "{files:?}");

    fs::remove_file(w.p("slow")).unwrap();
    ok(&w.say(&[text, "-o", "talk.wav"]));
    assert_eq!(w.rendered(), [(1, 1), (2, 1), (2, 1)]);
}

#[test]
fn re_added_voice_and_other_settings_miss_the_cache() {
    let w = speaking(&["en"]);
    ok(&w.say(&[TEXT]));
    ok(&w.say(&[TEXT, "--speed", "1.2"]));
    assert_eq!(w.rendered().len(), 4);
    assert!(w.read("work.log").contains("\"speed\":1.2"));
    w.file("new.wav", &wav(40, 6000));
    ok(&w.run(&["add", "me", "new.wav", "--lang", "en", "--yes", "--force"]));
    ok(&w.say(&[TEXT]));
    assert_eq!(w.rendered().len(), 6);
}

#[test]
fn setup_without_uv_says_how_to_install_it() {
    let w = W::new();
    let o = w
        .cmd(&["setup", "--yes"])
        .env("PATH", w.p("empty"))
        .output()
        .unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(
        err(&o).contains("https://docs.astral.sh/uv/"),
        "{}",
        err(&o)
    );
}

#[test]
fn doctor_shows_the_section_once_used() {
    let w = W::new();
    let doctor = || {
        let mut c = w.cmd(&[]);
        let envs: Vec<_> = c
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_owned(), v?.to_owned())))
            .collect();
        c = Command::new(env!("CARGO_BIN_EXE_magic"));
        out(&c.arg("doctor").env_clear().envs(envs).output().unwrap())
    };
    assert!(!doctor().contains("vo (voice)"));
    ok(&w.add("me", "good.wav", "en"));
    let shown = doctor();
    assert!(shown.contains("vo (voice)"), "{shown}");
    assert!(shown.contains("voices: 1, default: me"), "{shown}");
    assert!(shown.contains("magic voice setup"), "{shown}");
}
