//! `magic media` against the real ffmpeg and ImageMagick (each test is skipped without them).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

use crate::common::{code, err, out};

fn have(bin: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|d| d.join(bin).is_file())
}

fn im() -> Option<&'static str> {
    ["magick", "convert"].into_iter().find(|b| have(b))
}

/// Skips the test (returns) when the tools are missing.
macro_rules! need {
    (video) => {
        if !have("ffmpeg") || !have("ffprobe") {
            eprintln!("skipped: no ffmpeg");
            return;
        }
    };
    (image) => {
        if im().is_none() {
            eprintln!("skipped: no ImageMagick");
            return;
        }
    };
}

fn tool(bin: &str, dir: &Path, args: &[&str]) -> String {
    let o = Command::new(bin)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{bin} {args:?}: {}", err(&o));
    out(&o)
}

struct W(TempDir);

impl W {
    fn new() -> W {
        W(tempfile::tempdir().unwrap())
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn len(&self, name: &str) -> u64 {
        fs::metadata(self.at(name))
            .unwrap_or_else(|e| panic!("{name}: {e}"))
            .len()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_magic"))
            .arg("media")
            .args(args)
            .current_dir(self.0.path())
            .output()
            .unwrap()
    }

    /// Runs, expects success and returns the lines of stdout: the new files.
    fn ok(&self, args: &[&str]) -> Vec<String> {
        let o = self.run(args);
        assert_eq!(code(&o), 0, "{args:?}: {}", err(&o));
        self.no_leftovers();
        out(&o).lines().map(String::from).collect()
    }

    fn no_leftovers(&self) {
        for e in fs::read_dir(self.0.path()).unwrap() {
            let n = e.unwrap().file_name().into_string().unwrap();
            assert!(!n.starts_with(".magic-media"), "left behind: {n}");
        }
    }

    fn image(&self, name: &str, size: &str) {
        let args = ["-size", size, "-seed", "3", "plasma:red-blue", name];
        tool(im().unwrap(), self.0.path(), &args);
    }

    /// Six seconds with sound.
    fn video(&self, name: &str, more: &[&str]) {
        let src = "testsrc2=s=640x360:r=25:d=6";
        let mut a = vec!["-v", "error", "-f", "lavfi", "-i", src];
        a.extend(["-f", "lavfi", "-i", "sine=440:d=6"]);
        a.extend(more);
        a.push(name);
        tool("ffmpeg", self.0.path(), &a);
    }

    fn dims(&self, name: &str) -> String {
        let args = [name, "-format", "%wx%h", "info:"];
        tool(im().unwrap(), self.0.path(), &args)
    }

    fn probe(&self, name: &str, what: &str) -> String {
        let a = ["-v", "error", "-show_entries", what, "-of", "csv=p=0", name];
        tool("ffprobe", self.0.path(), &a).trim().to_string()
    }

    fn seconds(&self, name: &str) -> f64 {
        self.probe(name, "format=duration").parse().unwrap()
    }
}

#[test]
fn image_small_meets_the_size_and_keeps_the_original() {
    need!(image);
    let w = W::new();
    w.image("a b.jpg", "1600x1200");
    let before = fs::read(w.at("a b.jpg")).unwrap();
    assert_eq!(w.ok(&["small", "a b.jpg", "150kb"]), ["a b-small.jpg"]);
    let n = w.len("a b-small.jpg");
    assert!(n <= 150_000 && n > 75_000, "{n}");
    assert_eq!(fs::read(w.at("a b.jpg")).unwrap(), before);
    // A second run takes the next free name.
    assert_eq!(w.ok(&["small", "a b.jpg", "150kb"]), ["a b-small-2.jpg"]);
    // Nothing to do: no file.
    assert!(w.ok(&["small", "a b.jpg", "50mb"]).is_empty());
}

#[test]
fn image_small_shrinks_when_quality_is_not_enough() {
    need!(image);
    let w = W::new();
    w.image("a.png", "1600x1200");
    assert_eq!(w.ok(&["small", "a.png", "12kb"]), ["a-small.webp"]);
    assert!(w.len("a-small.webp") <= 12_000);
}

#[test]
fn image_resize_many() {
    need!(image);
    let w = W::new();
    w.image("a.jpg", "800x600");
    w.image("b.png", "600x800");
    let names = w.ok(&["resize", "a.jpg", "b.png", "400"]);
    assert_eq!(names, ["a-resized.jpg", "b-resized.png"]);
    assert_eq!(w.dims("a-resized.jpg"), "400x300");
    assert_eq!(w.dims("b-resized.png"), "300x400");
    w.ok(&["resize", "a.jpg", "50%", "-o", "half.jpg"]);
    assert_eq!(w.dims("half.jpg"), "400x300");
    // Never larger.
    w.ok(&["resize", "a.jpg", "5000", "-o", "same.jpg"]);
    assert_eq!(w.dims("same.jpg"), "800x600");
}

#[test]
fn odd_names_are_only_names() {
    need!(image);
    let w = W::new();
    w.image("plain.jpg", "80x60");
    let odd = ["a[1].jpg", "x:y %d *.jpg", "-dash.jpg", "@list.jpg"];
    for n in odd {
        fs::copy(w.at("plain.jpg"), w.at(n)).unwrap();
    }
    for n in odd {
        let stem = n.strip_suffix(".jpg").unwrap();
        assert_eq!(
            w.ok(&["resize", "--", n, "40"]),
            [format!("{stem}-resized.jpg")]
        );
        assert_eq!(
            fs::read(w.at(n)).unwrap(),
            fs::read(w.at("plain.jpg")).unwrap()
        );
    }
}

#[test]
fn image_convert() {
    need!(image);
    let w = W::new();
    w.image("a.png", "80x60");
    assert_eq!(w.ok(&["convert", "a.png", "jpg"]), ["a.jpg"]);
    assert!(fs::read(w.at("a.jpg")).unwrap().starts_with(&[0xff, 0xd8]));
    let o = w.run(&["convert", "a.png", "mp4"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
}

/// ImageMagick writes another format, and says so only in a warning, when it cannot write AVIF.
#[test]
fn never_a_wrong_format() {
    need!(image);
    let w = W::new();
    w.image("a.png", "80x60");
    let o = w.run(&["convert", "a.png", "avif"]);
    w.no_leftovers();
    if code(&o) == 0 {
        assert_eq!(&fs::read(w.at("a.avif")).unwrap()[4..8], b"ftyp");
    } else {
        assert!(!w.at("a.avif").exists());
        assert!(err(&o).contains("cannot write AVIF"), "{}", err(&o));
    }
}

/// A JPEG with an EXIF block that has a GPS position (N 48 0 0), orientation 6 and a comment.
fn with_gps(plain: &[u8]) -> Vec<u8> {
    let mut t: Vec<u8> = b"Exif\0\0MM\0\x2a\0\0\0\x08".to_vec();
    t.extend(b"\0\x02"); // two entries at 8
    t.extend(b"\x01\x12\0\x03\0\0\0\x01\0\x06\0\0"); // orientation 6
    t.extend(b"\x88\x25\0\x04\0\0\0\x01\0\0\0\x26"); // GPS block at 38
    t.extend([0; 4]);
    t.extend(b"\0\x02");
    t.extend(b"\0\x01\0\x02\0\0\0\x02N\0\0\0");
    t.extend(b"\0\x02\0\x05\0\0\0\x03\0\0\0\x44"); // latitude at 68
    t.extend([0; 4]);
    for n in [48u32, 1, 0, 1, 0, 1] {
        t.extend(n.to_be_bytes());
    }
    let mut v = plain[..2].to_vec();
    for (marker, body) in [(0xe1, &t[..]), (0xfe, b"at home")] {
        v.extend([0xff, marker]);
        v.extend((body.len() as u16 + 2).to_be_bytes());
        v.extend(body);
    }
    v.extend(&plain[2..]);
    v
}

#[test]
fn image_strip_removes_the_place_and_keeps_it_upright() {
    need!(image);
    let w = W::new();
    w.image("plain.jpg", "80x60");
    let plain = fs::read(w.at("plain.jpg")).unwrap();
    fs::write(w.at("a.jpg"), with_gps(&plain)).unwrap();
    let gps = |n: &str| {
        let args = [n, "-format", "%[EXIF:GPSLatitude]", "info:"];
        tool(im().unwrap(), w.0.path(), &args).contains("48")
    };
    assert!(gps("a.jpg"), "the test picture has no position");
    assert_eq!(w.ok(&["strip", "a.jpg"]), ["a-clean.jpg"]);
    let new = fs::read(w.at("a-clean.jpg")).unwrap();
    let has = |b: &[u8]| new.windows(b.len()).any(|x| x == b);
    assert!(!has(b"Exif") && !has(b"at home"));
    assert_eq!(w.dims("a-clean.jpg"), "60x80");
}

#[test]
fn video_small_meets_the_size() {
    need!(video);
    let w = W::new();
    w.video("a.mp4", &["-c:v", "libx264", "-qp", "5", "-c:a", "aac"]);
    assert!(w.len("a.mp4") > 1_000_000);
    assert_eq!(w.ok(&["small", "a.mp4", "400kb"]), ["a-small.mp4"]);
    let n = w.len("a-small.mp4");
    assert!(n <= 400_000 && n > 250_000, "{n}");
    assert!((w.seconds("a-small.mp4") - 6.0).abs() < 0.2);
    assert_eq!(w.probe("a-small.mp4", "stream=codec_name"), "h264\naac");
    // Without a size: just smaller.
    w.ok(&["small", "a.mp4", "-o", "b.mp4"]);
    assert!(w.len("b.mp4") < w.len("a.mp4"));
    // Not possible: an error, no file.
    let o = w.run(&["small", "a.mp4", "5kb"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("too small"), "{}", err(&o));
}

/// Fedora's ffmpeg has OpenH264 instead of x264. Here x264 plays its part, in one pass.
#[test]
fn video_small_without_x264() {
    need!(video);
    let w = W::new();
    w.video("a.mp4", &["-c:v", "libx264", "-qp", "5", "-c:a", "aac"]);
    let bin = tempfile::tempdir().unwrap();
    let real = tool("sh", bin.path(), &["-c", "command -v ffmpeg"]);
    let body = format!(
        "for a; do shift; case \"$a\" in\n\
         -encoders) echo ' V....D libopenh264 x'; exit;;\n\
         -rc_mode) skip=1; continue;;\n\
         libopenh264) a=libx264;;\n\
         *) if [ \"$skip\" ]; then skip=; continue; fi;;\n\
         esac; set -- \"$@\" \"$a\"; done\nexec {} \"$@\"",
        real.trim()
    );
    crate::transcribe::script(&bin.path().join("ffmpeg"), &body);
    let path = std::env::var("PATH").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(["media", "small", "a.mp4", "300kb"])
        .env("PATH", format!("{}:{path}", bin.path().display()))
        .current_dir(w.0.path())
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("libopenh264") && !err(&o).contains("-pass"));
    let n = w.len("a-small.mp4");
    assert!(n <= 300_000 && n > 150_000, "{n}");
}

#[test]
fn video_trim_is_exact() {
    need!(video);
    let w = W::new();
    w.video("a.mp4", &["-c:v", "libx264", "-c:a", "aac"]);
    assert_eq!(w.ok(&["trim", "a.mp4", "0:01.5", "0:04"]), ["a-trim.mp4"]);
    let s = w.seconds("a-trim.mp4");
    assert!((s - 2.5).abs() < 0.1, "{s}");
    w.ok(&["trim", "a.mp4", "4", "-o", "end.mp4"]);
    assert!((w.seconds("end.mp4") - 2.0).abs() < 0.1);
    w.ok(&["trim", "--fast", "a.mp4", "0", "2", "-o", "fast.mp4"]);
    assert!(w.seconds("fast.mp4") < 3.0);
    let o = w.run(&["trim", "a.mp4", "9"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("0:06"), "{}", err(&o));
}

#[test]
fn video_convert_copies_what_already_fits() {
    need!(video);
    let w = W::new();
    w.video(
        "a.mkv",
        &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"],
    );
    let o = w.run(&["convert", "a.mkv", "mp4"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("-c:v copy"), "{}", err(&o));
    assert_eq!(w.probe("a.mp4", "stream=codec_name"), "h264\naac");
    w.video("b.avi", &["-c:v", "mpeg4", "-c:a", "mp3"]);
    w.ok(&["convert", "b.avi", "mp4"]);
    assert!(w.probe("b.mp4", "stream=codec_name").starts_with("h264"));
}

#[test]
fn video_gif_sound_mute_strip() {
    need!(video);
    let w = W::new();
    let place = [
        "-metadata",
        "location=+48.0000+011.0000/",
        "-c:v",
        "libx264",
    ];
    w.video("a.mp4", &place);
    assert!(w.probe("a.mp4", "format_tags=location").contains("48"));
    assert_eq!(
        w.ok(&["gif", "a.mp4", "1", "3", "--width", "200"]),
        ["a.gif"]
    );
    assert!(w.probe("a.gif", "stream=width").starts_with("200"));
    assert!((w.seconds("a.gif") - 2.0).abs() < 0.2);
    assert_eq!(w.ok(&["sound", "a.mp4"]), ["a.mp3"]);
    assert_eq!(w.probe("a.mp3", "stream=codec_name"), "mp3");
    assert_eq!(w.ok(&["mute", "a.mp4"]), ["a-muted.mp4"]);
    assert_eq!(w.probe("a-muted.mp4", "stream=codec_type"), "video");
    assert_eq!(w.ok(&["strip", "a.mp4"]), ["a-clean.mp4"]);
    let all = fs::read(w.at("a-clean.mp4")).unwrap();
    assert!(!all.windows(8).any(|x| x == b"+48.0000"));
    let o = w.run(&["sound", "a-muted.mp4"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("no sound"), "{}", err(&o));
}

#[test]
fn dry_run_shows_the_command_and_writes_nothing() {
    need!(video);
    let w = W::new();
    w.video("a.mp4", &["-c:v", "libx264"]);
    let o = w.run(&["-n", "small", "a.mp4", "300kb"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("ffmpeg -i a.mp4 "), "{}", out(&o));
    assert!(out(&o).contains(" a-small.mp4\n"), "{}", out(&o));
    assert_eq!(fs::read_dir(w.0.path()).unwrap().count(), 1);
}

#[test]
fn one_bad_file_does_not_stop_the_others() {
    need!(image);
    let w = W::new();
    w.image("b.jpg", "80x60");
    fs::write(w.at("a.jpg"), "no picture").unwrap();
    let o = w.run(&["resize", "a.jpg", "b.jpg", "40"]);
    assert_eq!(code(&o), 1);
    assert_eq!(out(&o), "b-resized.jpg\n");
    assert!(err(&o).contains("a.jpg"), "{}", err(&o));
    w.no_leftovers();
}

#[test]
fn never_overwrites_the_named_output() {
    need!(image);
    let w = W::new();
    w.image("a.jpg", "80x60");
    fs::write(w.at("b.jpg"), "mine").unwrap();
    let o = w.run(&["resize", "a.jpg", "40", "-o", "b.jpg"]);
    assert_eq!(code(&o), 1);
    assert_eq!(fs::read(w.at("b.jpg")).unwrap(), b"mine");
    w.no_leftovers();
}

#[test]
fn usage_errors() {
    let w = W::new();
    fs::write(w.at("a.mp4"), "").unwrap();
    fs::write(w.at("a.txt"), "").unwrap();
    for args in [
        &["small", "none.mp4", "10mb"][..],
        &["small", "a.txt"],
        &["resize", "a.mp4", "50%"],
        &["resize", "a.mp4"],
        &["trim", "a.mp4"],
        &["trim", "a.mp4", "5", "3"],
        &["convert", "a.mp4", "docx"],
    ] {
        assert_eq!(code(&w.run(args)), 2, "{args:?}");
    }
}
