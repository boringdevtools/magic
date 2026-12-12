//! `kh travel`: trips and steps of `*.travel.json` files. Owner: B2 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::travel::{CustomField, StepPatch, StepType, TripPatch};
use palette_kaihuman::ops::travel as op;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Trips by start date (one file, or every *.travel.json in the repository)
    List { file: Option<String> },
    /// One trip with its steps (id, id prefix or exact title)
    Show { file: String, trip: String },
    /// The trip running today, else the next one (exit 5 when none)
    Next { file: String },
    /// Cost of one trip, or of all trips and the total
    Cost { file: String, trip: Option<String> },
    /// Add, change or remove a trip
    Trip {
        #[command(subcommand)]
        cmd: TripVerb,
    },
    /// Add, change, remove or reorder a step of a trip
    Step {
        #[command(subcommand)]
        cmd: StepVerb,
    },
}

#[derive(Debug, clap::Args)]
struct TripFields {
    /// Date YYYY-MM-DD ("" clears)
    #[arg(long)]
    start: Option<String>,
    /// Date YYYY-MM-DD ("" clears)
    #[arg(long)]
    end: Option<String>,
    #[arg(long)]
    destination: Option<String>,
    #[arg(long)]
    notes: Option<String>,
    /// Custom field key=value (repeatable)
    #[arg(long = "custom", value_name = "KEY=VALUE")]
    custom: Vec<String>,
}

#[derive(Debug, clap::Subcommand)]
enum TripVerb {
    /// Add a trip (creates the file when missing)
    Add {
        file: String,
        title: String,
        #[command(flatten)]
        f: TripFields,
    },
    Update {
        file: String,
        trip: String,
        #[arg(long)]
        title: Option<String>,
        #[command(flatten)]
        f: TripFields,
        /// Remove the custom field with this key (repeatable)
        #[arg(long = "unset-custom", value_name = "KEY")]
        unset_custom: Vec<String>,
    },
    Rm {
        file: String,
        trip: String,
    },
}

#[derive(Debug, clap::Args)]
struct StepFields {
    /// Text field key=value, e.g. from=Rome (keys by type: general title description; car
    /// tollStart tollEnd tollRef; flight/train/rental from to start end ref; hotel from to ref;
    /// all website address mapsUrl). Empty value clears an optional field.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    set: Vec<String>,
    /// Cost (not for general steps)
    #[arg(long)]
    cost: Option<f64>,
    /// Custom field key=value (repeatable)
    #[arg(long = "custom", value_name = "KEY=VALUE")]
    custom: Vec<String>,
    /// Remove the custom field with this key (repeatable)
    #[arg(long = "unset-custom", value_name = "KEY")]
    unset_custom: Vec<String>,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum Dir {
    Up,
    Down,
}

#[derive(Debug, clap::Subcommand)]
enum StepVerb {
    /// Add a step: general, car, rental, flight, train or hotel
    Add {
        file: String,
        trip: String,
        #[arg(value_parser = parse_type)]
        kind: StepType,
        #[command(flatten)]
        f: StepFields,
    },
    Update {
        file: String,
        trip: String,
        step: String,
        #[command(flatten)]
        f: StepFields,
    },
    Rm {
        file: String,
        trip: String,
        step: String,
    },
    /// Swap a step with its neighbour
    Move {
        file: String,
        trip: String,
        step: String,
        #[arg(value_enum)]
        direction: Dir,
    },
}

fn parse_type(s: &str) -> Result<StepType, String> {
    StepType::parse(s).ok_or_else(|| {
        format!(
            "{s}: expected one of {}",
            StepType::ALL.map(StepType::as_str).join(", ")
        )
    })
}

fn kv(items: &[String]) -> Result<Vec<(String, String)>, KhError> {
    items
        .iter()
        .map(|i| {
            i.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .ok_or_else(|| KhError::Usage(format!("{i}: expected KEY=VALUE")))
        })
        .collect()
}

fn customs(items: &[String]) -> Result<Vec<CustomField>, KhError> {
    Ok(kv(items)?
        .into_iter()
        .map(|(key, value)| CustomField { key, value })
        .collect())
}

fn step_patch(f: &StepFields) -> Result<StepPatch, KhError> {
    Ok(StepPatch {
        set: kv(&f.set)?,
        cost: f.cost,
        custom_set: customs(&f.custom)?,
        custom_rm: f.unset_custom.clone(),
    })
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let ops = cx.op(&*store)?;
    match args.cmd {
        Verb::List { file } => {
            let items = op::list(&ops, file.as_deref())?;
            cx.out.list(
                &items,
                &[
                    "path",
                    "id",
                    "title",
                    "start",
                    "end",
                    "destination",
                    "steps",
                    "cost",
                ],
            );
        }
        Verb::Show { file, trip } => cx.out.object(&op::show(&ops, &file, &trip)?),
        Verb::Next { file } => match op::next(&ops, &file)? {
            Some(v) => cx.out.object(&v),
            None => return Err(KhError::NotFound("no running or upcoming trip".into())),
        },
        Verb::Cost { file, trip } => cx.out.object(&op::cost(&ops, &file, trip.as_deref())?),
        Verb::Trip { cmd } => {
            let o = match cmd {
                TripVerb::Add { file, title, f } => op::trip_add(
                    &ops,
                    &file,
                    &op::TripInput {
                        title,
                        start: f.start,
                        end: f.end,
                        destination: f.destination,
                        notes: f.notes,
                        custom: customs(&f.custom)?,
                    },
                )?,
                TripVerb::Update {
                    file,
                    trip,
                    title,
                    f,
                    unset_custom,
                } => op::trip_update(
                    &ops,
                    &file,
                    &trip,
                    &TripPatch {
                        title,
                        start: f.start,
                        end: f.end,
                        destination: f.destination,
                        notes: f.notes,
                        custom_set: customs(&f.custom)?,
                        custom_rm: unset_custom,
                    },
                )?,
                TripVerb::Rm { file, trip } => {
                    cx.confirm(&format!("remove trip {trip} from {file}"))?;
                    op::trip_rm(&ops, &file, &trip)?
                }
            };
            cx.out.outcome(&o);
        }
        Verb::Step { cmd } => {
            let o = match cmd {
                StepVerb::Add {
                    file,
                    trip,
                    kind,
                    f,
                } => op::step_add(&ops, &file, &trip, kind, &step_patch(&f)?)?,
                StepVerb::Update {
                    file,
                    trip,
                    step,
                    f,
                } => op::step_update(&ops, &file, &trip, &step, &step_patch(&f)?)?,
                StepVerb::Rm { file, trip, step } => {
                    cx.confirm(&format!("remove step {step} from {file}"))?;
                    op::step_rm(&ops, &file, &trip, &step)?
                }
                StepVerb::Move {
                    file,
                    trip,
                    step,
                    direction,
                } => {
                    let d = if matches!(direction, Dir::Up) { -1 } else { 1 };
                    op::step_move(&ops, &file, &trip, &step, d)?
                }
            };
            cx.out.outcome(&o);
        }
    }
    Ok(())
}
