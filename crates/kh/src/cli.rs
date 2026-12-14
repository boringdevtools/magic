//! The clap root, frozen after T0: global flags, the noun list, dispatch. Each noun's `Args`
//! and `run` live in `cmd/<noun>.rs` (owner lane in docs/plans/kh-cli-plan.md section 7).

use clap::Parser;
use palette_kaihuman::error::KhError;

use crate::cmd;
use crate::ctx::Ctx;

/// Agent-first CLI for a kaihuman repository (GitHub or a local clone).
///
/// Output: jsonl when stdout is not a terminal (or --json), else a table. Exit codes: 0 ok,
/// 1 error, 2 usage, 3 auth, 4 conflict, 5 not found, 6 invalid.
#[derive(Debug, Parser)]
#[command(name = "kh", version, disable_help_subcommand = true)]
pub struct Cli {
    #[command(flatten)]
    pub g: Global,
    #[command(subcommand)]
    pub noun: Noun,
}

#[derive(Clone, Debug, Default, clap::Args)]
pub struct Global {
    /// GitHub repository owner/name (env KH_REPO)
    #[arg(long, global = true, value_name = "OWNER/NAME")]
    pub repo: Option<String>,
    /// Local clone instead of GitHub (env KH_DIR)
    #[arg(long, global = true, value_name = "PATH")]
    pub dir: Option<String>,
    /// One JSON object per line, also on a terminal
    #[arg(long, global = true)]
    pub json: bool,
    /// Table output, also when piped
    #[arg(long, global = true)]
    pub plain: bool,
    /// Print the changes, write nothing
    #[arg(long, global = true)]
    pub dry_run: bool,
    /// Confirm destructive steps without asking
    #[arg(long, short = 'y', global = true)]
    pub yes: bool,
    /// Local clone: also `git commit` each write (env KH_COMMIT=1)
    #[arg(long, global = true)]
    pub commit: bool,
    /// Commit message instead of the command's own
    #[arg(long, short = 'm', global = true)]
    pub message: Option<String>,
    /// Less output on a terminal
    #[arg(long, short = 'q', global = true)]
    pub quiet: bool,
}

#[derive(Debug, clap::Subcommand)]
pub enum Noun {
    /// Show which repository or folder kh works on, and how it was chosen
    Status(cmd::status::Args),
    /// Log in, log out, show the token state
    Auth(cmd::auth::Args),
    /// List, pick and show the current repository
    Repo(cmd::repo::Args),
    /// Command list (`kh help --agent`: one line per command)
    Help(cmd::help::Args),
    /// Files: list, cat, url, new, put, edit, mv, mvdir, rm
    File(cmd::file::Args),
    /// Search file names and contents of every kind
    Search(cmd::search::Args),
    /// Quick notes in dump.md
    Note(cmd::note::Args),
    /// Dashboards, tiles, recent files
    Dash(cmd::dash::Args),
    /// Console navbar items (.kh/.dashboard.config.json)
    Navbar(cmd::navbar::Args),
    /// Todos: lists, views, add, update, due, done, move, rm
    Todo(cmd::todo::Args),
    /// Action log entries
    Log(cmd::log::Args),
    /// Knowledge base: raw notes, wiki, processed, setup
    Kb(cmd::kb::Args),
    /// Wiki pages, links and backlinks
    Wiki(cmd::wiki::Args),
    /// Ideas: list, new, log, challenge, status, import
    Idea(cmd::idea::Args),
    /// Braindumps
    Dump(cmd::dump::Args),
    /// Prompts library
    Prompt(cmd::prompt::Args),
    /// Commands library (prints, never runs)
    Command(cmd::command::Args),
    /// Install the kh agent skill
    Skills(cmd::skills::Args),
    /// Bookmarks
    Bookmark(cmd::bookmark::Args),
    /// Palette settings: engines, assistants, tools
    Settings(cmd::settings::Args),
    /// Read it later
    Later(cmd::later::Args),
    /// Pinned tab groups and streams (read-only)
    Streams(cmd::streams::Args),
    /// RSS feeds
    Rss(cmd::rss::Args),
    /// Travel plans: trips and steps
    Travel(cmd::travel::Args),
    /// Vacation planning
    Vacation(cmd::vacation::Args),
    /// Timezone lists
    Tz(cmd::tz::Args),
    /// Habits (*.habit.csv)
    Habit(cmd::habit::Args),
    /// Events (*.events.csv)
    Event(cmd::event::Args),
    /// Time tracking (*.timetracking.csv)
    Time(cmd::time::Args),
    /// Stocks (*.stocks.csv)
    Stocks(cmd::stocks::Args),
    /// Consumption (*.consumption.csv)
    Consumption(cmd::consumption::Args),
    /// Any CSV: show, add rows
    Csv(cmd::csv::Args),
    /// Spreadsheets (*.sheet.csv)
    Sheet(cmd::sheet::Args),
    /// Business: status, attention, reminders, profile, enable, check, csv, export
    Business(cmd::business::Args),
    /// Clients and pipeline stage
    Client(cmd::client::Args),
    /// Projects and retainers
    Project(cmd::project::Args),
    /// Billable time and the timer
    Btime(cmd::btime::Args),
    /// Payments
    Payment(cmd::payment::Args),
    /// Offers
    Offer(cmd::offer::Args),
    /// Drafts and issuing
    Draft(cmd::draft::Args),
    /// Invoices
    Invoice(cmd::invoice::Args),
    /// Expenses
    Expense(cmd::expense::Args),
    /// Contracts
    Contract(cmd::contract::Args),
    /// VAT report
    Vat(cmd::vat::Args),
    /// Business documents (documents/<slug>.md)
    Doc(cmd::doc::Args),
    /// Share links
    Share(cmd::share::Args),
}

