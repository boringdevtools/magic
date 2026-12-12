//! `kh vacation`: ranked destinations of `*.vacation.json` files. Owner: B2 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::travel::CustomField;
use palette_kaihuman::formats::vacation::{DestinationPatch, DestinationStatus, SortBy};
use palette_kaihuman::ops::vacation as op;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum Sort {
    Price,
    Rating,
    Name,
}

#[derive(Debug, clap::Args)]
struct Fields {
    /// idea, shortlist, booked or dropped
    #[arg(long, value_parser = parse_status)]
    status: Option<DestinationStatus>,
    /// 1 to 5
    #[arg(long)]
    rating: Option<u8>,
    #[arg(long)]
    price: Option<f64>,
    /// Free text, e.g. "5 nights" ("" clears)
    #[arg(long)]
    duration: Option<String>,
    #[arg(long)]
    website: Option<String>,
    #[arg(long)]
    address: Option<String>,
    #[arg(long)]
    maps_url: Option<String>,
    #[arg(long)]
    notes: Option<String>,
    /// Custom field key=value (repeatable)
    #[arg(long = "custom", value_name = "KEY=VALUE")]
    custom: Vec<String>,
    /// Remove the custom field with this key (repeatable)
    #[arg(long = "unset-custom", value_name = "KEY")]
    unset_custom: Vec<String>,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Destinations in file order (n = position), optionally filtered and sorted
    List {
        file: String,
        #[arg(long, value_parser = parse_status)]
        status: Option<DestinationStatus>,
        /// price (low first), rating (high first), name
        #[arg(long, value_enum)]
        sort: Option<Sort>,
    },
    /// The file's header: title, dates, budget, price total
    Show {
        file: String,
    },
    /// Add a destination (creates the file when missing)
    Add {
        file: String,
        name: String,
        #[command(flatten)]
        f: Fields,
    },
    /// Change a destination (id, id prefix or exact name)
    Update {
        file: String,
        dest: String,
        #[arg(long)]
        name: Option<String>,
        /// Remove the rating
        #[arg(long)]
        clear_rating: bool,
        /// Remove the price
        #[arg(long)]
        clear_price: bool,
        #[command(flatten)]
        f: Fields,
    },
    Rm {
        file: String,
        dest: String,
    },
    /// Move by DELTA places (negative = earlier), clamped to the list
    Move {
        file: String,
        dest: String,
        #[arg(allow_negative_numbers = true)]
        delta: i64,
    },
}

fn parse_status(s: &str) -> Result<DestinationStatus, String> {
    DestinationStatus::parse(s)
        .ok_or_else(|| format!("{s}: expected idea, shortlist, booked or dropped"))
}

fn patch(f: Fields) -> Result<DestinationPatch, KhError> {
    let mut custom_set = vec![];
    for i in &f.custom {
        let (key, value) = i
            .split_once('=')
            .ok_or_else(|| KhError::Usage(format!("{i}: expected KEY=VALUE")))?;
        custom_set.push(CustomField {
            key: key.into(),
            value: value.into(),
        });
    }
    Ok(DestinationPatch {
        status: f.status,
        rating: f.rating,
        price: f.price,
        duration: f.duration,
        website: f.website,
        address: f.address,
        maps_url: f.maps_url,
        notes: f.notes,
        custom_set,
        custom_rm: f.unset_custom,
        ..DestinationPatch::default()
    })
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let ops = cx.op(&*store)?;
    let o = match args.cmd {
        Verb::List { file, status, sort } => {
            let by = sort.map(|s| match s {
                Sort::Price => SortBy::Price,
                Sort::Rating => SortBy::Rating,
                Sort::Name => SortBy::Name,
            });
            let items = op::list(&ops, &file, status, by)?;
            cx.out.list(
                &items,
                &["n", "id", "name", "status", "rating", "price", "duration"],
            );
            return Ok(());
        }
        Verb::Show { file } => {
            cx.out.object(&op::show(&ops, &file)?);
            return Ok(());
        }
        Verb::Add { file, name, f } => op::add(&ops, &file, &name, &patch(f)?)?,
        Verb::Update {
            file,
            dest,
            name,
            clear_rating,
            clear_price,
            f,
        } => {
            let mut p = patch(f)?;
            p.name = name;
            p.clear_rating = clear_rating;
            p.clear_price = clear_price;
            op::update(&ops, &file, &dest, &p)?
        }
        Verb::Rm { file, dest } => {
            cx.confirm(&format!("remove destination {dest} from {file}"))?;
            op::rm(&ops, &file, &dest)?
        }
        Verb::Move { file, dest, delta } => op::move_to(&ops, &file, &dest, delta)?,
    };
    cx.out.outcome(&o);
    Ok(())
}
