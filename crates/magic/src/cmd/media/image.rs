//! Pictures, with ImageMagick 7 (`magick`) or 6 (`convert`).

use std::path::Path;

use anyhow::{Result, bail};

use super::Job;
use super::args::{self, extension};
use super::exec::{Done, IN, OUT, Run, Step, Work};
use crate::cmd::common::have;

/// Below this quality a smaller picture looks better than a worse one.
const LOWEST: u32 = 40;
const HIGHEST: u32 = 92;

fn program() -> Result<&'static str> {
    ["magick", "convert"]
        .into_iter()
        .find(|b| have(b))
        .ok_or_else(|| anyhow::anyhow!("ImageMagick is not installed: magic doctor shows how"))
}

/// The format of the new file.
fn target(job: &Job, from: &str) -> String {
    let to = match (job, from) {
        (Job::Convert(f), _) => f,
        // Few programs read these.
        (_, "heic" | "heif") => "jpg",
        // PNG has no quality to lower; WebP keeps its transparency.
        (Job::Small(_), "png") => "webp",
        (Job::Small(_), "tif" | "tiff" | "bmp") => "jpg",
        _ => from,
    };
    to.to_string()
}

/// The command that writes `to` from a `from`, with `more` in the middle.
fn step(bin: &'static str, from: &str, to: &str, more: &[&str]) -> Step {
    let moving = |e: &str| matches!(e, "gif" | "webp");
    let mut a: Vec<String> = Vec::new();
    let animated = moving(from) && moving(to);
    // Of a file with several pictures (a GIF, pages of a TIFF) take the first.
    let first = !animated && !matches!(from, "jpg" | "png" | "bmp");
    a.push(if first { format!("{IN}[0]") } else { IN.into() });
    a.push("-auto-orient".into());
    if animated {
        a.push("-coalesce".into());
    }
    if to == "jpg" && from != "jpg" {
        a.extend(["-background", "white", "-alpha", "remove"].map(String::from));
    }
    a.extend(more.iter().map(|s| s.to_string()));
    if animated && to == "gif" {
        a.extend(["-layers", "optimize"].map(String::from));
    }
    a.push(OUT.into());
    Step::new(bin, a)
}

pub fn run(work: &Work, file: &str, job: &Job) -> Result<Done> {
    let bin = program()?;
    let from = extension(Path::new(file));
    let to = target(job, &from);
    let plain = |suffix: &str, more: &[&str]| -> Result<Done> {
        let run = work.open(file, suffix, &to)?;
        let step = step(bin, &from, &to, more);
        run.show(&step);
        if run.dry() {
            return Ok(Done::Dry);
        }
        run.exec(&step, None)?;
        run.publish()
    };
    match job {
        Job::Resize(g) => plain("-resized", &["-resize", g]),
        Job::Convert(_) if to == from => Ok(Done::Nothing(format!("is a {to} already"))),
        Job::Convert(_) if to == "png" => plain("", &[]),
        Job::Convert(_) => plain("", &["-quality", "90"]),
        // The colour profile stays, or colours would change.
        Job::Strip => plain(
            "-clean",
            &[
                "+profile",
                "!icc,*",
                "+set",
                "comment",
                "-define",
                "png:exclude-chunks=eXIf,iTXt,tEXt,zTXt,date",
            ],
        ),
        Job::Small(limit) => small(work.open(file, "-small", &to)?, *limit, |scale, q| {
            let (scale, q) = (format!("{scale}%"), q.to_string());
            let mut more = vec!["-quality", &q];
            if scale != "100%" {
                more.splice(0..0, ["-resize", &scale]);
            }
            step(bin, &from, &to, &more)
        }),
        _ => bail!("this job is for videos"),
    }
}

/// Finds the best quality that fits into `limit`, on a smaller picture if none does.
fn small(run: Run, limit: Option<u64>, step: impl Fn(u32, u32) -> Step) -> Result<Done> {
    let end = |run: Run, step: Step| {
        run.show(&step);
        if run.dry() {
            return Ok(Done::Dry);
        }
        run.publish()
    };
    let Some(limit) = limit else {
        let step = step(100, 75);
        run.exec(&step, None)?;
        if run.size()? >= run.before {
            return Ok(Done::Nothing(
                "cannot be made smaller without a size".into(),
            ));
        }
        return end(run, step);
    };
    if run.before <= limit {
        let now = args::human(run.before);
        return Ok(Done::Nothing(format!("is small enough already ({now})")));
    }
    let size = |scale, q| -> Result<u64> {
        run.exec(&step(scale, q), None)?;
        run.size()
    };
    let mut scale = 100;
    loop {
        let n = size(scale, LOWEST)?;
        if n <= limit {
            break;
        }
        if scale <= 5 {
            bail!("{} is too small for this picture", args::human(limit));
        }
        scale = smaller(scale, n, limit);
    }
    let (mut good, mut high, mut last) = (LOWEST, HIGHEST, LOWEST);
    while good < high {
        let q = (good + high).div_ceil(2);
        last = q;
        if size(scale, q)? <= limit {
            good = q;
        } else {
            high = q - 1;
        }
    }
    if last != good {
        size(scale, good)?;
    }
    let best = step(scale, good);
    end(run, best)
}

/// The next scale to try, in percent: a guess from the area, on the large side.
fn smaller(scale: u32, size: u64, limit: u64) -> u32 {
    let guess = f64::from(scale) * (limit as f64 / size as f64).sqrt() * 1.15;
    (guess as u32).min(scale * 4 / 5).max(5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let small = Job::Small(None);
        assert_eq!(target(&small, "png"), "webp");
        assert_eq!(target(&small, "jpg"), "jpg");
        assert_eq!(target(&Job::Strip, "heic"), "jpg");
        assert_eq!(target(&Job::Strip, "png"), "png");
        assert_eq!(target(&Job::Convert("png".into()), "heic"), "png");
    }

    #[test]
    fn commands() {
        let line = |from, to, more: &[&str]| {
            let input = format!("a.{from}");
            step("magick", from, to, more).shown(&input, "b")
        };
        assert_eq!(
            line("jpg", "jpg", &["-resize", "50%"]),
            "magick a.jpg -auto-orient -resize '50%' b"
        );
        // Transparent parts would turn black in a JPEG.
        assert_eq!(
            line("png", "jpg", &[]),
            "magick a.png -auto-orient -background white -alpha remove b"
        );
        // Still pictures from several, and all of a moving one.
        assert!(line("gif", "png", &[]).contains("'a.gif[0]'"));
        assert_eq!(
            line("gif", "gif", &["-resize", "50%"]),
            "magick a.gif -auto-orient -coalesce -resize '50%' -layers optimize b"
        );
    }

    #[test]
    fn scales_go_down_to_the_end() {
        assert_eq!(smaller(100, 400, 100), 57);
        assert_eq!(smaller(100, 101, 100), 80);
        let mut s = 100;
        for _ in 0..20 {
            s = smaller(s, 101, 100);
        }
        assert_eq!(s, 5);
    }
}
