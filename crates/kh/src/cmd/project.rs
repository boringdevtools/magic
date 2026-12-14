//! `kh project`: projects and retainers. Owner: D1.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::business_base::{self as ops, ProjectForm};

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
#[allow(clippy::large_enum_variant, reason = "one short-lived parse result")]
enum Verb {
    /// Projects with the minutes logged
    List {
        #[arg(long)]
        client: Option<String>,
    },
    /// Create a project of a client
    New {
        client: String,
        slug: String,
        #[arg(long)]
        name: String,
        /// active, paused or done
        #[arg(long, default_value = "active")]
        status: String,
        /// Rate per hour or day: 95, 95.50, 1.200,50
        #[arg(long, default_value = "")]
        rate: String,
        /// hour or day
        #[arg(long, default_value = "hour")]
        per: String,
        #[arg(long, default_value = "")]
        fixed_price: String,
        /// Budget as 40, 1:30 or 90m
        #[arg(long, default_value = "")]
        budget_hours: String,
        #[arg(long, default_value = "")]
        budget_amount: String,
        #[arg(long, default_value = "")]
        retainer_amount: String,
        /// monthly or quarterly
        #[arg(long, default_value = "monthly")]
        retainer_every: String,
        /// Next billing date YYYY-MM-DD
        #[arg(long, default_value = "")]
        retainer_next: String,
        #[arg(long, default_value = "")]
        retainer_description: String,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { client } => cx.out.list(
            &ops::project_list(&op, client.as_deref())?,
            &[
                "id",
                "name",
                "status",
                "rate",
                "rate_per",
                "minutes_used",
                "retainer",
            ],
        ),
        Verb::New {
            client,
            slug,
            name,
            status,
            rate,
            per,
            fixed_price,
            budget_hours,
            budget_amount,
            retainer_amount,
            retainer_every,
            retainer_next,
            retainer_description,
        } => {
            let form = ProjectForm {
                slug,
                name,
                status,
                rate_amount: rate,
                rate_per: per,
                fixed_price,
                budget_hours,
                budget_amount,
                retainer_amount,
                retainer_interval: retainer_every,
                retainer_next_date: retainer_next,
                retainer_description,
            };
            cx.out.outcome(&ops::project_new(&op, &client, &form)?);
        }
    }
    Ok(())
}
