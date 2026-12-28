//! Videos, with ffmpeg. New videos are H.264 and AAC in an MP4, which plays everywhere.

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::Job;
use super::args::{self, Span, extension};
use super::exec::{Done, IN, LOG, OUT, Run, Step, Work};

#[derive(Clone, Debug, Default, PartialEq)]
struct Info {
    seconds: f64,
    codec: String,
    pixels: String,
    /// As shown, after the rotation a phone notes in the file.
    width: u32,
    height: u32,
    fps: f64,
    hdr: bool,
    audio: Option<String>,
}

fn info(json: &str) -> Result<Info> {
    let v: Value = serde_json::from_str(json).context("ffprobe")?;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let none = Vec::new();
    let streams = v["streams"].as_array().unwrap_or(&none);
    let of = |kind: &str| {
        let cover = |s: &Value| s["disposition"]["attached_pic"] == 1;
        streams
            .iter()
            .find(|s| s["codec_type"] == kind && !cover(s))
    };
    let p = of("video").context("there is no video in this file")?;
    let side = |k: &str| p[k].as_u64().unwrap_or(0) as u32;
    let (mut width, mut height) = (side("width"), side("height"));
    let turned = p["side_data_list"].as_array().is_some_and(|l| {
        l.iter().any(|d| {
            d["rotation"]
                .as_f64()
                .is_some_and(|r| (r / 90.0) as i64 % 2 != 0)
        })
    });
    if turned {
        std::mem::swap(&mut width, &mut height);
    }
    let rate = text(&p["avg_frame_rate"]);
    let fps = rate.split_once('/').and_then(|(a, b)| {
        let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
        (a > 0.0 && b > 0.0).then(|| a / b)
    });
    Ok(Info {
        seconds: text(&v["format"]["duration"]).parse().unwrap_or(0.0),
        codec: text(&p["codec_name"]),
        pixels: text(&p["pix_fmt"]),
        width,
        height,
        fps: fps.unwrap_or(30.0),
        hdr: ["arib-std-b67", "smpte2084"].contains(&text(&p["color_transfer"]).as_str()),
        audio: of("audio").map(|a| text(&a["codec_name"])),
    })
}

/// What writes H.264 here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Encoder {
    X264,
    /// In Fedora's own ffmpeg, which has no x264. It only knows a bitrate, no quality.
    OpenH264,
}

/// From the output of `ffmpeg -encoders`.
pub fn h264_encoder(list: &str) -> Option<Encoder> {
    let has = |n: &str| list.split_whitespace().any(|w| w == n);
    if has("libx264") {
        Some(Encoder::X264)
    } else {
        has("libopenh264").then_some(Encoder::OpenH264)
    }
}

#[derive(Clone, Copy)]
enum Quality {
    /// Not to be told from the original.
    High,
    Good,
    Small,
}

struct Tools {
    encoder: Encoder,
    /// Whether ffmpeg can turn HDR into normal colours.
    tonemap: bool,
}

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

/// The picture filters: normal colours, `scale`, and the even sides that H.264 needs.
fn filters(i: &Info, tools: &Tools, scale: Option<String>, even: bool) -> Vec<String> {
    let mut f = Vec::new();
    if i.hdr && tools.tonemap {
        f.push(
            "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,\
             zscale=t=bt709:m=bt709:r=tv"
                .to_string(),
        );
    }
    if let Some(s) = scale {
        f.push(s);
    } else if even && ((i.width | i.height) & 1 == 1) {
        f.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
    }
    f
}

fn with_filters(f: &[String]) -> Vec<String> {
    if f.is_empty() {
        return Vec::new();
    }
    vec!["-vf".into(), f.join(",")]
}

/// The part to read, before `-i`: exact when encoding.
fn cut(s: &Span) -> Vec<String> {
    let mut a = Vec::new();
    if s.from > 0.0 {
        a.extend(["-ss".to_string(), s.from.to_string()]);
    }
    if let Some(t) = s.to {
        a.extend(["-to".to_string(), t.to_string()]);
    }
    a
}

