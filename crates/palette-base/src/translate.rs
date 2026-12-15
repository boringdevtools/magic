//! Built-in mode `t`: translate with DeepL.
//!
//! Port of REF `palette/translate.ts` + `desktop-palette/src-tauri/src/{translate,config}.rs`.
//! Translates only on Enter (the mode is `submit`); one request per target language. Empty query =
//! the last 20 texts and the "Set the DeepL API key…" row. Key chain: `DEEPL_AUTH_KEY` >
//! `<config>/envvars/deepl.env` > keyring (via [`KeyStore`]; the daemon wires the real keyring).
//! `MAGIC_PALETTE_DEEPL_URL` replaces the endpoint (tests, proxies).
//!
//! Owner: T2.6 (docs/plans/palette-3-plan.md).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::paths::Env;
use palette_core::proto::{Effect, Item, PromptStep, StepKind};

/// Every typed text is offered in these, minus the language it is already in.
pub const TARGETS: [&str; 2] = ["EN-US", "DE"];
/// How many translated texts are kept to offer again.
pub const HISTORY_LIMIT: usize = 20;

const SET_KEY: &str = "set-key";
const SET_KEY_SAVE: &str = "set-key-save";

/// DeepL's target languages: only these read as a `fr:` prefix.
const DEEPL_TARGETS: &[&str] = &[
    "AR", "BG", "CS", "DA", "DE", "EL", "EN", "EN-GB", "EN-US", "ES", "ET", "FI", "FR", "HU", "ID",
    "IT", "JA", "KO", "LT", "LV", "NB", "NL", "PL", "PT", "PT-BR", "PT-PT", "RO", "RU", "SK", "SL",
    "SV", "TR", "UK", "ZH", "ZH-HANS", "ZH-HANT",
];

/// `fr: bonjour` asks for French only; anything else goes into every default target.
pub fn parse_query(query: &str) -> (String, Vec<String>) {
    let q = query.trim();
    if let Some((code, rest)) = split_code(q) {
        let code = code.to_ascii_uppercase();
        if DEEPL_TARGETS.contains(&code.as_str()) {
            return (rest.trim().to_string(), vec![code]);
        }
    }
    (
        q.to_string(),
        TARGETS.iter().map(|t| t.to_string()).collect(),
    )
}

/// `^([a-z]{2}(?:-[a-z]{2,4})?):\s*(.+)$` (case-insensitive, dot matches newline).
fn split_code(q: &str) -> Option<(&str, &str)> {
    let b = q.as_bytes();
    let letters = |from: usize| {
        b[from..]
            .iter()
            .take_while(|c| c.is_ascii_alphabetic())
            .count()
    };
    if letters(0) < 2 {
        return None;
    }
    let mut end = 2;
    if b.get(2) == Some(&b'-') {
        let n = letters(3);
        if !(2..=4).contains(&n) {
            return None;
        }
        end = 3 + n;
    } else if letters(0) != 2 {
        return None;
    }
    if b.get(end) != Some(&b':') {
        return None;
    }
    let rest = q[end + 1..].trim_start();
    (!rest.is_empty()).then(|| (&q[..end], rest))
}

/// One answer for one target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translation {
    pub target: String,
    pub text: String,
    pub detected_source: String,
}

fn language(code: &str) -> String {
    code.split('-').next().unwrap_or("").to_ascii_uppercase()
}

/// Drops the translation into the language the text is already in; if nothing is left, keeps all.
pub fn useful(translations: Vec<Translation>) -> Vec<Translation> {
    let keep: Vec<Translation> = translations
        .iter()
        .filter(|t| language(&t.target) != language(&t.detected_source))
        .cloned()
        .collect();
    if keep.is_empty() { translations } else { keep }
}

/// Newest first, each text once, trimmed, capped.
pub fn with_text(history: Vec<String>, text: &str) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return history;
    }
    std::iter::once(text.to_string())
        .chain(history.into_iter().filter(|e| e != text))
        .take(HISTORY_LIMIT)
        .collect()
}

