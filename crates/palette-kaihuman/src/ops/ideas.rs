//! Ideas (`kh idea`): list, find, show, new, log, challenge, dump, summary, status, import.
//! Every change is one pure `old text -> new text` function from `formats::ideas`. Owner: C2.

use serde_json::{Value, json};

use super::kb::read_text;
use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::ideas::{
    Idea, IdeaActivityLevel, IdeaEdit, IdeaRef, IdeaSlug, IdeaStatus, NewIdea, NewIdeaFile,
    OPEN_IDEA_STATUSES, add_idea_challenge, append_idea_braindump, apply_idea_handoff,
    as_idea_slug, find_ideas, idea_activity, idea_path, idea_slug_of, log_idea, new_idea,
    parse_idea, parse_idea_handoffs, set_idea_status, set_idea_summary, slugify_idea_title,
};
use crate::store::{Base, Change};

pub const DEFAULT_AUTHOR: &str = "human";

fn invalid(e: anyhow::Error) -> KhError {
    KhError::Invalid(e.to_string())
}

fn slug_arg(slug: &str) -> Result<IdeaSlug, KhError> {
    as_idea_slug(slug).ok_or_else(|| {
        KhError::Usage(format!(
            "{slug:?} is not an idea slug: 2-40 lowercase letters, digits and \"-\""
        ))
    })
}

fn missing(slug: &IdeaSlug) -> KhError {
    KhError::NotFound(format!(
        "no idea named {}: find it with `kh idea find <words>`, or create it with `kh idea new`",
        slug.as_str()
    ))
}

fn edit_of(cx: &Ctx, by: &str) -> IdeaEdit {
    IdeaEdit {
        now: cx.now.clone(),
        author: by.to_string(),
    }
}

/// Every idea file, read.
fn load(cx: &Ctx) -> Result<Vec<IdeaRef>, KhError> {
    let mut out = Vec::new();
    for e in cx.store.tree()? {
        let Some(slug) = idea_slug_of(&e.path) else {
            continue;
        };
        if let Some(text) = read_text(cx.store, &e.path)? {
            out.push(IdeaRef {
                slug,
                idea: parse_idea(&text),
            });
        }
    }
    Ok(out)
}

fn level(l: IdeaActivityLevel) -> &'static str {
    match l {
        IdeaActivityLevel::Hot => "hot",
        IdeaActivityLevel::Warm => "warm",
        IdeaActivityLevel::Cool => "cool",
        IdeaActivityLevel::Dormant => "dormant",
    }
}

