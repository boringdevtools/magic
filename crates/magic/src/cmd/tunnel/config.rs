//! `$XDG_CONFIG_HOME/magic/tunnel.toml`: the domain of the relay.

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    /// A domain in the owner's Cloudflare account; empty before `setup`.
    pub domain: String,
}

/// A domain name that is safe in a URL and in the config of the relay.
pub fn domain_ok(s: &str) -> bool {
    s.len() <= 190
        && s.contains('.')
        && s.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// The config and one line per problem (`tunnel.toml: <key>: …`).
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut c = Config::default();
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            let first = e.to_string().lines().next().unwrap_or("").to_string();
            return (c, vec![format!("tunnel.toml: {first}")]);
        }
    };
    let mut bad = Vec::new();
    for (k, v) in &table {
        match (k.as_str(), v.as_str()) {
            ("domain", Some("")) => {}
            ("domain", Some(d)) if domain_ok(d) => c.domain = d.into(),
            ("domain", _) => {
                bad.push("tunnel.toml: domain: expected a name such as example.com".into())
            }
            _ => bad.push(format!("tunnel.toml: unknown key {k:?}")),
        }
    }
    (c, bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_domain_is_checked() {
        assert_eq!(parse("").0, Config::default());
        assert_eq!(parse("domain = \"example.com\"").0.domain, "example.com");
        for bad in [
            "a",
            "Ex.com",
            "a..b",
            "-a.com",
            "a.com/x",
            "a.com\\\" +",
            "a b.com",
        ] {
            let (c, problems) = parse(&format!("domain = \"{bad}\""));
            assert_eq!((c.domain.as_str(), problems.len()), ("", 1), "{bad}");
        }
        assert_eq!(parse("x = 1").1.len(), 1);
    }
}
