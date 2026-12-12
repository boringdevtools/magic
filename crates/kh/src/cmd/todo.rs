//! `kh todo`: lists, views, add, update, due, done, move, rm, milestones, stats, overview.
//! Owner: A2 (docs/plans/kh-cli-plan.md section 5.2). Logic is in `palette_kaihuman::ops::todos`.

use std::io::Read;

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::todos::{self, AddInput, ListQuery, OverviewPatch, UpdateInput};

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Box<Verb>,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Todo files with colour and counts
    Lists {
        /// all, business or personal
        #[arg(long, default_value = "all")]
        scope: String,
    },
    /// Create a list (.kh/<name>.todos.md)
    ListNew {
        name: String,
        /// red orange amber lime emerald teal sky indigo violet pink
        #[arg(long)]
        color: Option<String>,
    },
    /// Set a list's colour (`none` clears)
    ListSet {
        list: String,
        #[arg(long)]
        color: String,
    },
    /// Todos: open ones by default
    List {
        /// List name or path, or `all`
        #[arg(long)]
        list: Option<String>,
        /// today, tomorrow, week, inbox, done, all
        #[arg(long)]
        view: Option<String>,
        /// backlog, in-progress, done, rejected
        #[arg(long)]
        status: Option<String>,
        /// all, overdue, today, has-due
        #[arg(long)]
        due: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        /// all, business, personal
        #[arg(long)]
        scope: Option<String>,
        /// due (default), list, newest, priority
        #[arg(long)]
        sort: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Search text, tags and milestones of every todo
    Find { term: String },
    /// One todo with all fields
    Show { id: String },
    /// Add a todo (inbox unless --list or --client)
    Add {
        /// The todo text (`#tags` inside it become tags)
        text: Vec<String>,
        #[arg(long)]
        list: Option<String>,
        /// Business client slug: .kh/business/clients/<slug>/todos.todos.md
        #[arg(long)]
        client: Option<String>,
        /// YYYY-MM-DD or YYYY-MM-DDTHH:MM
        #[arg(long)]
        due: Option<String>,
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// high, super-high, ultra-high
        #[arg(long)]
        priority: Option<String>,
        /// daily, weekly:mon,thu, monthly:15, every 2 weeks, ...
        #[arg(long)]
        repeat: Option<String>,
        #[arg(long)]
        note: Option<String>,
        /// Mail or web link: the text becomes [text](url)
        #[arg(long)]
        link: Option<String>,
        #[arg(long)]
        milestone: Option<String>,
        /// Read NDJSON from stdin: one {"text":…,"list":…,"due":…} per line, one commit
        #[arg(long)]
        stdin: bool,
    },
    /// Change text, due, priority, tags, repeat or status
    Update {
        id: String,
        #[arg(long)]
        text: Option<String>,
        #[arg(long, conflicts_with = "no_due")]
        due: Option<String>,
        #[arg(long)]
        no_due: bool,
        #[arg(long, conflicts_with = "no_priority")]
        priority: Option<String>,
        #[arg(long)]
        no_priority: bool,
        #[arg(long)]
        add_tag: Vec<String>,
        #[arg(long)]
        rm_tag: Vec<String>,
        #[arg(long, conflicts_with = "no_repeat")]
        repeat: Option<String>,
        #[arg(long)]
        no_repeat: bool,
        #[arg(long)]
        status: Option<String>,
    },
    /// Reschedule: today, tomorrow, sat, mon, +2w, +4w, +12w, none or a date
    Due { id: String, when: String },
    /// Complete (a recurring todo moves to its next due date)
    Done { id: String },
    /// Back to the backlog
    Undone { id: String },
    /// Move to another list and/or before another todo (one commit)
    Move {
        id: String,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        before: Option<String>,
    },
    /// Delete a todo (needs --yes without a terminal)
    Rm { id: String },
    /// Milestones of a list
    Milestone {
        #[command(subcommand)]
        cmd: MilestoneVerb,
    },
    /// Counts by status and due state
    Stats {
        #[arg(long, default_value = "all")]
        scope: String,
    },
    /// Board overview widget settings
    Overview {
        #[command(subcommand)]
        cmd: OverviewVerb,
    },
    /// Give every todo without an ::id:: one (one commit)
    AssignIds,
}

#[derive(Debug, clap::Subcommand)]
enum MilestoneVerb {
    /// Milestones of every list, or of --list
    List {
        #[arg(long)]
        list: Option<String>,
    },
    /// Add or replace a milestone
    Add {
        list: String,
        name: String,
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        due: Option<String>,
    },
    /// Remove a milestone and its references
    Rm { list: String, id: String },
}

#[derive(Debug, clap::Subcommand)]
enum OverviewVerb {
    /// The config (defaults when the file does not exist yet)
    Show {
        /// Config file (default .kh/overview.board-overview.json)
        #[arg(long)]
        file: Option<String>,
    },
    /// Change settings
    Set {
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        show_backlog: Option<bool>,
        #[arg(long)]
        show_in_progress: Option<bool>,
        #[arg(long)]
        show_done: Option<bool>,
        #[arg(long)]
        show_rejected: Option<bool>,
        #[arg(long)]
        show_overdue: Option<bool>,
        #[arg(long)]
        overdue_days: Option<u32>,
        #[arg(long)]
        min_age_days: Option<u32>,
        /// all, business, personal
        #[arg(long)]
        scope: Option<String>,
    },
}

