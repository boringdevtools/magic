//! `drop.toml` (D2) and the state files (D3).

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// `~/` allowed; expand with `common::expand_home`.
    pub dir: String,
    pub port: u16,
    pub max_mb: u64,
    pub notify: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            dir: "~/Downloads".into(),
            port: 53318,
            max_mb: 4096,
            notify: true,
        }
    }
}

/// Parse `text`; returns the config and one line per problem (`drop.toml: <key>: …`).
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut c = Config::default();
    let mut bad = Vec::new();
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            let first = e.to_string().lines().next().unwrap_or("").to_string();
            return (c, vec![format!("drop.toml: {first}")]);
        }
    };
    for (k, v) in &table {
        let mut problem = |what: &str| bad.push(format!("drop.toml: {k}: {what}"));
        match k.as_str() {
            "dir" => match v.as_str() {
                Some(s) if s.starts_with('/') || s.starts_with("~/") => c.dir = s.into(),
                _ => problem("expected an absolute or ~/ path, using the default"),
            },
            "port" => match v.as_integer().and_then(|n| u16::try_from(n).ok()) {
                Some(p) if p >= 1024 => c.port = p,
                _ => problem("expected 1024 to 65535, using the default"),
            },
            "max_mb" => match v.as_integer() {
                Some(n) if (1..=1_048_576).contains(&n) => c.max_mb = n as u64,
                _ => problem("expected 1 to 1048576, using the default"),
            },
            "notify" => match v.as_bool() {
                Some(b) => c.notify = b,
                None => problem("expected true or false, using the default"),
            },
            _ => problem("unknown key"),
        }
    }
    (c, bad)
}

/// Files in the state dir (`$XDG_STATE_HOME/magic/drop`, 0700; every file 0600).
#[derive(Debug, Clone)]
pub struct Paths {
    pub state: PathBuf,
}

impl Paths {
    /// CA certificate, DER (public; served as `/ca.crt`).
    pub fn ca(&self) -> PathBuf {
        self.state.join("ca.der")
    }
    /// Leaf + CA, PEM.
    pub fn cert(&self) -> PathBuf {
        self.state.join("cert.pem")
    }
    /// Leaf private key, PEM.
    pub fn key(&self) -> PathBuf {
        self.state.join("key.pem")
    }
    /// Lowercase sha256 hex of the drop key, one line.
    pub fn auth(&self) -> PathBuf {
        self.state.join("auth")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_and_problems() {
        assert_eq!(parse(""), (Config::default(), vec![]));
        let (c, bad) = parse("dir = \"/srv/in\"\nport = 9000\nmax_mb = 10\nnotify = false\n");
        assert!(bad.is_empty());
        assert_eq!(
            (c.dir.as_str(), c.port, c.max_mb, c.notify),
            ("/srv/in", 9000, 10, false)
        );
        let (c, bad) = parse("dir = \"in\"\nport = 80\nmax_mb = 0\nnotify = 1\nx = 1\n");
        assert_eq!(c, Config::default());
        assert_eq!(bad.len(), 5);
        assert_eq!(parse("dir = ").1.len(), 1);
    }
}