fn ffmpeg(parts: &[Vec<String>]) -> Step {
    Step::new("ffmpeg", parts.concat())
}

fn input() -> Vec<String> {
    vec!["-i".into(), IN.into()]
}

fn output() -> Vec<String> {
    vec![OUT.into()]
}

/// The picture and, if there is one, the sound; no covers, subtitles or data.
fn tracks(i: &Info) -> Vec<String> {
    words(if i.audio.is_some() {
        "-map 0:V:0 -map 0:a:0"
    } else {
        "-map 0:V:0"
    })
}

fn sound(i: &Info, rate: &str, copy: bool) -> Vec<String> {
    match i.audio.as_deref() {
        None => Vec::new(),
        Some("aac") if copy => words("-c:a copy"),
        Some(_) => words(&format!("-c:a aac -b:a {rate}")),
    }
}

const WEB: &str = "-movflags +faststart";

/// Encodes with one pass at a quality.
fn encode(i: &Info, t: &Tools, q: Quality, span: &Span) -> Step {
    let video = match t.encoder {
        Encoder::X264 => {
            let crf = match q {
                Quality::High => 18,
                Quality::Good => 21,
                Quality::Small => 28,
            };
            format!("-c:v libx264 -crf {crf} -pix_fmt yuv420p")
        }
        Encoder::OpenH264 => {
            let bits = match q {
                Quality::High => 0.16,
                Quality::Good => 0.11,
                Quality::Small => 0.05,
            };
            openh264((pixels_per_second(i) * bits / 1000.0) as u64)
        }
    };
    let rate = if matches!(q, Quality::Small) {
        "128k"
    } else {
        "192k"
    };
    let whole = *span == Span::default();
    ffmpeg(&[
        cut(span),
        input(),
        tracks(i),
        with_filters(&filters(i, t, None, true)),
        words(&video),
        // A copied sound would start a little beside the cut.
        sound(i, rate, whole),
        words(WEB),
        output(),
    ])
}

fn openh264(kbits: u64) -> String {
    let k = kbits.max(100);
    format!("-c:v libopenh264 -rc_mode bitrate -b:v {k}k -pix_fmt yuv420p")
}

fn pixels_per_second(i: &Info) -> f64 {
    f64::from(i.width) * f64::from(i.height) * i.fps.clamp(1.0, 60.0)
}

/// How to fill a size: bits per second for the picture and the sound, and the short side.
#[derive(Debug, PartialEq)]
struct Budget {
    video: u64,
    audio: u64,
    short: Option<u32>,
}

fn budget(i: &Info, limit: u64) -> Option<Budget> {
    // The container takes about 2 %.
    let total = (limit as f64 * 8.0 * 0.97 / i.seconds) as u64;
    let audio = match (&i.audio, total) {
        (None, _) => 0,
        (_, 1_000_000..) => 128_000,
        (_, 400_000..) => 96_000,
        (_, 200_000..) => 64_000,
        _ => 32_000,
    };
    let video = total.checked_sub(audio).filter(|v| *v >= 40_000)?;
    Some(Budget {
        video,
        audio,
        short: short_side(i, video),
    })
}

/// A smaller picture when there are too few bits for this one.
fn short_side(i: &Info, video: u64) -> Option<u32> {
    let own = i.width.min(i.height);
    let enough = |short: u32| {
        let scale = f64::from(short) / f64::from(own.max(1));
        video as f64 / (pixels_per_second(i) * scale * scale) >= 0.04
    };
    if own <= 240 || enough(own) {
        return None;
    }
    let sides = [1080, 720, 540, 480, 360, 240];
    let fits = sides.into_iter().find(|s| *s < own && enough(*s));
    Some(fits.unwrap_or(240))
}

