//! `magic media`: the few picture and video jobs people do often, on top of ImageMagick and
//! ffmpeg. Every job writes a new file beside the original and shows the command behind it.

mod args;
mod exec;
mod image;
mod pick;
mod video;

use std::io::IsTerminal;
use std::path::Path;

use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand};

use crate::cmd::common::usage_error;
use args::{Kind, Span};
use exec::{Done, Work};
pub use video::{Encoder, h264_encoder};

#[derive(Parser)]
#[command(
    name = "magic media",
    about = "Everyday jobs for pictures and videos. Without a job: choose from a list",
    after_help = "Examples:\n  \
magic media small demo.mp4 10mb     fits an upload limit\n  \
magic media resize *.jpg 1600       longest side 1600 pixels\n  \
magic media convert photo.heic jpg\n  \
magic media trim demo.mp4 0:05 0:20\n  \
magic media demo.mp4                choose the job for this file\n\
The original is never changed, and no file is ever overwritten: the result is a new file \
beside it (demo-small.mp4, then demo-small-2.mp4). The ffmpeg or ImageMagick command is shown, \
to copy and change.\n\
Exit: 0 ok, 1 error, 2 usage."
)]
struct Cli {
    #[command(flatten)]
    opts: Opts,
    #[command(subcommand)]
    cmd: Option<Sub>,
}

#[derive(Args, Default)]
struct Opts {
    /// The new file, or a folder for the new files
    #[arg(short, long, global = true, value_name = "PATH")]
    out: Option<String>,
    /// Print the commands and write nothing
    #[arg(short = 'n', long, global = true)]
    dry_run: bool,
}

#[derive(Subcommand)]
enum Sub {
    /// Make files smaller: to fit a size (10mb, 500kb), or without one as far as it looks good
    Small {
        #[arg(required = true, value_name = "FILE... [SIZE]")]
        args: Vec<String>,
    },
    /// Resize pictures: 50%, 1600 (longest side) or 1600x900 (fits inside); never larger
    Resize {
        #[arg(required = true, value_name = "FILE... SIZE")]
        args: Vec<String>,
    },
    /// Convert pictures to jpg, png, webp or avif, videos to mp4
    Convert {
        #[arg(required = true, value_name = "FILE... FORMAT")]
        args: Vec<String>,
    },
    /// Remove the place, camera and other hidden details
    Strip {
        #[arg(required = true, value_name = "FILE")]
        args: Vec<String>,
    },
    /// Cut a part out of a video: from 0:05 to 0:20, or to the end
    Trim {
        #[arg(required = true, value_name = "FILE... FROM [TO]")]
        args: Vec<String>,
        /// Do not encode again: at once and without loss, but the cut can be seconds off
        #[arg(long)]
        fast: bool,
    },
    /// Make a GIF of a video or a part of it
    Gif {
        #[arg(required = true, value_name = "FILE... [FROM [TO]]")]
        args: Vec<String>,
        /// In pixels; never wider than the video
        #[arg(long, default_value_t = 640, value_parser = clap::value_parser!(u32).range(16..=4096))]
        width: u32,
        /// Pictures per second
        #[arg(long, default_value_t = 12, value_parser = clap::value_parser!(u32).range(1..=50))]
        fps: u32,
    },
    /// Save the sound of a video as mp3, m4a or wav
    Sound {
        #[arg(required = true, value_name = "FILE... [FORMAT]")]
        args: Vec<String>,
    },
    /// Remove the sound of a video
    Mute {
        #[arg(required = true, value_name = "FILE")]
        args: Vec<String>,
    },
    #[command(external_subcommand)]
    Files(Vec<String>),
}

/// A job with its values.
#[derive(Clone, Debug, PartialEq)]
enum Job {
    Small(Option<u64>),
    Resize(String),
    Convert(String),
    Strip,
    Trim { span: Span, fast: bool },
    Gif { span: Span, width: u32, fps: u32 },
    Sound(String),
    Mute,
}

