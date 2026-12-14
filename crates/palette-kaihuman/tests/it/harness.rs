//! Runs `plugin::serve` in-process over pipes (owner T4.1; shared by every task's tests).
//!
//! `Plugin::start(setup)` → `send(json)` host lines, `next()` / `until_terminal(id)` read
//! plugin messages. `Kit` = temp XDG dirs + fake GitHub + a repo choice + token, ready to build a
//! `Setup` with the real mode table or a custom one.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use palette_core::proto::{self, PluginMsg};
use palette_kaihuman::auth::token::{MemStore, SecretStore};
use palette_kaihuman::config::{Env, Settings};
use palette_kaihuman::plugin::{self, KMode, Setup};
use tempfile::TempDir;

use crate::fake_github::FakeGithub;

pub const REPO: &str = "o/r";
pub const TOKEN: &str = "t0k";

pub struct Plugin {
    input: Mutex<Option<std::io::PipeWriter>>,
    rx: Receiver<PluginMsg>,
    done: Receiver<i32>,
}

impl Plugin {
    pub fn start(setup: Setup) -> Self {
        let (in_r, in_w) = std::io::pipe().unwrap();
        let (out_r, out_w) = std::io::pipe().unwrap();
        let (dtx, done) = channel();
        std::thread::spawn(move || {
            let code = plugin::serve(BufReader::new(in_r), out_w, setup);
            let _ = dtx.send(code);
        });
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out_r).lines() {
                let Ok(line) = line else { return };
                let msg = proto::decode_plugin(&line)
                    .unwrap_or_else(|e| panic!("plugin wrote a bad line {line:?}: {e}"));
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
        Plugin {
            input: Mutex::new(Some(in_w)),
            rx,
            done,
        }
    }

    /// Sends one host line (a JSON value).
    pub fn send(&self, v: serde_json::Value) {
        let mut g = self.input.lock().unwrap();
        let w = g.as_mut().expect("input closed");
        writeln!(w, "{v}").unwrap();
        w.flush().unwrap();
    }

    /// `hello` and the `ready` answer.
    pub fn hello(&self, caps: &[&str]) -> PluginMsg {
        self.send(serde_json::json!({
            "type": "hello", "v": 1, "host": "magic-palette/test", "locale": "en",
            "dirs": {"config": "/c", "data": "/d", "state": "/s", "cache": "/k"},
            "caps": caps,
        }));
        let m = self.next();
        assert!(matches!(m, PluginMsg::Ready { v: 1, .. }), "{m:?}");
        m
    }

    pub fn next(&self) -> PluginMsg {
        self.next_within(5_000)
            .expect("no message from the plugin within 5 s")
    }

    pub fn next_within(&self, ms: u64) -> Option<PluginMsg> {
        self.rx.recv_timeout(Duration::from_millis(ms)).ok()
    }

    /// Every message up to and including the terminal one for `id` (others interleaved too).
    pub fn until_terminal(&self, id: u64) -> Vec<PluginMsg> {
        let mut seen = vec![];
        loop {
            let m = self.next();
            let end = m.id() == Some(id) && m.is_terminal();
            seen.push(m);
            if end {
                return seen;
            }
        }
    }

    /// Sends a request and collects until its terminal message.
    pub fn ask(&self, v: serde_json::Value) -> Vec<PluginMsg> {
        let id = v["id"].as_u64().expect("request needs an id");
        self.send(v);
        self.until_terminal(id)
    }

    /// Closes stdin (EOF) and waits for the exit code.
    pub fn close(&self) -> i32 {
        self.input.lock().unwrap().take();
        self.done
            .recv_timeout(Duration::from_secs(10))
            .expect("plugin did not exit")
    }

    /// Sends `shutdown` and waits for the exit code.
    pub fn shutdown(&self) -> i32 {
        self.send(serde_json::json!({"type": "shutdown"}));
        self.done
            .recv_timeout(Duration::from_secs(10))
            .expect("plugin did not exit")
    }
}

/// Fixed or stepped test clock (ms).
#[derive(Clone, Default)]
pub struct Clock(pub Arc<AtomicU64>);

impl Clock {
    pub fn at(ms: u64) -> Self {
        Clock(Arc::new(AtomicU64::new(ms)))
    }
    pub fn set(&self, ms: u64) {
        self.0.store(ms, Ordering::Relaxed);
    }
    pub fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::Relaxed);
    }
    pub fn now(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
    pub fn func(&self) -> Arc<dyn Fn() -> u64 + Send + Sync> {
        let c = self.0.clone();
        Arc::new(move || c.load(Ordering::Relaxed))
    }
}

/// Temp XDG dirs, a fake GitHub with repo [`REPO`] and token [`TOKEN`], the repo chosen.
pub struct Kit {
    pub dir: TempDir,
    pub gh: FakeGithub,
    pub env: Env,
    pub secrets: Arc<MemStore>,
    pub clock: Clock,
}

impl Kit {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let gh = FakeGithub::start(REPO, TOKEN);
        let mut env = Env::under(dir.path(), &gh.api());
        env.token = Some(TOKEN.into());
        let mut s = Settings::default();
        s.use_repo(REPO, 1);
        s.save(&env).unwrap();
        Kit {
            dir,
            gh,
            env,
            secrets: Arc::new(MemStore::default()),
            clock: Clock::at(1_700_000_000_000),
        }
    }

    /// The real mode table.
    pub fn setup(&self) -> Setup {
        self.setup_with(plugin::modes_table())
    }

    pub fn setup_with(&self, modes: Vec<(&'static str, Box<dyn KMode>)>) -> Setup {
        let secrets: Arc<dyn SecretStore> = self.secrets.clone();
        Setup {
            env: self.env.clone(),
            secrets,
            clock: self.clock.func(),
            modes,
            contribute: Box::new(palette_kaihuman::modes::contribute::ready),
            cli: Box::new(palette_kaihuman::cli::run),
        }
    }

    /// A `Cx` writing into a buffer (for calling mode functions directly).
    pub fn cx(&self) -> (plugin::Cx, Arc<Mutex<Vec<u8>>>) {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let out = plugin::Out::new(SharedBuf(buf.clone()));
        let secrets: Arc<dyn SecretStore> = self.secrets.clone();
        let cx = plugin::Cx::new(self.env.clone(), secrets, self.clock.func(), out);
        (cx, buf)
    }
}

/// A `Write` into a shared buffer.
pub struct SharedBuf(pub Arc<Mutex<Vec<u8>>>);

impl Write for SharedBuf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Decoded messages in a [`SharedBuf`].
pub fn messages(buf: &Arc<Mutex<Vec<u8>>>) -> Vec<PluginMsg> {
    let text = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    text.lines()
        .map(|l| proto::decode_plugin(l).unwrap())
        .collect()
}
