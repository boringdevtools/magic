//! `kh client`: clients and the pipeline stage. Owner: D1.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::business_base::{self as ops, ClientForm};

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
#[allow(clippy::large_enum_variant, reason = "one short-lived parse result")]
enum Verb {
    /// Clients with billed, open and unbilled figures
    List {
        /// Only this pipeline stage
        #[arg(long)]
        stage: Option<String>,
    },
    /// One client: invoices, offers, projects, time, timeline
    Show { slug: String },
    /// Create a client
    New {
        slug: String,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        street: String,
        #[arg(long, default_value = "")]
        postcode: String,
        #[arg(long, default_value = "")]
        city: String,
        #[arg(long, default_value = "DE")]
        country: String,
        #[arg(long, default_value = "")]
        vat_id: String,
        #[arg(long, default_value = "")]
        buyer_reference: String,
        #[arg(long, default_value = "")]
        leitweg_id: String,
        /// Contact person (needed with --email or --phone)
        #[arg(long, default_value = "")]
        contact: String,
        #[arg(long, default_value = "")]
        email: String,
        #[arg(long, default_value = "")]
        phone: String,
        #[arg(long, default_value = "")]
        payment_terms_days: String,
        /// lead, contacted, offer-sent, active, past or lost
        #[arg(long, default_value = "lead")]
        stage: String,
    },
    /// Move a client to another stage (comments in client.yaml are kept)
    Stage { slug: String, stage: String },
    /// Add a todo to the client's todo file
    Todo {
        slug: String,
        #[arg(required = true)]
        text: Vec<String>,
    },
    /// Add an entry to the client's log
    Log {
        slug: String,
        #[arg(required = true)]
        text: Vec<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { stage } => cx.out.list(
            &ops::client_list(&op, stage.as_deref())?,
            &[
                "id",
                "name",
                "stage",
                "billed_this_year",
                "open",
                "unbilled_minutes",
                "last_activity",
            ],
        ),
        Verb::Show { slug } => cx.out.object(&ops::client_show(&op, &slug)?),
        Verb::New {
            slug,
            name,
            street,
            postcode,
            city,
            country,
            vat_id,
            buyer_reference,
            leitweg_id,
            contact,
            email,
            phone,
            payment_terms_days,
            stage,
        } => {
            let form = ClientForm {
                slug,
                name,
                street,
                postcode,
                city,
                country,
                vat_id,
                buyer_reference,
                leitweg_id,
                contact_name: contact,
                email,
                phone,
                payment_terms_days,
                stage,
            };
            cx.out.outcome(&ops::client_new(&op, &form)?);
        }
        Verb::Stage { slug, stage } => cx.out.outcome(&ops::client_stage(&op, &slug, &stage)?),
        Verb::Todo { slug, text } => {
            cx.out
                .outcome(&ops::client_todo(&op, &slug, &text.join(" "))?)
        }
        Verb::Log { slug, text } => cx
            .out
            .outcome(&ops::client_log(&op, &slug, &text.join(" "))?),
    }
    Ok(())
}
