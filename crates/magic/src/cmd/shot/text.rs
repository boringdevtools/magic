//! `magic shot text`: what stands in a part of the screen, as text: a QR code (zbarimg), else letters
//! (tesseract).

use anyhow::{Context, Result, bail};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Tesseract is slow with more, and guesses worse.
const LANGUAGES: usize = 3;
/// Letters on a screen are small for it: 4 times their size at scale 1 reads best.
const ZOOM: u32 = 4;
const WIDEST: u32 = 8000;

fn output(program: &str, args: &[&str], input: Option<&[u8]>) -> Result<Output> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("run {program}"))?;
    let stdin = child.stdin.take();
    std::thread::scope(|s| {
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            s.spawn(move || stdin.write_all(input));
        }
        Ok(child.wait_with_output()?)
    })
}

/// Width and height, from the head of a PNG.
fn size(png: &[u8]) -> Option<(u32, u32)> {
    let n = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
    png.starts_with(b"\x89PNG").then_some((n(16)?, n(20)?))
}

/// The width in a geometry of slurp, `x,y wxh`.
fn width(geometry: &str) -> Option<u32> {
    geometry.split_once(' ')?.1.split_once('x')?.0.parse().ok()
}

/// How much larger to make it: less on a screen with a scale, which has more pixels already.
fn zoom(pixels: u32, logical: Option<u32>) -> u32 {
    let scale = logical.map_or(1, |l| (pixels + l / 2) / l.max(1)).max(1);
    (ZOOM / scale).min(WIDEST / pixels.max(1)).max(1)
}

/// The installed ones, unless the config names some.
fn languages(config: &str, listed: &str) -> String {
    if !config.trim().is_empty() {
        return config.trim().into();
    }
    let all: Vec<&str> = listed
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|l| !l.is_empty() && !matches!(*l, "osd" | "equ"))
        .collect();
    if all.is_empty() || all.len() > LANGUAGES {
        return "eng".into();
    }
    all.join("+")
}

/// Dark letters on white, with a margin.
fn clear(png: &[u8], logical: Option<u32>) -> Option<Vec<u8>> {
    let ffmpeg = |filter: &str, format: &str| {
        let args = [
            "-v",
            "error",
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-vf",
            filter,
            "-f",
        ];
        let codec: &[&str] = match format {
            "image2pipe" => &["image2pipe", "-c:v", "png", "pipe:1"],
            _ => &["rawvideo", "pipe:1"],
        };
        let out = output("ffmpeg", &[&args[..], codec].concat(), Some(png)).ok()?;
        (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
    };
    let zoom = zoom(size(png)?.0, logical);
    // The average of all pixels.
    let light = ffmpeg("scale=1:1:flags=area,format=gray", "rawvideo")?[0];
    let negate = if light < 128 { ",negate" } else { "" };
    let filter = format!(
        "format=gray{negate},scale=iw*{zoom}:-1:flags=lanczos,normalize,pad=iw+80:ih+80:40:40:white"
    );
    ffmpeg(&filter, "image2pipe")
}

/// Without the empty lines around and the spaces at the ends of lines.
fn tidy(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let text = lines.join("\n");
    text.trim_matches(['\n', '\u{c}']).to_owned()
}

/// What `png` shows; empty if nothing can be read.
pub fn read(png: &Path, geometry: &str, languages_of_config: &str) -> Result<String> {
    let have = crate::cmd::common::have;
    if have("zbarimg") {
        // No other codes: it finds some in the lines of a table.
        let only = [
            "-q",
            "--raw",
            "-Sdisable",
            "-Sqrcode.enable",
            &png.display().to_string(),
        ];
        let found = output("zbarimg", &only, None)?;
        let text = tidy(&String::from_utf8_lossy(&found.stdout));
        if found.status.success() && !text.is_empty() {
            return Ok(text);
        }
    }
    if !have("tesseract") {
        bail!(
            "tesseract is missing (sudo dnf install tesseract tesseract-langpack-deu; zbar for QR codes)"
        );
    }
    let listed = output("tesseract", &["--list-langs"], None)?;
    let languages = languages(
        languages_of_config,
        &String::from_utf8_lossy(&listed.stdout),
    );
    let raw = std::fs::read(png)?;
    let image = clear(&raw, width(geometry)).unwrap_or(raw);
    // 6: one block of text, so that nothing is taken for a column.
    let args = ["-", "-", "--psm", "6", "-l", &languages];
    let out = output("tesseract", &args, Some(&image))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        bail!("tesseract: {}", said.lines().next().unwrap_or("failed"));
    }
    Ok(tidy(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_letters_get_larger() {
        assert_eq!(zoom(640, Some(640)), 4);
        assert_eq!(zoom(1280, Some(640)), 2);
        assert_eq!(zoom(960, Some(640)), 2);
        assert_eq!(zoom(5000, Some(5000)), 1);
        assert_eq!((zoom(3000, None), zoom(9000, None)), (2, 1));
        assert_eq!(width("-10,40 640x62"), Some(640));
        assert_eq!(
            size(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x02\x80\0\0\0\x3e"),
            Some((640, 62))
        );
        assert_eq!(size(b"GIF"), None);
    }

    #[test]
    fn languages_that_are_there() {
        let listed = "List of available languages in \"/x\" (3):\ndeu\neng\nosd\n";
        assert_eq!(languages("", listed), "deu+eng");
        assert_eq!(languages(" fra ", listed), "fra");
        assert_eq!(languages("", "List\n"), "eng");
        assert_eq!(languages("", "List\na\nb\nc\nd\n"), "eng");
    }

    #[test]
    fn text_keeps_its_indent() {
        assert_eq!(tidy("\n\n  a  \n\n b\n\x0c"), "  a\n\n b");
    }
}