/// `video` bits per second: two passes with x264, one with OpenH264.
fn fitted(i: &Info, t: &Tools, b: &Budget, video: u64) -> Vec<Step> {
    let scale = b.short.map(|s| {
        if i.width > i.height {
            format!("scale=-2:{s}")
        } else {
            format!("scale={s}:-2")
        }
    });
    let f = with_filters(&filters(i, t, scale, true));
    let kbits = video / 1000;
    let last = |codec: String| {
        ffmpeg(&[
            input(),
            tracks(i),
            f.clone(),
            words(&codec),
            sound(i, &format!("{}k", b.audio / 1000), false),
            words(WEB),
            output(),
        ])
    };
    match t.encoder {
        Encoder::X264 => {
            let codec = |pass: u32| {
                let c = "-c:v libx264 -pix_fmt yuv420p";
                format!("{c} -b:v {kbits}k -pass {pass} -passlogfile {LOG}")
            };
            let first = ffmpeg(&[
                input(),
                words("-map 0:V:0"),
                f.clone(),
                words(&codec(1)),
                words("-f null /dev/null"),
            ]);
            vec![first, last(codec(2))]
        }
        Encoder::OpenH264 => vec![last(openh264(kbits))],
    }
}

fn small(run: Run, i: &Info, t: &Tools, limit: Option<u64>) -> Result<Done> {
    let Some(limit) = limit else {
        let step = encode(i, t, Quality::Small, &Span::default());
        run.show(&step);
        if run.dry() {
            return Ok(Done::Dry);
        }
        run.exec(&step, Some(i.seconds))?;
        if run.size()? >= run.before {
            return Ok(Done::Nothing(
                "cannot be made smaller without a size".into(),
            ));
        }
        return run.publish();
    };
    if run.before <= limit {
        let now = args::human(run.before);
        return Ok(Done::Nothing(format!("is small enough already ({now})")));
    }
    if i.seconds <= 0.0 {
        bail!("the file does not say how long the video is; convert it to mp4 first");
    }
    let (size, long) = (args::human(limit), args::clock(i.seconds));
    let too_small = || format!("{size} is too small for {long} of video; trim it first");
    let b = budget(i, limit).with_context(too_small)?;
    let mut video = b.video;
    // Encoders miss the size a little, most of all with few bits.
    for _ in 0..5 {
        let steps = fitted(i, t, &b, video);
        steps.iter().for_each(|s| run.show(s));
        if run.dry() {
            return Ok(Done::Dry);
        }
        for s in &steps {
            run.exec(s, Some(i.seconds))?;
        }
        let n = run.size()?;
        if n <= limit {
            return run.publish();
        }
        video = (video as f64 * (limit as f64 / n as f64) * 0.96) as u64;
        if video < 20_000 {
            break;
        }
        eprintln!("  {} is too large, again", args::human(n));
    }
    bail!(too_small())
}

