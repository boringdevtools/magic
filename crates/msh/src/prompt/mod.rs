//! Pure prompt rendering (T7): `render(&PromptState, &PromptCfg, width)`.
use crate::config::PromptCfg;
use git::GitCounts;
use unicode_width::UnicodeWidthStr;

pub mod ctx;
pub mod git;

pub struct PromptText {
    pub lines: Vec<String>,
    pub width_last: u16,
}

/// Everything `render` shows; gathered by the caller (sync parts) and the git worker (counts).
#[derive(Default)]
pub struct PromptState {
    pub cwd: String,
    pub home: String,
    pub status: i32,
    pub duration_ms: u64,
    /// Branch name from `git::branch`; `None` outside a repository.
    pub branch: Option<String>,
    /// Async counts for the current generation; `None` until they arrive.
    pub counts: Option<GitCounts>,
    pub node: Option<String>,
    pub k8s: Option<String>,
    pub gcloud: Option<String>,
    pub user: String,
    pub host: String,
    pub ssh: bool,
}

fn sgr(style: &str) -> String {
    let mut codes = Vec::new();
    for t in style.split_whitespace() {
        let c = match t {
            "bold" => 1,
            "red" => 31,
            "green" => 32,
            "yellow" => 33,
            "blue" => 34,
            "magenta" => 35,
            "cyan" => 36,
            "white" => 37,
            _ => continue,
        };
        codes.push(c.to_string());
    }
    if codes.is_empty() {
        String::new()
    } else {
        format!("\x1b[{}m", codes.join(";"))
    }
}

fn paint(cfg: &PromptCfg, part: &str, text: &str) -> String {
    let default = match part {
        "dir" => "bold cyan",
        "git" => "magenta",
        "node" => "green",
        "k8s" => "blue",
        "gcloud" => "yellow",
        "duration" => "yellow",
        _ => "white",
    };
    let s = sgr(cfg.style.get(part).map_or(default, |s| s));
    if s.is_empty() {
        text.to_string()
    } else {
        format!("{s}{text}\x1b[0m")
    }
}

/// `…/b/c/d/e` for the last `n` parts; `~` for `$HOME`.
pub fn dir_text(cwd: &str, home: &str, n: usize) -> String {
    let (prefix, rest) = match cwd.strip_prefix(home).filter(|_| !home.is_empty()) {
        Some("") => return "~".into(),
        Some(r) if r.starts_with('/') => ("~", r),
        _ => ("", cwd),
    };
    let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
    if n > 0 && parts.len() > n {
        format!("…/{}", parts[parts.len() - n..].join("/"))
    } else if prefix.is_empty() {
        cwd.to_string()
    } else {
        format!("~/{}", parts.join("/"))
    }
}

pub fn duration_text(ms: u64) -> String {
    let (s, tenth) = (ms / 1000, (ms % 1000) / 100);
    match s {
        0..=59 if tenth > 0 && s < 10 => format!("{s}.{tenth}s"),
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m{}s", s / 60, s % 60),
        _ => format!("{}h{}m{}s", s / 3600, s % 3600 / 60, s % 60),
    }
}

fn visible_width(s: &str) -> usize {
    let mut plain = String::new();
    let mut esc = false;
    for c in s.chars() {
        match (esc, c) {
            (false, '\x1b') => esc = true,
            (true, 'm') => esc = false,
            (false, c) => plain.push(c),
            _ => {}
        }
    }
    plain.width()
}

