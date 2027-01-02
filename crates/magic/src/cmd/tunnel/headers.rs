//! What changes in the headers on the way in and out, and the key of a locked tunnel (pure).

/// What a visitor asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Visit {
    /// Path and query.
    pub path: String,
    /// The visitor's address, from the relay.
    pub ip: String,
    pub headers: Vec<(String, String)>,
    pub ws: bool,
}

/// The cookie that keeps the key after the first visit.
const COOKIE: &str = "__Host-magic-tunnel";
/// The query parameter in the address that is given away.
pub const PARAM: &str = "tunnel-key";
/// For programs: the key as a header.
const HEADER: &str = "x-tunnel-key";

/// Where requests go and what the app sees.
#[derive(Debug, Clone)]
pub struct Site {
    /// `localhost:3000`, for the `Host` header.
    pub local: String,
    /// `https://abc.tunnel.example.com`.
    pub public: String,
    /// The app sees the public host instead of `local`.
    pub keep_host: bool,
}

impl Site {
    /// `abc.tunnel.example.com`, with the port if it is not 443.
    pub fn public_host(&self) -> &str {
        self.public.split("://").nth(1).unwrap_or("")
    }
}

const HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Headers that only count for one connection, also those that `Connection` names.
fn without_hop(headers: &[(String, String)]) -> Vec<(String, String)> {
    let named: Vec<String> = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, v)| v.split(','))
        .map(|t| t.trim().to_ascii_lowercase())
        .collect();
    headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
        .filter(|(k, _)| !HOP.contains(&k.as_str()) && !named.contains(k))
        .collect()
}

/// The headers for the app. Nothing a visitor says about where they come from gets through.
pub fn to_app(open: &Visit, site: &Site) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut jar: Vec<String> = Vec::new();
    for (k, v) in without_hop(&open.headers) {
        let dropped = k == "host"
            || k == "forwarded"
            || k == "x-real-ip"
            || k == "true-client-ip"
            || k == "cdn-loop"
            || k == "expect"
            || k == HEADER
            || k.starts_with("cf-")
            || k.starts_with("x-forwarded-");
        if dropped {
            continue;
        }
        let v = match k.as_str() {
            // HTTP/2 may split them over several headers; HTTP/1 wants one.
            "cookie" => {
                jar.extend(without_cookie(&v));
                continue;
            }
            "origin" | "referer" if !site.keep_host => {
                swap(&v, &site.public, &format!("http://{}", site.local))
            }
            _ => v,
        };
        out.push((k, v));
    }
    if !jar.is_empty() {
        out.push(("cookie".into(), jar.join("; ")));
    }
    let public_host = site.public_host();
    let host = if site.keep_host {
        public_host
    } else {
        &site.local
    };
    out.push(("host".into(), host.into()));
    if !open.ip.is_empty() {
        out.push(("x-forwarded-for".into(), open.ip.clone()));
    }
    out.push(("x-forwarded-host".into(), public_host.into()));
    let proto = site.public.split("://").next().unwrap_or("https");
    out.push(("x-forwarded-proto".into(), proto.into()));
    out
}

/// The headers for the visitor: addresses of the app become the public one.
pub fn to_visitor(headers: &[(String, String)], site: &Site) -> Vec<(String, String)> {
    let local = format!("http://{}", site.local);
    without_hop(headers)
        .into_iter()
        .map(|(k, v)| {
            let v = match k.as_str() {
                _ if site.keep_host => v,
                "location" | "content-location" | "access-control-allow-origin" => {
                    swap(&v, &local, &site.public)
                }
                "set-cookie" => v
                    .split(';')
                    .filter(|part| {
                        let (name, value) = part.split_once('=').unwrap_or((part, ""));
                        !(name.trim().eq_ignore_ascii_case("domain")
                            && value
                                .trim()
                                .trim_start_matches('.')
                                .eq_ignore_ascii_case("localhost"))
                    })
                    .collect::<Vec<_>>()
                    .join(";"),
                _ => v,
            };
            (k, v)
        })
        .collect()
}

/// `value` with the origin `from` replaced, if it is exactly that origin.
fn swap(value: &str, from: &str, to: &str) -> String {
    match value.strip_prefix(from) {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '?', '#']) => format!("{to}{rest}"),
        _ => value.into(),
    }
}