pub fn run(work: &Work, file: &str, job: &Job) -> Result<Done> {
    let ask = [
        "-v",
        "error",
        "-of",
        "json",
        "-show_format",
        "-show_streams",
    ];
    let i = info(&work.ask("ffprobe", &ask, Some(file))?)?;
    let from = extension(Path::new(file));
    let tools = || -> Result<Tools> {
        let list = work.ask("ffmpeg", &["-hide_banner", "-encoders"], None)?;
        let encoder = h264_encoder(&list)
            .context("this ffmpeg cannot write H.264: magic doctor shows how to change that")?;
        let tonemap = i.hdr
            && work
                .ask("ffmpeg", &["-hide_banner", "-filters"], None)?
                .contains(" zscale ");
        if i.hdr && !tonemap {
            eprintln!("{file}: an HDR video, and this ffmpeg has no zscale: colours can look pale");
        }
        Ok(Tools { encoder, tonemap })
    };
    let seconds = |s: &Span| -> Result<f64> {
        if i.seconds > 0.0 && s.from >= i.seconds {
            bail!("the video is only {} long", args::clock(i.seconds));
        }
        Ok(s.to.unwrap_or(i.seconds).min(i.seconds) - s.from)
    };
    let one = |suffix: &str, ext: &str, step: Step, seconds: f64| -> Result<Done> {
        let run = work.open(file, suffix, ext)?;
        run.show(&step);
        if run.dry() {
            return Ok(Done::Dry);
        }
        run.exec(&step, Some(seconds))?;
        run.publish()
    };
    match job {
        Job::Small(limit) => small(work.open(file, "-small", "mp4")?, &i, &tools()?, *limit),
        Job::Convert(_) => {
            let plays = i.codec == "h264" && i.pixels == "yuv420p";
            let sound_plays = i.audio.as_deref().is_none_or(|a| a == "aac");
            if from == "mp4" && plays && sound_plays {
                return Ok(Done::Nothing(
                    "is an MP4 that plays everywhere already".into(),
                ));
            }
            let step = if plays {
                // The same picture in another box: at once and without loss.
                ffmpeg(&[
                    input(),
                    tracks(&i),
                    words("-c:v copy"),
                    sound(&i, "192k", true),
                    words(WEB),
                    output(),
                ])
            } else {
                encode(&i, &tools()?, Quality::Good, &Span::default())
            };
            one("", "mp4", step, i.seconds)
        }
        Job::Trim { span, fast } => {
            let len = seconds(span)?;
            if *fast {
                let copy = words("-c copy -avoid_negative_ts make_zero");
                let step = ffmpeg(&[cut(span), input(), tracks(&i), copy, output()]);
                return one("-trim", &from, step, len);
            }
            one(
                "-trim",
                "mp4",
                encode(&i, &tools()?, Quality::High, span),
                len,
            )
        }
        Job::Gif { span, width, fps } => {
            let len = seconds(span)?;
            let tonemap = i.hdr && tools().is_ok_and(|t| t.tonemap);
            one("", "gif", gif(&i, tonemap, span, *width, *fps), len)
        }
        Job::Sound(to) => {
            let codec = i.audio.as_deref().context("the video has no sound")?;
            let how = match (to.as_str(), codec) {
                ("m4a", "aac") => "-c:a copy",
                ("m4a", _) => "-c:a aac -b:a 192k",
                ("wav", _) => "-c:a pcm_s16le",
                _ => "-c:a libmp3lame -q:a 2",
            };
            let step = ffmpeg(&[input(), words("-map 0:a:0"), words(how), output()]);
            one("", to, step, i.seconds)
        }
        Job::Mute => {
            let step = ffmpeg(&[input(), words("-map 0:V:0 -c copy"), output()]);
            one("-muted", &from, step, i.seconds)
        }
        Job::Strip => {
            // `tracks` leaves out the data track where phones note every position.
            let clean = words("-map_metadata -1 -map_chapters -1 -c copy");
            let step = ffmpeg(&[input(), tracks(&i), clean, output()]);
            one("-clean", &from, step, i.seconds)
        }
        Job::Resize(_) => bail!("resize is for pictures"),
    }
}

