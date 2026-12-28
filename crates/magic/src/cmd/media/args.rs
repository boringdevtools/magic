//! Values on the command line and names of files. No IO but the look whether a file exists.

use std::path::Path;

pub const IMAGE_FORMATS: [&str; 4] = ["jpg", "png", "webp", "avif"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Gif,
    Video,
}

impl Kind {
    pub fn of(p: &Path) -> Option<Kind> {
        Some(match extension(p).as_str() {
            "jpg" | "jpeg" | "png" | "webp" | "avif" | "heic" | "heif" | "tif" | "tiff" | "bmp" => {
                Kind::Image
            }
            "gif" => Kind::Gif,
            "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "mpg" | "mpeg" | "mts" | "m2ts"
            | "wmv" | "flv" | "3gp" | "ogv" => Kind::Video,
            _ => return None,
        })
    }
}

/// Lower case, `jpeg` as `jpg`.
pub fn extension(p: &Path) -> String {
    let e = p.extension().unwrap_or_default().to_string_lossy();
    let e = e.to_lowercase();
    if e == "jpeg" { "jpg".into() } else { e }
}

/// A part of a video, in seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Span {
    pub from: f64,
    pub to: Option<f64>,
}

impl Span {
    pub fn new(from: Option<f64>, to: Option<f64>) -> Result<Span, String> {
        let from = from.unwrap_or(0.0);
        if to.is_some_and(|t| t <= from) {
            return Err("the end must be after the start".into());
        }
        Ok(Span { from, to })
    }
}

/// Splits values off the end: at most `max`, never the first word, never an existing file.
pub fn tail<T>(
    mut args: Vec<String>,
    max: usize,
    parse: impl Fn(&str) -> Option<T>,
) -> (Vec<String>, Vec<T>) {
    let mut values = Vec::new();
    while args.len() > 1
        && values.len() < max
        && let Some(v) = args.last().and_then(|a| parse(a))
        && !args.last().is_some_and(|a| Path::new(a).exists())
    {
        values.push(v);
        args.pop();
    }
    values.reverse();
    (args, values)
}

/// `10mb`, `500k`, `1.5 GB`: decimal units, so that it also fits limits counted in MiB.
pub fn size(t: &str) -> Option<u64> {
    let t = t.trim().to_lowercase();
    let t = t.strip_suffix('b').unwrap_or(&t);
    let unit = t.chars().last()?;
    let mul = match unit {
        'k' => 1e3,
        'm' => 1e6,
        'g' => 1e9,
        _ => return None,
    };
    let n = number(t[..t.len() - 1].trim_end())? * mul;
    (n >= 1.0).then_some(n as u64)
}

/// Digits with at most one point: no sign, `inf` or `1e9`.
fn number(t: &str) -> Option<f64> {
    let ok = t.starts_with(|c: char| c.is_ascii_digit())
        && t.chars().all(|c| c.is_ascii_digit() || c == '.');
    ok.then(|| t.parse().ok()).flatten()
}

/// `50%`, `1600` or `1600x900` as an ImageMagick geometry.
pub fn geometry(t: &str) -> Option<String> {
    let t = t.trim().to_lowercase();
    if let Some(p) = t.strip_suffix('%') {
        let n = number(p)?;
        return (n > 0.0 && n <= 1000.0).then(|| format!("{p}%"));
    }
    let side = |s: &str| s.parse::<u32>().ok().filter(|n| (1..=65_535).contains(n));
    let t = t.strip_suffix("px").unwrap_or(&t);
    let (w, h) = match t.split_once('x') {
        Some((w, h)) => (side(w)?, side(h)?),
        None => (side(t)?, side(t)?),
    };
    Some(format!("{w}x{h}>"))
}

pub fn format(t: &str) -> Option<String> {
    let t = t.trim().trim_start_matches('.').to_lowercase();
    if t == "jpeg" {
        return Some("jpg".into());
    }
    let name = (2..=5).contains(&t.len()) && t.chars().all(|c| c.is_ascii_alphanumeric());
    name.then_some(t)
}

pub fn sound_format(t: &str) -> Option<String> {
    format(t).filter(|f| ["mp3", "m4a", "wav"].contains(&f.as_str()))
}