fn cookies(value: &str) -> impl Iterator<Item = (&str, &str)> {
    value.split(';').filter_map(|c| c.trim().split_once('='))
}

fn without_cookie(value: &str) -> Option<String> {
    let rest: Vec<&str> = value
        .split(';')
        .map(str::trim)
        .filter(|c| !c.is_empty() && c.split('=').next() != Some(COOKIE))
        .collect();
    (!rest.is_empty()).then(|| rest.join("; "))
}

#[derive(Debug, PartialEq)]
pub enum Gate {
    Pass,
    /// The address had the key: keep it in a cookie and go on at this path.
    Welcome {
        path: String,
        cookie: String,
    },
    Refuse,
}

/// Compares in a time that does not depend on where the difference is.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |n, (x, y)| n | (x ^ y)) == 0
}

pub fn gate(open: &Visit, key: Option<&str>) -> Gate {
    let Some(key) = key else { return Gate::Pass };
    let has = |name: &str, f: &dyn Fn(&str) -> bool| {
        open.headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case(name) && f(v))
    };
    let (path, query) = open.path.split_once('?').unwrap_or((&open.path, ""));
    let parts: Vec<&str> = query.split('&').filter(|p| !p.is_empty()).collect();
    let given = |p: &&str| p.split_once('=').is_some_and(|(k, _)| k == PARAM);
    let right = parts
        .iter()
        .filter(|p| given(p))
        .any(|p| same(p.split_once('=').map_or("", |(_, v)| v), key));
    if !right || open.ws {
        let known = has("cookie", &|v| {
            cookies(v).any(|(k, v)| k == COOKIE && same(v, key))
        }) || has(HEADER, &|v| same(v.trim(), key));
        return if known { Gate::Pass } else { Gate::Refuse };
    }
    let rest: Vec<&str> = parts.into_iter().filter(|p| !given(p)).collect();
    // `//host` would leave the site.
    let path = format!("/{}", path.trim_start_matches(['/', '\\']));
    Gate::Welcome {
        path: if rest.is_empty() {
            path
        } else {
            format!("{path}?{}", rest.join("&"))
        },
        cookie: format!("{COOKIE}={key}; Path=/; Secure; HttpOnly; SameSite=Lax"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(keep_host: bool) -> Site {
        Site {
            local: "localhost:3000".into(),
            public: "https://abc.tunnel.example.com".into(),
            keep_host,
        }
    }

    fn open(path: &str, headers: &[(&str, &str)]) -> Visit {
        Visit {
            path: path.into(),
            ip: "203.0.113.9".into(),
            headers: pairs(headers),
            ws: false,
        }
    }

    fn pairs(h: &[(&str, &str)]) -> Vec<(String, String)> {
        h.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect()
    }

    fn get<'a>(h: &'a [(String, String)], name: &str) -> Vec<&'a str> {
        h.iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    #[test]
    fn a_visitor_cannot_say_where_they_come_from() {
        let o = open(
            "/",
            &[
                ("X-Forwarded-For", "127.0.0.1"),
                ("X-Forwarded-Host", "localhost"),
                ("Forwarded", "for=127.0.0.1"),
                ("X-Real-IP", "127.0.0.1"),
                ("CF-Connecting-IP", "127.0.0.1"),
                ("Host", "localhost"),
                ("Accept", "*/*"),
            ],
        );
        let h = to_app(&o, &site(false));
        assert_eq!(get(&h, "x-forwarded-for"), ["203.0.113.9"]);
        assert_eq!(get(&h, "x-forwarded-host"), ["abc.tunnel.example.com"]);
        assert_eq!(get(&h, "x-forwarded-proto"), ["https"]);
        assert_eq!(get(&h, "host"), ["localhost:3000"]);
        assert_eq!(get(&h, "accept"), ["*/*"]);
        for gone in ["forwarded", "x-real-ip", "cf-connecting-ip"] {
            assert!(get(&h, gone).is_empty(), "{gone}");
        }
    }

    #[test]
    fn hop_by_hop_headers_stay_here() {
        let o = open(
            "/",
            &[
                ("Connection", "keep-alive, X-Secret"),
                ("X-Secret", "1"),
                ("Transfer-Encoding", "chunked"),
                ("Upgrade", "h2c"),
                ("TE", "trailers"),
            ],
        );
        let h = to_app(&o, &site(false));
        let names: Vec<&str> = h.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            names,
            [
                "host",
                "x-forwarded-for",
                "x-forwarded-host",
                "x-forwarded-proto"
            ]
        );
    }

    #[test]
    fn the_app_sees_its_own_origin_unless_it_wants_the_public_one() {
        let o = open(
            "/",
            &[
                ("Origin", "https://abc.tunnel.example.com"),
                ("Referer", "https://abc.tunnel.example.com/a?b"),
            ],
        );
        let h = to_app(&o, &site(false));
        assert_eq!(get(&h, "origin"), ["http://localhost:3000"]);
        assert_eq!(get(&h, "referer"), ["http://localhost:3000/a?b"]);
        let h = to_app(&o, &site(true));
        assert_eq!(get(&h, "origin"), ["https://abc.tunnel.example.com"]);
        assert_eq!(get(&h, "host"), ["abc.tunnel.example.com"]);
        // A foreign origin stays foreign.
        let evil = open(
            "/",
            &[("Origin", "https://abc.tunnel.example.com.evil.org")],
        );
        assert_eq!(
            get(&to_app(&evil, &site(false)), "origin"),
            ["https://abc.tunnel.example.com.evil.org"]
        );
    }

    #[test]
    fn answers_point_to_the_public_address() {
        let h = to_visitor(
            &pairs(&[
                ("Location", "http://localhost:3000/login"),
                ("Set-Cookie", "a=1; Domain=localhost; Path=/"),
                ("Set-Cookie", "b=2; Domain=example.org"),
                ("Connection", "close"),
                ("Content-Length", "3"),
            ]),
            &site(false),
        );
        assert_eq!(
            get(&h, "location"),
            ["https://abc.tunnel.example.com/login"]
        );
        assert_eq!(
            get(&h, "set-cookie"),
            ["a=1; Path=/", "b=2; Domain=example.org"]
        );
        assert_eq!(get(&h, "content-length"), ["3"]);
        assert!(get(&h, "connection").is_empty());
        let other = to_visitor(
            &pairs(&[("location", "http://localhost:30001/")]),
            &site(false),
        );
        assert_eq!(get(&other, "location"), ["http://localhost:30001/"]);
    }

    #[test]
    fn without_a_key_everyone_passes() {
        assert_eq!(gate(&open("/", &[]), None), Gate::Pass);
    }

    #[test]
    fn a_locked_tunnel_needs_the_key() {
        let k = Some("s3cret");
        assert_eq!(gate(&open("/", &[]), k), Gate::Refuse);
        assert_eq!(gate(&open("/?tunnel-key=wrong!", &[]), k), Gate::Refuse);
        assert_eq!(gate(&open("/?tunnel-key=", &[]), k), Gate::Refuse);
        assert_eq!(
            gate(&open("/", &[("cookie", "__Host-magic-tunnel=s3cre")]), k),
            Gate::Refuse
        );
        for h in [
            ("Cookie", "a=b; __Host-magic-tunnel=s3cret"),
            ("X-Tunnel-Key", "s3cret"),
        ] {
            assert_eq!(gate(&open("/", &[h]), k), Gate::Pass);
        }
        let mut socket = open("/?tunnel-key=s3cret", &[]);
        socket.ws = true;
        assert_eq!(gate(&socket, k), Gate::Refuse);
    }

    #[test]
    fn the_key_leaves_the_address_and_never_reaches_the_app() {
        let Gate::Welcome { path, cookie } = gate(
            &open("//evil.org/a?x=1&tunnel-key=s3cret&y=2", &[]),
            Some("s3cret"),
        ) else {
            panic!("refused")
        };
        assert_eq!(path, "/evil.org/a?x=1&y=2");
        assert!(cookie.contains("HttpOnly") && cookie.contains("Secure"));
        let o = open(
            "/",
            &[
                ("cookie", "a=b; __Host-magic-tunnel=s3cret; c=d"),
                ("x-tunnel-key", "s3cret"),
            ],
        );
        let h = to_app(&o, &site(false));
        assert_eq!(get(&h, "cookie"), ["a=b; c=d"]);
        assert!(get(&h, "x-tunnel-key").is_empty());
        let only = open("/", &[("cookie", "__Host-magic-tunnel=s3cret")]);
        assert!(get(&to_app(&only, &site(false)), "cookie").is_empty());
    }
}
