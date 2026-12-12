//! `kh business`: dashboard, attention, reminders, profile, enable. Owner: D1 (D2 adds
//! `check`, `csv` and `export` as further `Verb`s).

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::business_base as ops;

use crate::ctx::{Backend, Ctx};

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Dashboard: open and overdue money, unbilled time, VAT, retainers, contract dates
    Status,
    /// What wants action, most urgent first (with the command that resolves it)
    Attention,
    /// Retainers to bill and contract dates ahead
    Reminders {
        /// Look this many days ahead (default 14 retainers, 60 contracts)
        #[arg(long)]
        days: Option<i64>,
    },
    /// The business profile
    Profile {
        #[command(subcommand)]
        cmd: Profile,
    },
    /// Create the business folder from a profile file (private repository, needs --yes)
    Enable {
        /// profile.yaml (the content of business.yaml)
        #[arg(long)]
        from: String,
    },
}

#[derive(Debug, clap::Subcommand)]
enum Profile {
    /// Print the profile
    Show,
    /// Set print settings: letterhead, paper, accent, font, website, logo, bank_name
    PrintSet {
        #[arg(required = true, value_name = "KEY=VALUE")]
        pairs: Vec<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    match args.cmd {
        Verb::Enable { from } => return enable(cx, &from),
        Verb::Status | Verb::Attention | Verb::Reminders { .. } | Verb::Profile { .. } => {}
    }
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::Status => cx.out.object(&ops::business_status(&op)?),
        Verb::Attention => cx.out.list(
            &ops::business_attention(&op)?,
            &["id", "tone", "title", "detail", "command"],
        ),
        Verb::Reminders { days } => cx.out.list(
            &ops::business_reminders(&op, days)?,
            &["kind", "id", "date", "what", "has_draft"],
        ),
        Verb::Profile { cmd: Profile::Show } => cx.out.object(&ops::profile_show(&op)?),
        Verb::Profile {
            cmd: Profile::PrintSet { pairs },
        } => {
            let pairs = pairs
                .iter()
                .map(|p| {
                    p.split_once('=')
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .ok_or_else(|| KhError::Usage(format!("{p}: expected key=value")))
                })
                .collect::<Result<Vec<_>, _>>()?;
            cx.out.outcome(&ops::profile_print_set(&op, &pairs)?);
        }
        Verb::Enable { .. } => {}
    }
    Ok(())
}

fn enable(cx: &Ctx, from: &str) -> Result<(), KhError> {
    let text = std::fs::read_to_string(cx.cwd.join(from))
        .map_err(|e| KhError::Usage(format!("{from}: {e}")))?;
    let profile = ops::profile_from_text(&text)?;
    // invoices and client data: never in a public repository
    if let Backend::Github { repo, .. } = cx.backend()? {
        let body = match cx.client(&repo)?.get(&format!("/repos/{repo}"), None) {
            Ok(palette_kaihuman::gh::client::Got::Found { body, .. }) => body,
            Ok(_) => return Err(KhError::NotFound(format!("{repo} does not exist"))),
            Err(e) => return Err(KhError::Other(e)),
        };
        let private = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["private"].as_bool());
        if private != Some(true) {
            return Err(KhError::Invalid(format!(
                "{repo} is public: business data needs a private repository"
            )));
        }
    }
    cx.confirm("Enable business here: invoices must be kept 8 to 10 years, protect the default branch and limit access")?;
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    cx.out.outcome(&ops::business_enable(&op, &profile)?);
    Ok(())
}
