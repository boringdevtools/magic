//! `kh tz`: Timezones (*.timezones.json): list, add, rm, now.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::timezones;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// The zones of a file
    List { file: String },
    /// Add an IANA zone (Europe/Paris)
    Add {
        file: String,
        zone: String,
        /// City / label shown for it
        #[arg(long)]
        label: Option<String>,
    },
    /// Remove a zone by id or name
    Rm { file: String, key: String },
    /// The time now in the zones of a file and/or the given zones
    Now {
        /// A timezones file
        #[arg(long)]
        file: Option<String>,
        /// IANA zones
        zones: Vec<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { file } => cx.out.list(
            &timezones::list(&op, &file)?,
            &["id", "name", "offset", "cities"],
        ),
        Verb::Add { file, zone, label } => {
            cx.out
                .outcome(&timezones::add(&op, &file, &zone, label.as_deref())?)
        }
        Verb::Rm { file, key } => {
            cx.confirm(&format!("remove {key} from {file}"))?;
            cx.out.outcome(&timezones::rm(&op, &file, &key)?)
        }
        Verb::Now { file, zones } => {
            if file.is_none() && zones.is_empty() {
                return Err(KhError::Usage("give --file or at least one zone".into()));
            }
            cx.out.list(
                &timezones::now(&op, file.as_deref(), &zones)?,
                &["name", "time", "date", "offset", "week"],
            );
        }
    }
    Ok(())
}
