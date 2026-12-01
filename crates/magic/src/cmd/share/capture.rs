//! Capture backends. Each produces concatenated JPEGs on a child's stdout (or a loop),
//! fed through [`JpegSplitter`] into the [`Hub`].

use super::mjpeg::{Hub, JpegSplitter};
use anyhow::{Context, Result, bail};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XWindow {
    pub id: String,
    pub title: String,
    pub w: u32,
    pub h: u32,
    pub x: i32,
    pub y: i32,
}

/// Parse `xwininfo -root -tree` output into named, reasonably sized windows.
pub fn parse_xwininfo_tree(out: &str) -> Vec<XWindow> {
    let mut v: Vec<XWindow> = Vec::new();
    for line in out.lines() {
        let l = line.trim_start();
        let Some((id, rest)) = l.split_once(' ') else {
            continue;
        };
        if !id.starts_with("0x") || !rest.starts_with('"') {
            continue;
        }
        let Some(end) = rest.rfind("\": ") else {
            continue;
        };
        let title = rest[1..end].to_string();
        let mut toks = rest[end..].split_whitespace().rev();
        let (Some(abs), Some(geom)) = (toks.next(), toks.next()) else {
            continue;
        };
        let Some((w, h)) = geom
            .split(['+', '-'])
            .next()
            .and_then(|wh| wh.split_once('x'))
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        else {
            continue;
        };
        let Some((x, y)) = parse_offset(abs) else {
            continue;
        };
        if w < 50 || h < 50 || title.is_empty() || v.iter().any(|o| o.title == title) {
            continue;
        }
        v.push(XWindow {
            id: id.into(),
            title,
            w,
            h,
            x,
            y,
        });
    }
    v
}

/// `+X+Y` / `-X+Y` -> (X, Y).
fn parse_offset(s: &str) -> Option<(i32, i32)> {
    let i = s[1..].find(['+', '-'])? + 1;
    Some((s[..i].parse().ok()?, s[i..].parse().ok()?))
}