impl Noun {
    pub fn run(self, cx: &Ctx) -> Result<(), KhError> {
        match self {
            Noun::Status(a) => cmd::status::run(cx, a),
            Noun::Auth(a) => cmd::auth::run(cx, a),
            Noun::Repo(a) => cmd::repo::run(cx, a),
            Noun::Help(a) => cmd::help::run(cx, a),
            Noun::File(a) => cmd::file::run(cx, a),
            Noun::Search(a) => cmd::search::run(cx, a),
            Noun::Note(a) => cmd::note::run(cx, a),
            Noun::Dash(a) => cmd::dash::run(cx, a),
            Noun::Navbar(a) => cmd::navbar::run(cx, a),
            Noun::Todo(a) => cmd::todo::run(cx, a),
            Noun::Log(a) => cmd::log::run(cx, a),
            Noun::Kb(a) => cmd::kb::run(cx, a),
            Noun::Wiki(a) => cmd::wiki::run(cx, a),
            Noun::Idea(a) => cmd::idea::run(cx, a),
            Noun::Dump(a) => cmd::dump::run(cx, a),
            Noun::Prompt(a) => cmd::prompt::run(cx, a),
            Noun::Command(a) => cmd::command::run(cx, a),
            Noun::Skills(a) => cmd::skills::run(cx, a),
            Noun::Bookmark(a) => cmd::bookmark::run(cx, a),
            Noun::Settings(a) => cmd::settings::run(cx, a),
            Noun::Later(a) => cmd::later::run(cx, a),
            Noun::Streams(a) => cmd::streams::run(cx, a),
            Noun::Rss(a) => cmd::rss::run(cx, a),
            Noun::Travel(a) => cmd::travel::run(cx, a),
            Noun::Vacation(a) => cmd::vacation::run(cx, a),
            Noun::Tz(a) => cmd::tz::run(cx, a),
            Noun::Habit(a) => cmd::habit::run(cx, a),
            Noun::Event(a) => cmd::event::run(cx, a),
            Noun::Time(a) => cmd::time::run(cx, a),
            Noun::Stocks(a) => cmd::stocks::run(cx, a),
            Noun::Consumption(a) => cmd::consumption::run(cx, a),
            Noun::Csv(a) => cmd::csv::run(cx, a),
            Noun::Sheet(a) => cmd::sheet::run(cx, a),
            Noun::Business(a) => cmd::business::run(cx, a),
            Noun::Client(a) => cmd::client::run(cx, a),
            Noun::Project(a) => cmd::project::run(cx, a),
            Noun::Btime(a) => cmd::btime::run(cx, a),
            Noun::Payment(a) => cmd::payment::run(cx, a),
            Noun::Offer(a) => cmd::offer::run(cx, a),
            Noun::Draft(a) => cmd::draft::run(cx, a),
            Noun::Invoice(a) => cmd::invoice::run(cx, a),
            Noun::Expense(a) => cmd::expense::run(cx, a),
            Noun::Contract(a) => cmd::contract::run(cx, a),
            Noun::Vat(a) => cmd::vat::run(cx, a),
            Noun::Doc(a) => cmd::doc::run(cx, a),
            Noun::Share(a) => cmd::share::run(cx, a),
        }
    }
}