fn gif(i: &Info, tonemap: bool, span: &Span, width: u32, fps: u32) -> Step {
    let tools = Tools {
        encoder: Encoder::X264,
        tonemap,
    };
    let scale = (width < i.width).then(|| format!("scale={width}:-1:flags=lanczos"));
    let mut f = vec![format!("fps={fps}")];
    f.extend(filters(i, &tools, scale, false));
    // Its own colours for this video, or the GIF looks grainy.
    f.push("split[a][b];[a]palettegen[p];[b][p]paletteuse".into());
    ffmpeg(&[cut(span), input(), with_filters(&f), output()])
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: &str = r#"{"streams":[
        {"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}},
        {"codec_type":"video","codec_name":"hevc","pix_fmt":"yuv420p10le","width":3840,
         "height":2160,"avg_frame_rate":"60000/1001","color_transfer":"arib-std-b67",
         "side_data_list":[{"side_data_type":"DOVI"},{"rotation":-90}]},
        {"codec_type":"audio","codec_name":"aac"}],
        "format":{"duration":"60.5"}}"#;

    fn plain(width: u32, height: u32, seconds: f64) -> Info {
        Info {
            seconds,
            codec: "h264".into(),
            pixels: "yuv420p".into(),
            width,
            height,
            fps: 30.0,
            hdr: false,
            audio: Some("aac".into()),
        }
    }

    const X264: Tools = Tools {
        encoder: Encoder::X264,
        tonemap: true,
    };

    #[test]
    fn reads_a_phone_video() {
        let i = info(PHONE).unwrap();
        assert_eq!((i.width, i.height, i.hdr), (2160, 3840, true));
        assert_eq!((i.codec.as_str(), i.seconds), ("hevc", 60.5));
        assert!((i.fps - 59.94).abs() < 0.01);
        assert_eq!(i.audio.as_deref(), Some("aac"));
        assert!(info(r#"{"streams":[],"format":{}}"#).is_err());
    }

    #[test]
    fn hdr_becomes_normal_colours() {
        let i = info(PHONE).unwrap();
        let line = |t: &Tools| encode(&i, t, Quality::Good, &Span::default()).shown("a", "b");
        assert!(line(&X264).contains("tonemap=hable"));
        let without = Tools {
            tonemap: false,
            ..X264
        };
        assert!(!line(&without).contains("zscale"));
    }

    #[test]
    fn budgets() {
        // One minute of 1080p in 10 MB: 1.3 Mbit/s are too few for 1080p.
        let b = budget(&plain(1920, 1080, 60.0), 10_000_000).unwrap();
        assert_eq!((b.audio, b.short), (128_000, Some(720)));
        assert!((1_100_000..1_200_000).contains(&b.video), "{b:?}");
        // Plenty: the picture stays.
        assert_eq!(
            budget(&plain(1920, 1080, 10.0), 10_000_000).unwrap().short,
            None
        );
        // An hour in 10 MB.
        assert_eq!(budget(&plain(1920, 1080, 3600.0), 10_000_000), None);
    }

    #[test]
    fn scales_the_short_side() {
        let b = |s| Budget {
            video: 500_000,
            audio: 64_000,
            short: Some(s),
        };
        let last = |i: &Info| fitted(i, &X264, &b(720), 500_000)[1].shown("a.mov", "b.mp4");
        assert!(last(&plain(1920, 1080, 60.0)).contains("scale=-2:720"));
        assert!(last(&plain(1080, 1920, 60.0)).contains("scale=720:-2"));
    }

    #[test]
    fn encoders() {
        assert_eq!(
            h264_encoder(" V....D libx264  x\n V.... libopenh264 y"),
            Some(Encoder::X264)
        );
        assert_eq!(
            h264_encoder(" V....D libx264rgb\n V.... libopenh264 y"),
            Some(Encoder::OpenH264)
        );
        assert_eq!(h264_encoder(" V..... mpeg4"), None);
        let t = Tools {
            encoder: Encoder::OpenH264,
            tonemap: false,
        };
        let s = encode(
            &plain(1920, 1080, 9.0),
            &t,
            Quality::Small,
            &Span::default(),
        );
        assert!(
            s.shown("a", "b")
                .contains("-c:v libopenh264 -rc_mode bitrate -b:v 3110k")
        );
    }

    #[test]
    fn commands() {
        let i = plain(641, 360, 9.0);
        let span = Span {
            from: 1.5,
            to: Some(4.0),
        };
        assert_eq!(
            encode(&i, &X264, Quality::High, &span).shown("a.mov", "a-trim.mp4"),
            "ffmpeg -ss 1.5 -to 4 -i a.mov -map 0:V:0 -map 0:a:0 \
             -vf 'scale=trunc(iw/2)*2:trunc(ih/2)*2' -c:v libx264 -crf 18 -pix_fmt yuv420p \
             -c:a aac -b:a 192k -movflags +faststart a-trim.mp4"
        );
        assert_eq!(
            gif(&i, false, &Span::default(), 320, 12).shown("a.mp4", "a.gif"),
            "ffmpeg -i a.mp4 -vf 'fps=12,scale=320:-1:flags=lanczos,\
             split[a][b];[a]palettegen[p];[b][p]paletteuse' a.gif"
        );
        assert!(
            !gif(&i, false, &span, 800, 12)
                .shown("a", "b")
                .contains("scale")
        );
    }
}