/// Case-insensitive substring match; exact match wins.
pub fn pick_window<'a>(wins: &'a [XWindow], q: &str) -> Result<&'a XWindow> {
    let ql = q.to_lowercase();
    if let Some(w) = wins.iter().find(|w| w.title.to_lowercase() == ql) {
        return Ok(w);
    }
    let m: Vec<_> = wins
        .iter()
        .filter(|w| w.title.to_lowercase().contains(&ql))
        .collect();
    match m.as_slice() {
        [w] => Ok(w),
        [] => bail!("no window title matches {q:?} (see `magic share --windows`)"),
        many => bail!(
            "{} windows match {q:?}: {}",
            many.len(),
            many.iter()
                .map(|w| format!("{:?}", w.title))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

pub fn x11_windows() -> Result<Vec<XWindow>> {
    let out = Command::new("xwininfo")
        .args(["-root", "-tree"])
        .output()
        .context("run xwininfo (missing? run `magic doctor`)")?;
    if !out.status.success() {
        bail!("xwininfo failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(parse_xwininfo_tree(&String::from_utf8_lossy(&out.stdout)))
}

/// ffmpeg `-q:v` (2 best .. 31 worst) from quality 1..=100.
pub fn ffmpeg_q(quality: u8) -> u32 {
    2 + (100 - u32::from(quality.clamp(1, 100))) * 29 / 99
}

fn ffmpeg_out(fps: u32, quality: u8) -> Vec<String> {
    [
        "-vf",
        "scale=trunc(iw/2)*2:trunc(ih/2)*2",
        "-r",
        &fps.to_string(),
        "-f",
        "image2pipe",
        "-c:v",
        "mjpeg",
        "-q:v",
        &ffmpeg_q(quality).to_string(),
        "-",
    ]
    .map(String::from)
    .to_vec()
}

fn ffmpeg_in() -> Vec<String> {
    ["-hide_banner", "-loglevel", "error", "-nostdin"]
        .map(String::from)
        .to_vec()
}

/// ffmpeg x11grab args; `region` = (w, h, x, y) or whole screen.
pub fn x11_args(
    display: &str,
    region: Option<(u32, u32, i32, i32)>,
    fps: u32,
    q: u8,
) -> Vec<String> {
    let mut a = ffmpeg_in();
    a.extend(["-f", "x11grab", "-draw_mouse", "1"].map(String::from));
    a.extend(["-framerate".into(), fps.to_string()]);
    let input = match region {
        Some((w, h, x, y)) => {
            a.extend(["-video_size".into(), format!("{w}x{h}")]);
            format!("{display}+{},{}", x.max(0), y.max(0))
        }
        None => display.to_string(),
    };
    a.extend(["-i".into(), input]);
    a.extend(ffmpeg_out(fps, q));
    a
}

pub fn gdigrab_args(title: Option<&str>, fps: u32, q: u8) -> Vec<String> {
    let mut a = ffmpeg_in();
    a.extend([
        "-f".into(),
        "gdigrab".into(),
        "-framerate".into(),
        fps.to_string(),
    ]);
    let input = title.map_or("desktop".into(), |t| format!("title={t}"));
    a.extend(["-i".into(), input]);
    a.extend(ffmpeg_out(fps, q));
    a
}

pub fn avfoundation_args(fps: u32, q: u8) -> Vec<String> {
    let mut a = ffmpeg_in();
    a.extend(
        [
            "-f",
            "avfoundation",
            "-capture_cursor",
            "1",
            "-framerate",
            &fps.to_string(),
            "-i",
            "Capture screen 0:none",
        ]
        .map(String::from),
    );
    a.extend(ffmpeg_out(fps, q));
    a
}

/// Caps forced right after `pipewiresrc`: plain `video/x-raw` = system memory, so PipeWire
/// negotiates SHM/memfd buffers instead of DMA-BUF (tiled/modifier DMA-BUFs copied by the CPU
/// are a known source of black frames). Override with `MAGIC_SHARE_GST_CAPS`.
pub const GST_SRC_CAPS: &str = "video/x-raw";

/// gst-launch-1.0 pipeline reading a portal PipeWire node. `debug` swaps `-q` for `-v`
/// (prints negotiated caps). Output is I420 so an alpha channel (BGRA, alpha 0) can't leak.
#[cfg_attr(not(all(target_os = "linux", feature = "portal")), allow(dead_code))]
pub fn gst_args(fd: i32, node: u32, fps: u32, q: u8, caps: &str, debug: bool) -> Vec<String> {
    let caps = if caps.trim().is_empty() {
        GST_SRC_CAPS
    } else {
        caps.trim()
    };
    let mut a = vec![if debug { "-v" } else { "-q" }.to_string()];
    a.extend(
        format!(
            "pipewiresrc fd={fd} path={node} do-timestamp=true keepalive-time=500 always-copy=true \
             ! {caps} ! videoconvert ! videorate drop-only=true \
             ! video/x-raw,format=I420,framerate={fps}/1 \
             ! jpegenc quality={q} ! fdsink fd=1 sync=false"
        )
        .split_whitespace()
        .map(String::from),
    );
    a
}

/// Heuristic: the first frames are all tiny JPEGs for their pixel count (a flat black
/// 1159x580 frame is a few KB; real content is usually tens of KB).
pub fn looks_black(sizes: &[usize], pixels: u64) -> bool {
    pixels > 0 && !sizes.is_empty() && sizes.iter().all(|&n| (n as u64) * 64 < pixels)
}

pub const BLACK_HINT: &str = "share: frames look black/empty. Try: `magic share --debug` \
(shows negotiated caps), MAGIC_SHARE_GST_CAPS='video/x-raw,format=BGRx', share a whole screen \
(--screen) instead of a window, or see `magic share --help` (Troubleshooting)";

/// Run `prog args`, split its stdout into JPEG frames, publish them. Returns on EOF.
/// `pixels` (w*h, if known) enables the black-frame hint; `debug` logs the first frame sizes.
pub fn pump_child(
    prog: &str,
    args: &[String],
    hub: &Hub,
    pixels: Option<u64>,
    debug: bool,
) -> Result<()> {
    if debug {
        eprintln!("share: debug: {prog} {}", args.join(" "));
    }
    let mut c = Command::new(prog);
    if debug && std::env::var_os("GST_DEBUG").is_none() {
        c.env("GST_DEBUG", "2,pipewiresrc:4");
    }
    let mut child = c
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("spawn {prog} (is it installed? run `magic doctor`)"))?;
    let mut out = child.stdout.take().context("child stdout")?;
    let mut sp = JpegSplitter::default();
    let mut buf = vec![0u8; 1 << 16];
    let mut frames = 0u64;
    let mut sizes: Vec<usize> = Vec::new();
    loop {
        let n = out.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for f in sp.push(&buf[..n]) {
            frames += 1;
            if sizes.len() < 20 {
                sizes.push(f.len());
                if debug {
                    eprintln!("share: debug: frame {frames}: {} bytes", f.len());
                }
                if sizes.len() == 20 && pixels.is_some_and(|p| looks_black(&sizes, p)) {
                    eprintln!("{BLACK_HINT}");
                }
            }
            hub.publish(f);
        }
    }
    let st = child.wait()?;
    if frames == 0 || !st.success() {
        bail!("{prog} exited ({st}) after {frames} frames");
    }
    Ok(())
}

/// Detect once whether `grim` supports `-T` (grim >= 1.5).
fn grim_supports_t() -> bool {
    Command::new("grim")
        .arg("-h")
        .output()
        .map(|o| {
            super::wm::grim_help_has_t(&format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ))
        })
        .unwrap_or(false)
}

/// wlroots fallback without a portal: poll `grim` for screenshots.
pub fn pump_grim(
    mut follow: Option<super::wm::Follower>,
    output: Option<&str>,
    fps: u32,
    q: u8,
    hub: &Hub,
) -> Result<()> {
    let has_t = follow.is_some() && grim_supports_t();
    let mut warned: Vec<super::wm::Warn> = Vec::new();
    let period = Duration::from_secs_f64(1.0 / f64::from(fps));
    loop {
        let t = Instant::now();
        let mut c = Command::new("grim");
        c.args(["-t", "jpeg", "-q", &q.to_string()]);
        if let Some(f) = follow.as_mut() {
            match super::wm::grim_target(f.client()?, has_t) {
                super::wm::GrimTarget::Toplevel(id) => {
                    c.args(["-T", &id]);
                }
                super::wm::GrimTarget::Region { geometry, warn } => {
                    if let Some(w) = warn
                        && !warned.contains(&w)
                    {
                        warned.push(w);
                        eprintln!("share: {}", w.text());
                    }
                    c.args(["-g", &geometry]);
                }
            }
        } else if let Some(o) = output {
            c.args(["-o", o]);
        }
        let out = c
            .arg("-")
            .output()
            .context("run grim (missing? run `magic doctor`)")?;
        if !out.status.success() {
            bail!(
                "grim failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        hub.publish(out.stdout);
        if let Some(rest) = period.checked_sub(t.elapsed()) {
            std::thread::sleep(rest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TREE: &str = r#"
xwininfo: Window id: 0x1e1 (the root window) (has no name)

  Root window id: 0x1e1 (the root window) (has no name)
  Parent window id: 0x0 (none)
     3 children:
     0x1a00003 "Mozilla Firefox": ("Navigator" "firefox")  1280x720+10+20  +10+20
        1 child:
        0x1a00004 (has no name): ()  1x1+-1+-1  +9+19
     0x2200001 "~/src: vim": ("kitty" "kitty")  800x600+0+0  -5+700
     0x2200002 "tiny": ("x" "x")  10x10+0+0  +0+0
     0x2200003 "Mozilla Firefox": ("dup" "dup")  900x900+0+0  +0+0
"#;

    #[test]
    fn parses_tree() {
        let w = parse_xwininfo_tree(TREE);
        assert_eq!(w.len(), 2);
        assert_eq!(
            w[0],
            XWindow {
                id: "0x1a00003".into(),
                title: "Mozilla Firefox".into(),
                w: 1280,
                h: 720,
                x: 10,
                y: 20
            }
        );
        assert_eq!(
            (w[1].title.as_str(), w[1].x, w[1].y),
            ("~/src: vim", -5, 700)
        );
    }

    #[test]
    fn picks() {
        let w = parse_xwininfo_tree(TREE);
        assert_eq!(pick_window(&w, "firefox").unwrap().id, "0x1a00003");
        assert_eq!(pick_window(&w, "VIM").unwrap().id, "0x2200001");
        assert!(pick_window(&w, "zzz").is_err());
        assert!(pick_window(&w, "i").is_err()); // ambiguous
    }

    #[test]
    fn quality_map() {
        assert_eq!(ffmpeg_q(100), 2);
        assert_eq!(ffmpeg_q(1), 31);
        assert_eq!(ffmpeg_q(0), 31);
    }

    #[test]
    fn command_args() {
        let a = x11_args(":0", Some((800, 600, -5, 7)), 10, 100);
        let s = a.join(" ");
        assert!(s.contains("-f x11grab"), "{s}");
        assert!(s.contains("-video_size 800x600 -i :0+0,7"), "{s}");
        assert!(s.ends_with("-f image2pipe -c:v mjpeg -q:v 2 -"), "{s}");
        assert!(x11_args(":1", None, 5, 70).join(" ").contains("-i :1 "));
        assert!(gdigrab_args(Some("Note pad"), 5, 70).contains(&"title=Note pad".to_string()));
        assert!(gdigrab_args(None, 5, 70).contains(&"desktop".to_string()));
        assert!(avfoundation_args(5, 70).join(" ").contains("avfoundation"));
        let g = gst_args(7, 42, 15, 80, "", false).join(" ");
        assert!(g.starts_with("-q pipewiresrc fd=7 path=42 "), "{g}");
        assert!(g.contains("framerate=15/1") && g.contains("jpegenc quality=80"));
    }

    #[test]
    fn gst_pipeline() {
        let g = gst_args(3, 9, 10, 70, "", false).join(" ");
        assert!(g.contains("keepalive-time=500 always-copy=true"), "{g}");
        // system-memory caps straight after the source (no DMA-BUF)
        assert!(
            g.contains("always-copy=true ! video/x-raw ! videoconvert !"),
            "{g}"
        );
        assert!(
            g.contains("video/x-raw,format=I420,framerate=10/1 ! jpegenc"),
            "{g}"
        );
        assert!(g.ends_with("fdsink fd=1 sync=false"), "{g}");
        let d = gst_args(3, 9, 10, 70, " video/x-raw,format=BGRx ", true);
        assert_eq!(d[0], "-v");
        assert!(
            d.join(" ")
                .contains("! video/x-raw,format=BGRx ! videoconvert")
        );
        assert!(!d.contains(&"-q".to_string()));
    }

    #[test]
    fn black_heuristic() {
        let px = 1159 * 580;
        assert!(looks_black(&[4000, 4100], px));
        assert!(!looks_black(&[4000, 40_000], px));
        assert!(!looks_black(&[], px));
        assert!(!looks_black(&[10], 0));
    }

    #[cfg(unix)]
    #[test]
    fn pump_child_splits_stdout() {
        let hub = Hub::default();
        // two JPEG-ish frames via printf octal escapes
        let script = r"printf '\377\330a\377\331\377\330b\377\331'";
        pump_child("sh", &["-c".into(), script.into()], &hub, None, false).unwrap();
        assert_eq!(hub.latest().unwrap().as_slice(), b"\xFF\xD8b\xFF\xD9");
        assert!(pump_child("sh", &["-c".into(), "true".into()], &hub, None, false).is_err());
    }
}