const LIST_COLS: &[&str] = &["id", "list", "due", "status", "text"];

fn flag<T>(set: Option<T>, clear: bool) -> Option<Option<T>> {
    if clear { Some(None) } else { set.map(Some) }
}

/// NDJSON lines of stdin: blank lines skipped, a bad line = usage error naming its number.
fn stdin_inputs(cx: &Ctx) -> Result<Vec<AddInput>, KhError> {
    if cx.stdin_is_tty() {
        return Err(KhError::Usage(
            "--stdin: pipe NDJSON lines into kh todo add".into(),
        ));
    }
    let mut raw = String::new();
    std::io::stdin().read_to_string(&mut raw)?;
    let mut out = Vec::new();
    for (n, line) in raw
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let v: serde_json::Value = serde_json::from_str(line)
            .map_err(|e| KhError::Usage(format!("stdin line {}: {e}", n + 1)))?;
        out.push(
            AddInput::from_json(&v)
                .map_err(|e| KhError::Usage(format!("stdin line {}: {}", n + 1, e.message())))?,
        );
    }
    Ok(out)
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    let out = &cx.out;
    match *args.cmd {
        Verb::Lists { scope } => {
            let items = todos::lists(&op, todos::parse_scope(&scope)?)?;
            out.list(&items, &["name", "color", "open", "total", "path"]);
        }
        Verb::ListNew { name, color } => {
            out.outcome(&todos::list_new(&op, &name, color.as_deref())?);
        }
        Verb::ListSet { list, color } => out.outcome(&todos::list_set(&op, &list, &color)?),
        Verb::List {
            list,
            view,
            status,
            due,
            tag,
            scope,
            sort,
            limit,
        } => {
            let q = ListQuery {
                list,
                view,
                status,
                due,
                tag,
                scope,
                sort,
                limit,
            };
            out.list(&todos::list(&op, &q)?, LIST_COLS);
        }
        Verb::Find { term } => out.list(&todos::find(&op, &term)?, LIST_COLS),
        Verb::Show { id } => out.object(&todos::show(&op, &id)?),
        Verb::Add {
            text,
            list,
            client,
            due,
            tags,
            priority,
            repeat,
            note,
            link,
            milestone,
            stdin,
        } => {
            let inputs = if stdin {
                if !text.is_empty() {
                    return Err(KhError::Usage("--stdin takes no text argument".into()));
                }
                stdin_inputs(cx)?
            } else {
                vec![AddInput {
                    text: text.join(" "),
                    list,
                    client,
                    due,
                    tags,
                    priority,
                    repeat,
                    note,
                    link,
                    milestone,
                }]
            };
            out.outcome(&todos::add_many(&op, &inputs)?);
        }
        Verb::Update {
            id,
            text,
            due,
            no_due,
            priority,
            no_priority,
            add_tag,
            rm_tag,
            repeat,
            no_repeat,
            status,
        } => {
            let u = UpdateInput {
                text,
                due: flag(due, no_due),
                priority: flag(priority, no_priority),
                add_tags: add_tag,
                rm_tags: rm_tag,
                repeat: flag(repeat, no_repeat),
                status,
            };
            out.outcome(&todos::update(&op, &id, &u)?);
        }
        Verb::Due { id, when } => out.outcome(&todos::due(&op, &id, &when)?),
        Verb::Done { id } => out.outcome(&todos::done(&op, &id)?),
        Verb::Undone { id } => out.outcome(&todos::undone(&op, &id)?),
        Verb::Move { id, to, before } => {
            out.outcome(&todos::move_to(&op, &id, to.as_deref(), before.as_deref())?);
        }
        Verb::Rm { id } => {
            let t = todos::show(&op, &id)?;
            cx.confirm(&format!(
                "delete todo {:?} from {}",
                t["text"].as_str().unwrap_or(""),
                t["path"].as_str().unwrap_or("")
            ))?;
            out.outcome(&todos::rm(&op, &id)?);
        }
        Verb::Milestone { cmd } => match cmd {
            MilestoneVerb::List { list } => out.list(
                &todos::milestone_list(&op, list.as_deref())?,
                &["list", "id", "name", "due", "open"],
            ),
            MilestoneVerb::Add {
                list,
                name,
                id,
                due,
            } => out.outcome(&todos::milestone_add(
                &op,
                &list,
                &name,
                id.as_deref(),
                due.as_deref(),
            )?),
            MilestoneVerb::Rm { list, id } => out.outcome(&todos::milestone_rm(&op, &list, &id)?),
        },
        Verb::Stats { scope } => out.object(&todos::stats(&op, todos::parse_scope(&scope)?)?),
        Verb::Overview { cmd } => match cmd {
            OverviewVerb::Show { file } => out.object(&todos::overview_show(&op, file.as_deref())?),
            OverviewVerb::Set {
                file,
                show_backlog,
                show_in_progress,
                show_done,
                show_rejected,
                show_overdue,
                overdue_days,
                min_age_days,
                scope,
            } => {
                let p = OverviewPatch {
                    show_backlog,
                    show_in_progress,
                    show_done,
                    show_rejected,
                    show_overdue,
                    overdue_days,
                    min_age_days,
                    scope,
                };
                out.outcome(&todos::overview_set(&op, file.as_deref(), &p)?);
            }
        },
        Verb::AssignIds => out.outcome(&todos::assign_ids(&op)?),
    }
    Ok(())
}