pub fn render(st: &PromptState, cfg: &PromptCfg, _width: u16) -> PromptText {
    let mut items: Vec<String> = Vec::new();
    for part in &cfg.parts {
        let text = match part.as_str() {
            "dir" => Some(dir_text(&st.cwd, &st.home, cfg.dir_parts)),
            "git" => st.branch.as_ref().and_then(|b| {
                let b = if cfg.hide_branches.contains(b) { "" } else { b };
                let c = st.counts.as_ref().map(GitCounts::text).unwrap_or_default();
                let t = [b, c.as_str()]
                    .iter()
                    .filter(|s| !s.is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join(" ");
                (!t.is_empty()).then_some(t)
            }),
            "node" => st.node.clone(),
            "k8s" => st.k8s.as_deref().map(|c| ctx::k8s_alias(c, &cfg.k8s_alias)),
            "gcloud" => st.gcloud.clone(),
            "duration" => {
                (st.duration_ms >= cfg.duration_min_ms).then(|| duration_text(st.duration_ms))
            }
            "user" => match cfg.user.as_str() {
                "always" => true,
                "ssh" => st.ssh,
                _ => false,
            }
            .then(|| format!("{}@{}", st.user, st.host)),
            _ => None,
        };
        if let Some(t) = text.filter(|t| !t.is_empty()) {
            items.push(paint(cfg, part, &t));
        }
    }
    let colour = if st.status == 0 { "green" } else { "red" };
    let symbol = format!("{}{}\x1b[0m", sgr(colour), cfg.symbol);
    let width_last = visible_width(&symbol) as u16;
    let mut lines = Vec::new();
    if !items.is_empty() {
        lines.push(items.join(" "));
    }
    lines.push(symbol);
    PromptText { lines, width_last }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st() -> PromptState {
        PromptState {
            cwd: "/home/u/a/b/c/d/e".into(),
            home: "/home/u".into(),
            ..Default::default()
        }
    }

    #[test]
    fn dir_shortening() {
        assert_eq!(dir_text("/home/u/a/b/c/d/e", "/home/u", 4), "…/b/c/d/e");
        assert_eq!(dir_text("/home/u", "/home/u", 4), "~");
        assert_eq!(dir_text("/home/u/x", "/home/u", 4), "~/x");
        assert_eq!(dir_text("/home/ux", "/home/u", 4), "/home/ux");
        assert_eq!(dir_text("/etc", "/home/u", 4), "/etc");
    }

    #[test]
    fn durations() {
        assert_eq!(duration_text(2500), "2.5s");
        assert_eq!(duration_text(120_000), "2m0s");
        assert_eq!(duration_text(12_000), "12s");
        let c = PromptCfg::default();
        let mut s = st();
        s.duration_ms = 1999;
        assert!(!render(&s, &c, 40).lines[0].contains('s'));
        s.duration_ms = 2500;
        assert!(render(&s, &c, 40).lines[0].contains("2.5s"));
    }

    #[test]
    fn user_ssh_only() {
        let mut c = PromptCfg::default();
        let mut s = st();
        s.user = "me".into();
        s.host = "h".into();
        assert!(!render(&s, &c, 40).lines[0].contains("me@h"));
        s.ssh = true;
        assert!(render(&s, &c, 40).lines[0].contains("me@h"));
        c.user = "never".into();
        assert!(!render(&s, &c, 40).lines[0].contains("me@h"));
    }

    #[test]
    fn symbol_colour_and_empty_parts() {
        let mut c = PromptCfg::default();
        let mut s = st();
        let ok = render(&s, &c, 40);
        assert_eq!(ok.lines.last().unwrap(), "\x1b[32m❯ \x1b[0m");
        s.status = 1;
        assert_eq!(
            render(&s, &c, 40).lines.last().unwrap(),
            "\x1b[31m❯ \x1b[0m"
        );
        c.parts.clear();
        let only = render(&s, &c, 40);
        assert_eq!(only.lines.len(), 1);
        assert_eq!(only.width_last, 2);
    }

    #[test]
    fn styles_and_git_part() {
        let mut c = PromptCfg::default();
        c.style.insert("dir".into(), "bold red".into());
        let mut s = st();
        s.branch = Some("main".into());
        let l = &render(&s, &c, 40).lines[0];
        assert!(l.starts_with("\x1b[1;31m…/b/c/d/e\x1b[0m"), "{l:?}");
        assert!(!l.contains("main"));
        s.counts = Some(git::parse_porcelain_v2("? a\n"));
        assert!(render(&s, &c, 40).lines[0].contains("?1"));
        s.branch = Some("feat/x".into());
        assert!(render(&s, &c, 40).lines[0].contains("feat/x ?1"));
        s.k8s = Some("kind-dev".into());
        c.k8s_alias.insert("kind-dev".into(), "dev".into());
        assert!(render(&s, &c, 40).lines[0].contains("dev"));
    }

    #[test]
    fn render_is_fast() {
        let c = PromptCfg::default();
        let mut s = st();
        s.branch = Some("feat/x".into());
        s.counts = Some(git::parse_porcelain_v2("? a\n"));
        s.node = Some("20.11.0".into());
        s.k8s = Some("dev".into());
        s.duration_ms = 3000;
        let n = 2000;
        let t = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(render(std::hint::black_box(&s), &c, 80));
        }
        let per = t.elapsed() / n;
        eprintln!("prompt::render: {per:?}");
        if !cfg!(debug_assertions) {
            assert!(per < std::time::Duration::from_micros(50), "{per:?}");
        }
    }
}