impl Job {
    /// Why this job cannot be done with a file of this kind.
    fn refuses(&self, kind: Kind) -> Option<String> {
        let no = |s: &str| Some(s.to_string());
        match (self, kind) {
            (Job::Small(_), Kind::Gif) => {
                no("a GIF gets much smaller as a video: magic media convert FILE mp4")
            }
            (Job::Resize(_), Kind::Video) => no("resize is for pictures; use small for videos"),
            (Job::Convert(f), _) => {
                let ok = match kind {
                    Kind::Image => args::IMAGE_FORMATS.contains(&f.as_str()),
                    Kind::Gif => f == "mp4" || args::IMAGE_FORMATS.contains(&f.as_str()),
                    Kind::Video => f == "mp4",
                };
                (!ok).then(|| match kind {
                    Kind::Video => format!(
                        "cannot convert a video to {f}, only to mp4 (see also: magic media gif, sound)"
                    ),
                    _ => format!("cannot convert a picture to {f}, only to jpg, png, webp or avif"),
                })
            }
            (Job::Trim { .. } | Job::Gif { .. } | Job::Sound(_) | Job::Mute, k)
                if k != Kind::Video =>
            {
                no("this job is for videos")
            }
            _ => None,
        }
    }
}

/// The files and the job of a command line, or what is wrong with it.
fn job(sub: Sub) -> Result<(Vec<String>, Job), String> {
    let span = |v: Vec<f64>| Span::new(v.first().copied(), v.get(1).copied());
    Ok(match sub {
        Sub::Small { args } => {
            let (files, v) = args::tail(args, 1, args::size);
            (files, Job::Small(v.first().copied()))
        }
        Sub::Resize { args } => {
            let (files, mut v) = args::tail(args, 1, args::geometry);
            let to = v
                .pop()
                .ok_or("to which size? 50%, 1600 (longest side) or 1600x900")?;
            (files, Job::Resize(to))
        }
        Sub::Convert { args } => {
            let (files, mut v) = args::tail(args, 1, args::format);
            let to = v
                .pop()
                .ok_or("to which format? jpg, png, webp, avif or mp4")?;
            (files, Job::Convert(to))
        }
        Sub::Strip { args } => (args, Job::Strip),
        Sub::Trim { args, fast } => {
            let (files, v) = args::tail(args, 2, args::time);
            if v.is_empty() {
                return Err("which part? for example 0:05 0:20, or 0:05 for the rest".into());
            }
            (
                files,
                Job::Trim {
                    span: span(v)?,
                    fast,
                },
            )
        }
        Sub::Gif { args, width, fps } => {
            let (files, v) = args::tail(args, 2, args::time);
            let span = span(v)?;
            (files, Job::Gif { span, width, fps })
        }
        Sub::Sound { args } => {
            let (files, mut v) = args::tail(args, 1, args::sound_format);
            (files, Job::Sound(v.pop().unwrap_or_else(|| "mp3".into())))
        }
        Sub::Mute { args } => (args, Job::Mute),
        Sub::Files(_) => return Err("which job?".into()),
    })
}

/// The kind of an existing file.
fn known(file: &str) -> Result<Kind, String> {
    let p = Path::new(file);
    if !p.is_file() {
        return Err(format!("no such file: {file}"));
    }
    Kind::of(p).ok_or_else(|| format!("not a picture or video that I know: {file}"))
}

fn parse(argv: Vec<String>) -> Cli {
    Cli::parse_from(std::iter::once("magic media".to_string()).chain(argv))
}

pub fn run(argv: Vec<String>) -> Result<()> {
    let mut cli = parse(argv);
    let files = match cli.cmd {
        None => Some(Vec::new()),
        Some(Sub::Files(f)) => Some(f),
        ref mut sub => {
            let sub = sub.take().expect("a job");
            return start(sub, &cli.opts);
        }
    };
    let files = files.unwrap_or_default();
    for f in &files {
        if let Err(e) = known(f) {
            usage_error("media", &format!("{e} (jobs: magic media --help)"));
        }
    }
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        usage_error("media", "the list needs a terminal; see magic media --help");
    }
    let Some(chosen) = pick::pick(files)? else {
        return Ok(());
    };
    let shown: Vec<String> = chosen.iter().map(|a| args::quote(a)).collect();
    eprintln!("$ magic media {}", shown.join(" "));
    let sub = parse(chosen).cmd.expect("a job");
    start(sub, &cli.opts)
}