/// `83`, `10s`, `1:23` or `1:02:03.5` in seconds.
pub fn time(t: &str) -> Option<f64> {
    let t = t.trim();
    let t = t.strip_suffix('s').unwrap_or(t);
    let parts: Vec<&str> = t.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut sum = 0.0;
    for (i, p) in parts.iter().enumerate() {
        let n = number(p)?;
        if i > 0 && n >= 60.0 {
            return None;
        }
        sum = sum * 60.0 + n;
    }
    Some(sum)
}

/// `0:06`, `1:02:03`.
pub fn clock(seconds: f64) -> String {
    let s = seconds.round() as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// In the units that `size` reads.
pub fn human(n: u64) -> String {
    let (v, unit) = match n {
        0..1000 => return format!("{n} bytes"),
        1000..1_000_000 => (n as f64 / 1e3, "KB"),
        1_000_000..1_000_000_000 => (n as f64 / 1e6, "MB"),
        _ => (n as f64 / 1e9, "GB"),
    };
    if v < 10.0 {
        format!("{v:.1} {unit}")
    } else {
        format!("{v:.0} {unit}")
    }
}

/// For a shell, only quoted if needed.
pub fn quote(s: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "-_./:=,+@".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s.to_string()
    } else {
        crate::tui::util::sh_quote(s)
    }
}

/// `demo-small.mp4`, or `demo-small-2.mp4` when `n` is 2.
pub fn new_name(input: &Path, suffix: &str, ext: &str, n: u32) -> String {
    let stem = input.file_stem().unwrap_or_default().to_string_lossy();
    let again = if n > 1 {
        format!("-{n}")
    } else {
        String::new()
    };
    format!("{stem}{suffix}{again}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size("10mb"), Some(10_000_000));
        assert_eq!(size("500K"), Some(500_000));
        assert_eq!(size("1.5 GB"), Some(1_500_000_000));
        for bad in [
            "10", "mb", "-5mb", "0mb", "infmb", "1e3kb", "ä", "", "b", "1.2.3mb",
        ] {
            assert_eq!(size(bad), None, "{bad}");
        }
    }

    #[test]
    fn geometries() {
        assert_eq!(geometry("50%").as_deref(), Some("50%"));
        assert_eq!(geometry("1600px").as_deref(), Some("1600x1600>"));
        assert_eq!(geometry("1600X900").as_deref(), Some("1600x900>"));
        for bad in ["0", "0%", "x9", "big", "-5", "", "5x5x5", "%"] {
            assert_eq!(geometry(bad), None, "{bad}");
        }
    }

    #[test]
    fn times() {
        assert_eq!(time("83"), Some(83.0));
        assert_eq!(time("10s"), Some(10.0));
        assert_eq!(time("1:23"), Some(83.0));
        assert_eq!(time("1:02:03.5"), Some(3723.5));
        for bad in ["1:60", "a", "", ":", "1:2:3:4", "-1", "1:"] {
            assert_eq!(time(bad), None, "{bad}");
        }
        assert_eq!(clock(6.02), "0:06");
        assert_eq!(clock(3723.0), "1:02:03");
        assert!(Span::new(Some(5.0), Some(5.0)).is_err());
    }

    #[test]
    fn tails() {
        let v = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(tail(v("a.mp4 1 2"), 2, time), (v("a.mp4"), vec![1.0, 2.0]));
        assert_eq!(tail(v("1 2 3"), 2, time), (v("1"), vec![2.0, 3.0]));
        assert_eq!(tail(v("5"), 2, time), (v("5"), vec![]));
        // `src` exists here (tests run in the crate's folder).
        assert_eq!(tail(v("a src"), 1, format), (v("a src"), vec![]));
    }

    #[test]
    fn names() {
        let p = Path::new("x/My.Clip.MOV");
        assert_eq!(new_name(p, "-small", "mp4", 1), "My.Clip-small.mp4");
        assert_eq!(new_name(p, "", "mp4", 3), "My.Clip-3.mp4");
        assert_eq!(Kind::of(p), Some(Kind::Video));
        assert_eq!(Kind::of(Path::new("a.JPEG")), Some(Kind::Image));
        assert_eq!(Kind::of(Path::new("a.txt")), None);
        assert_eq!(quote("a-1.mp4"), "a-1.mp4");
        assert_eq!(quote("a b"), "'a b'");
    }

    #[test]
    fn human_sizes() {
        assert_eq!(human(999), "999 bytes");
        assert_eq!(human(9_700_000), "9.7 MB");
        assert_eq!(human(84_200_000), "84 MB");
    }
}