/// DeepL's free keys end in `:fx` and only work against the free endpoint.
pub fn endpoint(key: &str) -> &'static str {
    if key.ends_with(":fx") {
        "https://api-free.deepl.com/v2/translate"
    } else {
        "https://api.deepl.com/v2/translate"
    }
}

fn status_error(status: u16) -> String {
    match status {
        403 => "DeepL rejected the API key — set it again with “Set the DeepL API key…”".into(),
        456 => "The DeepL quota for this month is used up".into(),
        429 => "DeepL is rate limiting — try again in a moment".into(),
        s => format!("DeepL answered {s}"),
    }
}

fn parse_body(target: &str, body: &str) -> Result<Translation, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("DeepL sent an unreadable answer: {e}"))?;
    let first = v
        .get("translations")
        .and_then(|t| t.get(0))
        .ok_or("DeepL sent no translation back")?;
    let field = |k: &str| first.get(k).and_then(|x| x.as_str()).map(String::from);
    match (field("text"), field("detected_source_language")) {
        (Some(text), Some(detected_source)) => Ok(Translation {
            target: target.into(),
            text,
            detected_source,
        }),
        _ => Err("DeepL sent an unreadable answer: missing fields".into()),
    }
}

/// `NAME=value` lines of an env file; first matching name wins, last assignment of it wins.
pub fn env_file_value(text: &str, names: &[&str]) -> Option<String> {
    let assignments: Vec<(&str, &str)> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.strip_prefix("export ").unwrap_or(l))
        .filter_map(|l| l.split_once('='))
        .map(|(n, v)| (n.trim(), v.trim()))
        .collect();
    names.iter().find_map(|wanted| {
        let (_, raw) = assignments.iter().rev().find(|(n, _)| n == wanted)?;
        let value = match raw.chars().next() {
            Some(q @ ('"' | '\'')) => raw[1..].split(q).next().unwrap_or_default(),
            _ => raw.split(" #").next().unwrap_or_default().trim(),
        };
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// The keyring slot behind "Set the DeepL API key…": written by the `secret_set` effect (service
/// `magic-palette/translate`, user `deepl-api-key`); kaihuman's entry is read through the same name.
pub trait KeyStore: Send + Sync {
    /// `Ok(None)` = no entry.
    fn get(&self) -> Result<Option<String>, String>;
    /// Drop a cached lookup (the key was just written by the `secret_set` effect).
    fn invalidate(&self) {}
}

/// No keyring wired (headless, tests): reads nothing.
pub struct NoKeyring;

impl KeyStore for NoKeyring {
    fn get(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
}

/// The OS keyring through [`palette_core::fx::secret`] (feature `keyring`; `magic` builds without it).
/// Reads `magic-palette/translate`/`deepl-api-key`, then kaihuman's `kaihuman-palette` / `lifosy-palette`
/// entries only while ours is absent; writes only ours, so an empty value ("forget") also hides
/// the old entries. A keyring that cannot be reached (no Secret Service) counts as no key, so the
/// mode shows the setup hint. One lookup per daemon run; `set` updates the cached value.
pub struct OsKeys {
    store: fn() -> Option<Box<dyn palette_core::fx::secret::SecretStore>>,
    cache: std::sync::Mutex<Option<Option<String>>>,
}

const KEY_USER: &str = "deepl-api-key";
const KEY_SERVICES: &[&str] = &[
    "magic-palette/translate",
    "kaihuman-palette",
    "lifosy-palette",
];

impl OsKeys {
    pub fn new(store: fn() -> Option<Box<dyn palette_core::fx::secret::SecretStore>>) -> OsKeys {
        OsKeys {
            store,
            cache: std::sync::Mutex::new(None),
        }
    }

    fn lookup(&self) -> Option<String> {
        let store = (self.store)()?;
        for (i, svc) in KEY_SERVICES.iter().enumerate() {
            match store.get(svc, KEY_USER) {
                // Ours, even empty, decides; the old palette's entries only fill in for none.
                Ok(Some(v)) if i == 0 => {
                    return Some(v.trim().to_string()).filter(|v| !v.is_empty());
                }
                Ok(Some(v)) if !v.trim().is_empty() => return Some(v.trim().to_string()),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
        None
    }
}

impl KeyStore for OsKeys {
    fn get(&self) -> Result<Option<String>, String> {
        let mut c = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if c.is_none() {
            *c = Some(self.lookup());
        }
        Ok(c.clone().flatten())
    }

    fn invalidate(&self) {
        *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// The mock (`MAGIC_PALETTE_MOCK` set and non-empty) must never touch the real keyring.
pub(crate) fn os_keyring_allowed(mock_env: Option<&str>) -> bool {
    mock_env.is_none_or(str::is_empty)
}

/// The real keyring when this build has one, else [`NoKeyring`].
fn default_keys() -> Arc<dyn KeyStore> {
    if os_keyring_allowed(std::env::var("MAGIC_PALETTE_MOCK").ok().as_deref())
        && palette_core::fx::secret::os_store().is_some()
    {
        Arc::new(OsKeys::new(palette_core::fx::secret::os_store))
    } else {
        Arc::new(NoKeyring)
    }
}

/// Everything the mode reads from outside, injectable.
#[derive(Clone)]
pub struct Cfg {
    /// `DEEPL_AUTH_KEY` from the environment.
    pub env_key: Option<String>,
    pub env_file: PathBuf,
    pub history_file: PathBuf,
    /// Replaces the endpoint (`MAGIC_PALETTE_DEEPL_URL`).
    pub url: Option<String>,
    pub keys: Arc<dyn KeyStore>,
}

impl Cfg {
    fn from_ctx(ctx: &Ctx) -> Cfg {
        let env = Env::from_env();
        let config = match env.config.as_deref() {
            Some(c) => PathBuf::from(c),
            None => PathBuf::from(env.home.as_deref().unwrap_or(".")).join(".config"),
        };
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Cfg {
            env_key: var("DEEPL_AUTH_KEY"),
            env_file: config.join("envvars/deepl.env"),
            history_file: ctx.paths.state.join("translations.json"),
            url: var("MAGIC_PALETTE_DEEPL_URL"),
            keys: default_keys(),
        }
    }

    /// Looked up on every translation, so an edited file needs no restart.
    pub fn key(&self) -> Result<String, String> {
        if let Some(k) = &self.env_key {
            return Ok(k.clone());
        }
        if let Some(k) = std::fs::read_to_string(&self.env_file)
            .ok()
            .and_then(|t| env_file_value(&t, &["DEEPL_AUTH_KEY", "DEEPL_API_KEY"]))
        {
            return Ok(k);
        }
        match self.keys.get() {
            Ok(Some(k)) => Ok(k),
            Ok(None) => Err(format!(
                "No DeepL API key yet — put DEEPL_AUTH_KEY=… in {}, or run “Set the DeepL API key…”",
                self.env_file.display()
            )),
            Err(e) => Err(format!(
                "Could not read the DeepL key from the keyring ({e})"
            )),
        }
    }

    fn history(&self) -> Vec<String> {
        std::fs::read_to_string(&self.history_file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn remember(&self, text: &str) -> Result<(), String> {
        let texts = with_text(self.history(), text);
        write_atomic(
            &self.history_file,
            &serde_json::to_vec(&texts).map_err(|e| e.to_string())?,
        )
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or("no parent dir")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// One request per target (DeepL takes one target language per call).
pub fn translate(
    url: Option<&str>,
    key: &str,
    text: &str,
    targets: &[String],
) -> Result<Vec<Translation>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into();
    let url = url.unwrap_or_else(|| endpoint(key));
    let mut out = Vec::with_capacity(targets.len());
    for target in targets {
        let body = json!({ "text": [text], "target_lang": target }).to_string();
        let mut resp = agent
            .post(url)
            .header("Authorization", format!("DeepL-Auth-Key {key}"))
            .header("Content-Type", "application/json")
            .send(body)
            .map_err(|e| format!("Could not reach DeepL: {e}"))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(status_error(status));
        }
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("Could not reach DeepL: {e}"))?;
        out.push(parse_body(target, &text)?);
    }
    Ok(out)
}

pub struct Translate {
    meta: ModeMeta,
    cfg: Cfg,
}

impl Translate {
    pub fn with_cfg(meta: ModeMeta, cfg: Cfg) -> Translate {
        Translate { meta, cfg }
    }

    fn idle_items(&self) -> Vec<Item> {
        let mut items: Vec<Item> = self
            .cfg
            .history()
            .into_iter()
            .map(|t| Item {
                section: Some("Recent".into()),
                subtitle: Some("⏎ translate again".into()),
                ..Item::new(format!("h:{t}"), t)
            })
            .collect();
        let mut set = Item::new(SET_KEY, "Set the DeepL API key…");
        set.subtitle = Some(
            "For >t translations — free keys at deepl.com/pro-api; empty forgets the key".into(),
        );
        items.push(set);
        items
    }
}

impl Mode for Translate {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let (text, targets) = parse_query(&q.text);
        if text.is_empty() {
            sink.items(self.idle_items());
            return;
        }
        let key = match self.cfg.key() {
            Ok(k) => k,
            Err(e) => return sink.error(e),
        };
        let cfg = self.cfg.clone();
        let typed = q.text.clone();
        std::thread::spawn(move || {
            match translate(cfg.url.as_deref(), &key, &text, &targets) {
                Ok(all) => {
                    // Kept as typed, `fr:` and all, so choosing it again asks for the same languages.
                    let _ = cfg.remember(&typed);
                    let items = useful(all)
                        .into_iter()
                        .map(|t| {
                            let mut i = Item::new(format!("translation:{}", t.target), &t.text);
                            i.subtitle =
                                Some(format!("{} → {} · ⏎ copies", t.detected_source, t.target));
                            i.copy = Some(t.text);
                            i.score = Some(0.0);
                            i
                        })
                        .collect();
                    sink.items(items);
                }
                Err(e) => sink.error(e),
            }
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let item = a.item.as_deref().unwrap_or("");
        match (a.action.as_str(), item) {
            (SET_KEY_SAVE, _) => {
                let key = a.inputs.get("key").map_or("", |k| k.trim());
                self.cfg.keys.invalidate();
                // The host stores it (keyring `magic-palette/translate`, user `deepl-api-key`).
                sink.effect(Effect::SecretSet {
                    name: KEY_USER.into(),
                    label: "DeepL API key".into(),
                    value: Some(key.to_string()),
                });
                sink.done(Some(
                    if key.is_empty() {
                        "Forgot the DeepL API key"
                    } else {
                        "Saved the DeepL API key"
                    }
                    .into(),
                ));
            }
            (_, SET_KEY) => sink.prompt(
                "Set the DeepL API key",
                SET_KEY_SAVE,
                None,
                vec![PromptStep {
                    name: "key".into(),
                    label: "DeepL API key".into(),
                    kind: StepKind::Masked,
                    placeholder: Some("empty forgets the key".into()),
                    value: None,
                    choices: Vec::new(),
                    word: None,
                }],
            ),
            (_, h) if h.starts_with("h:") => {
                sink.effect(Effect::SetQuery {
                    text: h[2..].to_string(),
                });
                sink.done(None);
            }
            _ => sink.done(None),
        }
    }
}

/// Registry constructor (signature frozen).
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    let cfg = Cfg::from_ctx(&ctx);
    Box::new(Translate::with_cfg(ctx.meta, cfg))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpListener;
    use std::sync::Mutex;

    use super::*;
    use palette_core::modes::Answer;
    use palette_core::proto::PluginMsg;

    fn t(target: &str, src: &str) -> Translation {
        Translation {
            target: target.into(),
            text: format!("{target} text"),
            detected_source: src.into(),
        }
    }

    #[test]
    fn mock_env_never_uses_the_os_keyring() {
        assert!(os_keyring_allowed(None));
        assert!(os_keyring_allowed(Some("")));
        assert!(!os_keyring_allowed(Some("1")));
    }

    #[test]
    fn os_keys_forget_hides_the_old_palette_entry_and_errors_are_no_key() {
        use palette_core::fx::secret::SecretStore;
        use std::collections::HashMap;
        static MEM: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
        static FAIL: Mutex<bool> = Mutex::new(false);
        struct Mem;
        impl SecretStore for Mem {
            fn get(&self, s: &str, _u: &str) -> Result<Option<String>, String> {
                if *FAIL.lock().unwrap() {
                    return Err("no Secret Service".into());
                }
                Ok(MEM.lock().unwrap().get_or_insert_default().get(s).cloned())
            }
            fn set(&self, s: &str, _u: &str, v: &str) -> Result<(), String> {
                MEM.lock()
                    .unwrap()
                    .get_or_insert_default()
                    .insert(s.into(), v.into());
                Ok(())
            }
        }
        fn mem() -> Option<Box<dyn SecretStore>> {
            Some(Box::new(Mem))
        }
        MEM.lock()
            .unwrap()
            .get_or_insert_default()
            .insert("kaihuman-palette".into(), "old".into());
        assert_eq!(OsKeys::new(mem).get(), Ok(Some("old".into())));
        let k = OsKeys::new(mem);
        mem()
            .unwrap()
            .set("magic-palette/translate", KEY_USER, "")
            .unwrap();
        k.invalidate();
        assert_eq!(k.get(), Ok(None));
        assert_eq!(
            OsKeys::new(mem).get(),
            Ok(None),
            "forgotten for a new run too"
        );
        mem()
            .unwrap()
            .set("magic-palette/translate", KEY_USER, " new ")
            .unwrap();
        k.invalidate();
        assert_eq!(k.get(), Ok(Some("new".into())));
        *FAIL.lock().unwrap() = true;
        assert_eq!(OsKeys::new(mem).get(), Ok(None));
    }

    #[test]
    fn parse_query_cases() {
        let all: Vec<String> = TARGETS.iter().map(|s| s.to_string()).collect();
        assert_eq!(
            parse_query("  Guten Morgen "),
            ("Guten Morgen".into(), all.clone())
        );
        assert_eq!(
            parse_query("fr: good morning"),
            ("good morning".into(), vec!["FR".into()])
        );
        assert_eq!(
            parse_query("pt-br:bom dia"),
            ("bom dia".into(), vec!["PT-BR".into()])
        );
        assert_eq!(parse_query("re: the offer").0, "re: the offer");
        assert_eq!(parse_query("re: the offer").1, all);
        assert_eq!(parse_query("de:").0, "de:");
        assert_eq!(parse_query("DE: a\nb"), ("a\nb".into(), vec!["DE".into()]));
        assert_eq!(parse_query("english: x").0, "english: x");
    }

    #[test]
    fn useful_cases() {
        assert_eq!(
            useful(vec![t("EN-US", "DE"), t("DE", "DE")]),
            vec![t("EN-US", "DE")]
        );
        assert_eq!(useful(vec![t("EN-GB", "EN")]), vec![t("EN-GB", "EN")]);
    }

    #[test]
    fn history_cases() {
        let h = vec!["a".to_string(), "b".to_string()];
        assert_eq!(with_text(h.clone(), " b "), vec!["b", "a"]);
        assert_eq!(with_text(vec!["a".into()], "   "), vec!["a"]);
        let full: Vec<String> = (0..HISTORY_LIMIT).map(|i| format!("t{i}")).collect();
        let next = with_text(full, "new");
        assert_eq!(next.len(), 20);
        assert_eq!(next[0], "new");
        assert!(!next.contains(&"t19".to_string()));
    }

    #[test]
    fn endpoint_and_errors() {
        assert_eq!(
            endpoint("abc:fx"),
            "https://api-free.deepl.com/v2/translate"
        );
        assert_eq!(endpoint("abc"), "https://api.deepl.com/v2/translate");
        assert!(status_error(403).contains("rejected the API key"));
        assert!(status_error(456).contains("quota"));
        assert_eq!(status_error(500), "DeepL answered 500");
        let ok = r#"{"translations":[{"detected_source_language":"DE","text":"Hello"}]}"#;
        assert_eq!(parse_body("EN-US", ok).unwrap().text, "Hello");
        assert_eq!(
            parse_body("EN-US", r#"{"translations":[]}"#).unwrap_err(),
            "DeepL sent no translation back"
        );
    }

    #[test]
    fn env_file_cases() {
        let n = ["DEEPL_AUTH_KEY", "DEEPL_API_KEY"];
        assert_eq!(
            env_file_value("DEEPL_AUTH_KEY=abc:fx\n", &n).as_deref(),
            Some("abc:fx")
        );
        assert_eq!(
            env_file_value("# key\nexport DEEPL_AUTH_KEY=\"a b:fx\"  # note\n", &n).as_deref(),
            Some("a b:fx")
        );
        assert_eq!(
            env_file_value(
                "DEEPL_API_KEY='x' \nDEEPL_AUTH_KEY=old\nDEEPL_AUTH_KEY=new # c",
                &n
            )
            .as_deref(),
            Some("new")
        );
        assert_eq!(
            env_file_value("DEEPL_API_KEY=only", &n).as_deref(),
            Some("only")
        );
        assert_eq!(
            env_file_value("# DEEPL_AUTH_KEY=x\nDEEPL_AUTH_KEY=\nDEEPL_AUTH_KEYS=x", &n),
            None
        );
    }

    /// Fake DeepL: answers every request; records (auth header, body).
    type Seen = Arc<Mutex<Vec<(String, String)>>>;

    fn fake(status: u16, reply: &'static str) -> (String, Seen) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v2/translate", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut c) = conn else { break };
                let mut r = BufReader::new(c.try_clone().unwrap());
                let (mut auth, mut len) = (String::new(), 0usize);
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    let low = line.to_ascii_lowercase();
                    if let Some(v) = low.strip_prefix("authorization:") {
                        auth = line[line.len() - v.len()..].trim().to_string();
                    }
                    if let Some(v) = low.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                s2.lock()
                    .unwrap()
                    .push((auth, String::from_utf8(body).unwrap()));
                let _ = write!(
                    c,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        (url, seen)
    }

    fn mode(dir: &Path, url: Option<String>, key: Option<&str>) -> Translate {
        let cfg = Cfg {
            env_key: key.map(String::from),
            env_file: dir.join("envvars/deepl.env"),
            history_file: dir.join("state/translations.json"),
            url,
            keys: Arc::new(NoKeyring),
        };
        let meta = crate::metas()
            .into_iter()
            .find(|m| m.id == "translate")
            .unwrap();
        Translate::with_cfg(meta, cfg)
    }

    fn run(m: &mut Translate, text: &str) -> Vec<Answer> {
        let (s, rx) = Sink::pair(1, "translate");
        m.query(
            &Query {
                id: 1,
                text: text.into(),
                submit: true,
                main: false,
            },
            s,
        );
        let first = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut v = vec![first];
        v.extend(rx.try_iter());
        v
    }

    #[test]
    fn translates_into_targets_minus_source_and_remembers() {
        let dir = tempfile::tempdir().unwrap();
        let (url, seen) = fake(
            200,
            r#"{"translations":[{"detected_source_language":"DE","text":"Hello"}]}"#,
        );
        let mut m = mode(dir.path(), Some(url), Some("k:fx"));
        let a = run(&mut m, "Guten Morgen");
        let PluginMsg::Items { items, more, .. } = &a[0].msg else {
            panic!("{:?}", a[0])
        };
        assert!(!more);
        // fake always says source DE: the DE target is dropped, EN-US stays.
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "translation:EN-US");
        assert_eq!(items[0].copy.as_deref(), Some("Hello"));
        assert_eq!(items[0].subtitle.as_deref(), Some("DE → EN-US · ⏎ copies"));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0, "DeepL-Auth-Key k:fx");
        assert!(seen[0].1.contains(r#""target_lang":"EN-US""#) && seen[1].1.contains(r#""DE""#));
        drop(seen);
        // History kept as typed.
        let idle = run(&mut m, "");
        let PluginMsg::Items { items, .. } = &idle[0].msg else {
            panic!()
        };
        assert_eq!(items[0].title, "Guten Morgen");
        // parity G6: history rows read as the original's ("Recent", "⏎ translate again")
        assert_eq!(items[0].section.as_deref(), Some("Recent"));
        assert_eq!(items[0].subtitle.as_deref(), Some("⏎ translate again"));
        assert_eq!(items.last().unwrap().title, "Set the DeepL API key…");
    }

    #[test]
    fn fr_prefix_asks_one_language_and_keeps_it_in_history() {
        let dir = tempfile::tempdir().unwrap();
        let (url, seen) = fake(
            200,
            r#"{"translations":[{"detected_source_language":"EN","text":"Bonjour"}]}"#,
        );
        let mut m = mode(dir.path(), Some(url), Some("k"));
        let a = run(&mut m, "fr: hello");
        let PluginMsg::Items { items, .. } = &a[0].msg else {
            panic!()
        };
        assert_eq!(items[0].title, "Bonjour");
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(m.cfg.history(), vec!["fr: hello"]);
    }

    #[test]
    fn errors_are_terminal_rows() {
        let dir = tempfile::tempdir().unwrap();
        let (url, _) = fake(456, "{}");
        let mut m = mode(dir.path(), Some(url), Some("k"));
        let a = run(&mut m, "x");
        assert!(matches!(&a[0].msg, PluginMsg::Error { message, .. } if message.contains("quota")));
        assert!(
            m.cfg.history().is_empty(),
            "failed translations are not remembered"
        );
        let mut none = mode(dir.path(), None, None);
        let a = run(&mut none, "x");
        assert!(
            matches!(&a[0].msg, PluginMsg::Error { message, .. } if message.contains("No DeepL API key yet"))
        );
    }

    #[test]
    fn key_chain_env_then_file() {
        let dir = tempfile::tempdir().unwrap();
        let m = mode(dir.path(), None, Some("fromenv"));
        assert_eq!(m.cfg.key().unwrap(), "fromenv");
        let mut m = mode(dir.path(), None, None);
        std::fs::create_dir_all(dir.path().join("envvars")).unwrap();
        std::fs::write(
            dir.path().join("envvars/deepl.env"),
            "DEEPL_API_KEY=fromfile\n",
        )
        .unwrap();
        assert_eq!(m.cfg.key().unwrap(), "fromfile");
        m.cfg.env_file = dir.path().join("none");
        assert!(m.cfg.key().unwrap_err().contains("No DeepL API key yet"));
    }

    #[test]
    fn translate_asks_key_via_secret_set() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = mode(dir.path(), None, None);
        let (s, rx) = Sink::pair(2, "translate");
        m.action(
            &ActionReq {
                id: 2,
                action: "default".into(),
                item: Some(SET_KEY.into()),
                ..Default::default()
            },
            s,
        );
        let PluginMsg::Prompt { steps, action, .. } = rx.recv().unwrap().msg else {
            panic!()
        };
        assert_eq!(
            (steps[0].kind, action.as_str()),
            (StepKind::Masked, SET_KEY_SAVE)
        );
        let (s, rx) = Sink::pair(3, "translate");
        m.action(
            &ActionReq {
                id: 3,
                action: "default".into(),
                item: Some("h:fr: hi".into()),
                ..Default::default()
            },
            s,
        );
        let a: Vec<Answer> = rx.try_iter().collect();
        assert!(
            matches!(&a[0].msg, PluginMsg::Effect { effect: Effect::SetQuery { text }, .. } if text == "fr: hi")
        );
        assert!(a[1].msg.is_terminal());
        // Saving asks the host to store it (`secret_set`), then one terminal message.
        let (s, rx) = Sink::pair(4, "translate");
        let mut inputs = std::collections::BTreeMap::new();
        inputs.insert("key".to_string(), "abc".to_string());
        m.action(
            &ActionReq {
                id: 4,
                action: SET_KEY_SAVE.into(),
                item: None,
                inputs,
            },
            s,
        );
        let a: Vec<Answer> = rx.try_iter().collect();
        assert!(matches!(
            &a[0].msg,
            PluginMsg::Effect { effect: Effect::SecretSet { name, value: Some(v), .. }, .. }
                if name == "deepl-api-key" && v == "abc"
        ));
        assert!(a[1].msg.is_terminal());
    }
}