fn row(cx: &Ctx, r: &IdeaRef) -> Value {
    let a = idea_activity(&r.idea, &cx.now);
    json!({
        "kind": "idea",
        "path": idea_path(&r.slug),
        "id": r.slug.as_str(),
        "title": r.idea.title,
        "status": r.idea.status.as_str(),
        "product": r.idea.product,
        "tags": r.idea.tags,
        "created": r.idea.created,
        "updated": r.idea.updated,
        "last_at": a.last_at.and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok()).map(|t| t.to_string()),
        "activity": level(a.level),
        "recent": a.recent,
        "total": a.total,
        "open_challenges": r.idea.challenges.iter().filter(|c| !c.done).count(),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Activity,
    Created,
    Title,
}

impl Sort {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "activity" => Some(Self::Activity),
            "created" => Some(Self::Created),
            "title" => Some(Self::Title),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub status: Option<IdeaStatus>,
    pub product: Option<String>,
    /// Closed ideas (shipped, parked, dropped) too.
    pub all: bool,
    pub sort: Sort,
}

fn is_open(s: IdeaStatus) -> bool {
    OPEN_IDEA_STATUSES.contains(&s)
}

fn created_ms(idea: &Idea) -> Option<i64> {
    idea.created
        .as_deref()
        .and_then(|c| c.parse::<jiff::Timestamp>().ok())
        .map(|t| t.as_millisecond())
}

/// `kh idea list`: open ideas first, then the chosen order; the slug breaks ties.
pub fn list(cx: &Ctx, f: &Filter) -> Result<Vec<Value>, KhError> {
    let mut ideas: Vec<IdeaRef> = load(cx)?
        .into_iter()
        .filter(|r| {
            f.product
                .as_deref()
                .is_none_or(|p| r.idea.product.as_deref() == Some(p))
        })
        .filter(|r| match f.status {
            Some(s) => r.idea.status == s,
            None => f.all || is_open(r.idea.status),
        })
        .collect();
    let key = |r: &IdeaRef| match f.sort {
        Sort::Activity => idea_activity(&r.idea, &cx.now).last_at,
        Sort::Created => created_ms(&r.idea),
        Sort::Title => None,
    };
    ideas.sort_by(|a, b| {
        is_open(b.idea.status)
            .cmp(&is_open(a.idea.status))
            .then_with(|| {
                if f.sort == Sort::Title {
                    a.idea
                        .title
                        .to_lowercase()
                        .cmp(&b.idea.title.to_lowercase())
                } else {
                    // Newest first; a missing time sorts last.
                    key(b).unwrap_or(-1).cmp(&key(a).unwrap_or(-1))
                }
            })
            .then_with(|| a.slug.as_str().cmp(b.slug.as_str()))
    });
    Ok(ideas.iter().map(|r| row(cx, r)).collect())
}

/// `kh idea find <words>`: best match first.
pub fn find(cx: &Ctx, words: &str) -> Result<Vec<Value>, KhError> {
    let ideas = load(cx)?;
    Ok(find_ideas(&ideas, words)
        .into_iter()
        .map(|r| row(cx, r))
        .collect())
}

/// `kh idea show <slug>`: the parsed idea.
pub fn show(cx: &Ctx, slug: &str) -> Result<Value, KhError> {
    let slug = slug_arg(slug)?;
    let text = read_text(cx.store, &idea_path(&slug))?.ok_or_else(|| missing(&slug))?;
    let r = IdeaRef {
        slug,
        idea: parse_idea(&text),
    };
    let mut v = row(cx, &r);
    let i = &r.idea;
    v["summary"] = json!(i.summary);
    v["links"] = json!(i.links);
    v["log"] = i
        .log
        .iter()
        .map(|e| json!({"at": e.at, "author": e.author, "text": e.text}))
        .collect();
    v["challenges"] = i
        .challenges
        .iter()
        .map(|c| json!({"done": c.done, "text": c.text}))
        .collect();
    v["braindump"] = json!(i.braindump);
    Ok(v)
}

#[derive(Clone, Debug, Default)]
pub struct New {
    /// The title (first line); more lines become the braindump.
    pub text: String,
    pub id: Option<String>,
    pub product: Option<String>,
    pub tags: Vec<String>,
    pub by: String,
}

fn create(cx: &Ctx, file: &NewIdeaFile, action: &str, message: String) -> Result<Outcome, KhError> {
    if cx.store.read(&file.path)?.is_some() {
        return Err(KhError::Conflict(format!("{} already exists", file.path)));
    }
    let c = cx.store.commit(
        &[Change::put(&file.path, file.content.clone(), Base::Absent)],
        &message,
    )?;
    Ok(Outcome::new(action)
        .committed(&c)
        .path(&file.path)
        .id(file.slug.as_str()))
}

/// A new idea file already built (the palette's braindump promotion): create-only, so an idea
/// of that slug is a conflict. `slug` is the id of the result.
pub fn put_new(
    cx: &Ctx,
    path: &str,
    slug: &str,
    content: &str,
    message: &str,
) -> Result<Outcome, KhError> {
    if cx.store.read(path)?.is_some() {
        return Err(KhError::Conflict(format!("{path} already exists")));
    }
    let c = cx.store.commit(
        &[Change::put(path, content, Base::Absent)],
        &cx.message(message),
    )?;
    Ok(Outcome::new("idea.new").committed(&c).path(path).id(slug))
}

/// What `kh idea new` makes of its text: the first non-empty line is the title; when there is
/// more, all of it is kept as the braindump.
pub fn split_text(text: &str) -> (String, Option<String>) {
    let t = text.trim();
    let title = t.lines().next().unwrap_or("").trim().to_string();
    let multi = t.lines().filter(|l| !l.trim().is_empty()).count() > 1;
    (title, multi.then(|| t.to_string()))
}

/// `kh idea new`.
pub fn new(cx: &Ctx, n: &New) -> Result<Outcome, KhError> {
    let (title, braindump) = split_text(&n.text);
    let file = new_idea(
        &NewIdea {
            title: title.trim_start_matches('#').trim().to_string(),
            slug: n.id.clone(),
            product: n.product.clone(),
            tags: n.tags.clone(),
            braindump,
            ..NewIdea::default()
        },
        &edit_of(cx, &n.by),
    )
    .map_err(invalid)?;
    let msg = cx.message(format!("kh: idea new {}", file.slug.as_str()));
    create(cx, &file, "idea.new", msg)
}

/// One change of an existing idea, written on the latest text.
fn change(
    cx: &Ctx,
    slug: &str,
    action: &str,
    f: &dyn Fn(&str) -> anyhow::Result<String>,
) -> Result<Outcome, KhError> {
    let slug = slug_arg(slug)?;
    let path = idea_path(&slug);
    let msg = cx.message(format!(
        "kh: {} {}",
        action.replace('.', " "),
        slug.as_str()
    ));
    let c = cx.store.edit(&path, &msg, &|old| {
        let old = old.ok_or_else(|| missing(&slug))?;
        let text = std::str::from_utf8(old)
            .map_err(|_| KhError::Invalid(format!("{path} is not UTF-8 text")))?;
        f(text).map(String::into_bytes).map_err(invalid)
    })?;
    Ok(Outcome::new(action)
        .committed(&c)
        .path(&path)
        .id(slug.as_str()))
}

pub fn log(cx: &Ctx, slug: &str, text: &str, by: &str) -> Result<Outcome, KhError> {
    let e = edit_of(cx, by);
    change(cx, slug, "idea.log", &|old| log_idea(old, text, &e))
}

pub fn challenge(cx: &Ctx, slug: &str, text: &str) -> Result<Outcome, KhError> {
    change(cx, slug, "idea.challenge", &|old| {
        add_idea_challenge(old, text, &cx.now)
    })
}

pub fn dump(cx: &Ctx, slug: &str, text: &str) -> Result<Outcome, KhError> {
    change(cx, slug, "idea.dump", &|old| {
        append_idea_braindump(old, text, &cx.now)
    })
}

pub fn summary(cx: &Ctx, slug: &str, text: &str) -> Result<Outcome, KhError> {
    change(cx, slug, "idea.summary", &|old| {
        set_idea_summary(old, text, &cx.now)
    })
}

pub fn status(
    cx: &Ctx,
    slug: &str,
    status: IdeaStatus,
    reason: Option<&str>,
    by: &str,
) -> Result<Outcome, KhError> {
    let e = edit_of(cx, by);
    let o = change(cx, slug, "idea.status", &|old| {
        set_idea_status(old, status, reason, &e)
    })?;
    Ok(o.with("status", status.as_str()))
}

/// `kh idea import`: every `kh-idea` block of `text`, one commit each. The result of each block
/// is its own (one failing block does not stop the others).
pub fn import(cx: &Ctx, text: &str, by: &str) -> Result<Vec<Result<Outcome, KhError>>, KhError> {
    let handoffs = parse_idea_handoffs(text).map_err(invalid)?;
    if handoffs.is_empty() {
        return Err(KhError::Invalid(
            "no kh-idea block found in the input: paste the block the chat app wrote, fences and all"
                .into(),
        ));
    }
    let e = edit_of(cx, by);
    Ok(handoffs
        .iter()
        .map(|h| {
            // A hand-off without a slug makes a new idea and never overwrites one.
            let slug = match (&h.slug, &h.title) {
                (Some(s), _) => slug_arg(s)?,
                (None, Some(t)) => slugify_idea_title(t),
                (None, None) => return Err(KhError::Invalid("a new idea needs a title".into())),
            };
            let path = idea_path(&slug);
            let creates_only = h.slug.is_none();
            let msg = cx.message(format!("kh: idea import {}", slug.as_str()));
            let created = std::cell::Cell::new(false);
            let h = &{
                let mut h = h.clone();
                h.slug.get_or_insert_with(|| slug.as_str().to_string());
                h
            };
            let c = cx.store.edit(&path, &msg, &|old| {
                if creates_only && old.is_some() {
                    return Err(KhError::Conflict(format!("{path} already exists")));
                }
                created.set(old.is_none());
                let old = old
                    .map(|b| {
                        std::str::from_utf8(b)
                            .map_err(|_| KhError::Invalid(format!("{path} is not UTF-8 text")))
                    })
                    .transpose()?;
                apply_idea_handoff(old, h, &e)
                    .map(|f| f.content.into_bytes())
                    .map_err(invalid)
            })?;
            Ok(Outcome::new("idea.import")
                .committed(&c)
                .path(&path)
                .id(slug.as_str())
                .with("created", created.get()))
        })
        .collect())
}

#[cfg(test)]
mod put_new_tests {
    use super::*;

    #[test]
    fn put_new_creates_once() {
        let m = crate::store::mem::MemStore::new();
        let c = Ctx::new(&m, "2026-03-04T10:00:00+00:00[UTC]".parse().unwrap());
        let o = put_new(&c, ".kh/ideas/x.md", "x", "body", "msg").unwrap();
        assert_eq!(o.id.as_deref(), Some("x"));
        assert_eq!(m.text(".kh/ideas/x.md").unwrap(), "body");
        assert!(matches!(
            put_new(&c, ".kh/ideas/x.md", "x", "again", "msg"),
            Err(KhError::Conflict(_))
        ));
    }
}