fn start(sub: Sub, opts: &Opts) -> Result<()> {
    let (files, job) = job(sub).unwrap_or_else(|e| usage_error("media", &e));
    for f in &files {
        let kind = known(f).unwrap_or_else(|e| usage_error("media", &e));
        if let Some(why) = job.refuses(kind) {
            usage_error("media", &format!("{f}: {why}"));
        }
    }
    let many = files.len() > 1;
    if let Some(o) = &opts.out
        && many
        && !Path::new(o).is_dir()
    {
        usage_error(
            "media",
            &format!("-o must be a folder for several files: {o}"),
        );
    }
    let work = Work::start(opts.dry_run, opts.out.clone())?;
    let mut failed = 0;
    for f in &files {
        match one(&work, f, &job) {
            Ok(Done::New {
                path,
                before,
                after,
            }) => {
                let sizes = format!("{} → {}", args::human(before), args::human(after));
                if std::io::stdout().is_terminal() {
                    println!("{path}  ({sizes})");
                } else {
                    println!("{path}");
                }
            }
            Ok(Done::Nothing(why)) => eprintln!("{f}: {why}"),
            Ok(Done::Dry) => {}
            Err(e) => {
                work.session.check()?;
                if !many {
                    bail!("{f}: {e:#}");
                }
                eprintln!("magic: {f}: {e:#}");
                failed += 1;
            }
        }
    }
    if failed > 0 {
        bail!("{failed} of {} files failed", files.len());
    }
    Ok(())
}

fn one(work: &Work, file: &str, job: &Job) -> Result<Done> {
    let kind = Kind::of(Path::new(file)).expect("checked before");
    let to_video = matches!(job, Job::Convert(f) if f == "mp4");
    if kind == Kind::Video || to_video {
        video::run(work, file, job)
    } else {
        image::run(work, file, job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<(Vec<String>, Job), String> {
        job(parse(line.split(' ').map(String::from).collect())
            .cmd
            .unwrap())
    }

    #[test]
    fn command_lines() {
        let (files, j) = parsed("small a.mp4 b.jpg 10mb").unwrap();
        assert_eq!((files.len(), j), (2, Job::Small(Some(10_000_000))));
        assert_eq!(parsed("small a.mp4").unwrap().1, Job::Small(None));
        assert_eq!(
            parsed("resize a.jpg 1600").unwrap().1,
            Job::Resize("1600x1600>".into())
        );
        assert!(parsed("resize a.jpg").unwrap_err().contains("which size"));
        assert_eq!(
            parsed("convert a.heic JPEG").unwrap().1,
            Job::Convert("jpg".into())
        );
        let span = Span {
            from: 5.0,
            to: Some(20.0),
        };
        let trim = Job::Trim { span, fast: false };
        assert_eq!(parsed("trim a.mp4 0:05 0:20").unwrap().1, trim);
        assert!(parsed("trim a.mp4 0:20 0:05").is_err());
        assert!(parsed("trim a.mp4").is_err());
        assert_eq!(parsed("sound a.mp4").unwrap().1, Job::Sound("mp3".into()));
        // The first word is always a file.
        assert_eq!(
            parsed("small 10mb").unwrap(),
            (vec!["10mb".into()], Job::Small(None))
        );
    }

    #[test]
    fn jobs_and_kinds() {
        assert!(Job::Mute.refuses(Kind::Image).is_some());
        assert!(Job::Mute.refuses(Kind::Video).is_none());
        assert!(Job::Strip.refuses(Kind::Image).is_none());
        assert!(Job::Small(None).refuses(Kind::Gif).is_some());
        assert!(Job::Convert("mp4".into()).refuses(Kind::Gif).is_none());
        assert!(Job::Convert("mp4".into()).refuses(Kind::Image).is_some());
        assert!(Job::Convert("png".into()).refuses(Kind::Video).is_some());
    }
}
