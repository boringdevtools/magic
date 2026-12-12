//! Structural 3-way merge of list formats (port of REF `formats/merge.ts`).
//!
//! Items are matched by identity, so additions on both sides merge where a line diff3 would
//! conflict. Supported kinds: `.todos.md`, `.actionlog.md`, `.sheet.csv`, `.sheet.json`.
//! TODO: `.readitlater.json` is declined (`None`, so the caller line-merges) until
//! `read_later.rs` has a parser/serializer to round-trip through.

use std::collections::{HashMap, HashSet};

use super::action_log::{ActionLogEntry, ActionLogFile, parse_action_log, serialize_action_log};
use super::read_later::{
    ReadItLaterConfig, ReadItem, parse_read_it_later, serialize_read_it_later,
};
use super::sheet::merge::{merge_sheet_csv, merge_sheet_meta};
use super::todos::{Milestone, TodoData, TodoItem, parse_todos, serialize_todos};

/// A clean merge or a conflict (same shape as core's `MergeResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructuralMergeResult {
    Clean(String),
    Conflict,
}

/// `None`: this input cannot be merged structurally (e.g. a lossy round-trip); use a line merge.
pub type StructuralMergeFn = fn(&str, &str, &str) -> Option<StructuralMergeResult>;

/// Lower-case path suffixes that have a structural merger.
pub const STRUCTURAL_SUFFIXES: [&str; 5] = [
    ".todos.md",
    ".readitlater.json",
    ".actionlog.md",
    ".sheet.csv",
    ".sheet.json",
];

/// The merger registered for a lower-case path suffix (`.todos.md`, ...).
pub fn structural_merger(suffix: &str) -> Option<StructuralMergeFn> {
    Some(match suffix {
        ".todos.md" => |b, l, r| to_result(merge_todos(b, l, r)),
        ".readitlater.json" => |b, l, r| to_result(merge_read_it_later(b, l, r)),
        ".actionlog.md" => |b, l, r| to_result(merge_action_log(b, l, r)),
        ".sheet.csv" => merge_sheet_csv,
        ".sheet.json" => merge_sheet_meta,
        _ => return None,
    })
}

/// `Unsupported` means the structural merge cannot speak for this input; diff3 takes over.
enum Outcome<T> {
    Merged(T),
    Conflict,
    Unsupported,
}
use Outcome::{Conflict, Merged, Unsupported};

/// Parses all three versions, or `None` when any would not survive parse -> serialize
/// unchanged: merging the parsed form would silently drop what the parser ignores.
fn parse_all<D>(
    parse: fn(&str) -> D,
    serialize: fn(&D) -> String,
    texts: [&str; 3],
) -> Option<[D; 3]> {
    let mut out = Vec::new();
    for text in texts {
        let data = parse(text);
        if !text.is_empty() && serialize(&data) != text {
            return None;
        }
        out.push(data);
    }
    out.try_into().ok()
}

fn merge_scalar<T: PartialEq>(base: T, local: T, remote: T) -> Outcome<T> {
    if local == base {
        Merged(remote)
    } else if remote == base || local == remote {
        Merged(local)
    } else {
        Conflict
    }
}

/// `None` when two items share a key: they cannot be told apart reliably.
fn by_key<'a, T>(items: &'a [T], key_of: &dyn Fn(&T) -> String) -> Option<HashMap<String, &'a T>> {
    let mut map = HashMap::new();
    for item in items {
        if map.insert(key_of(item), item).is_some() {
            return None;
        }
    }
    Some(map)
}

/// Whether `side` keeps the base's relative order of the items both still hold.
fn keeps_base_order(base: &[String], side: &[String]) -> bool {
    let in_side: HashSet<&String> = side.iter().collect();
    let in_base: HashSet<&String> = base.iter().collect();
    let a = base.iter().filter(|k| in_side.contains(k));
    let b = side.iter().filter(|k| in_base.contains(k));
    a.eq(b)
}

/// Key-based three-way merge of a list. Additions on either side are kept; a deletion wins
/// over an unchanged item but conflicts with a modification; one-sided modifications are
/// taken; different modifications on both sides conflict. Order follows local, unless only
/// remote reordered; the other side's additions go right after their predecessor there.
fn merge_list<T: Clone + PartialEq>(
    base: &[T],
    local: &[T],
    remote: &[T],
    key_of: &dyn Fn(&T) -> String,
) -> Outcome<Vec<T>> {
    let (Some(b), Some(l), Some(r)) = (
        by_key(base, key_of),
        by_key(local, key_of),
        by_key(remote, key_of),
    ) else {
        return Unsupported;
    };
    let keys_of = |items: &[T]| -> Vec<String> { items.iter().map(key_of).collect() };
    let (base_keys, local_keys, remote_keys) = (keys_of(base), keys_of(local), keys_of(remote));

    let mut result: HashMap<&str, T> = HashMap::new();
    for key in base_keys.iter().chain(&local_keys).chain(&remote_keys) {
        let (bv, lv, rv) = (b.get(key), l.get(key), r.get(key));
        match (bv, lv, rv) {
            (None, Some(lv), Some(rv)) => {
                if lv != rv {
                    return Conflict;
                }
                result.insert(key, (*lv).clone());
            }
            (None, Some(v), None) | (None, None, Some(v)) => {
                result.insert(key, (*v).clone());
            }
            (Some(bv), Some(lv), Some(rv)) => match merge_scalar(*bv, *lv, *rv) {
                Merged(v) => {
                    result.insert(key, v.clone());
                }
                _ => return Conflict,
            },
            (Some(bv), Some(v), None) | (Some(bv), None, Some(v)) if v != bv => return Conflict,
            _ => {}
        }
    }

    let remote_leads =
        keeps_base_order(&base_keys, &local_keys) && !keeps_base_order(&base_keys, &remote_keys);
    let (lead, other) = if remote_leads {
        (&remote_keys, &local_keys)
    } else {
        (&local_keys, &remote_keys)
    };
    let mut order: Vec<&str> = lead
        .iter()
        .map(String::as_str)
        .filter(|k| result.contains_key(k))
        .collect();
    let mut placed: HashSet<&str> = order.iter().copied().collect();
    let mut predecessor: Option<&str> = None;
    for key in other {
        let key = key.as_str();
        if !result.contains_key(key) {
            continue;
        }
        if !placed.contains(key) {
            let at = predecessor.map_or(0, |p| {
                order.iter().position(|k| *k == p).map_or(0, |i| i + 1)
            });
            order.insert(at, key);
            placed.insert(key);
        }
        predecessor = Some(key);
    }
    Merged(order.iter().filter_map(|k| result.remove(k)).collect())
}

fn merge_todos(base: &str, local: &str, remote: &str) -> Outcome<String> {
    let Some([b, l, r]) = parse_all(parse_todos, serialize_todos, [base, local, remote]) else {
        return Unsupported;
    };

    // Item ids are positional (`item-<index>`), so they shift whenever an item is added or
    // removed above; creation time is the stable identity, with the text for legacy items.
    // An explicit `::id::` wins. A todo only some sides have an id for (backfill) is matched
    // through its fallback key so it is not mistaken for a delete plus an add.
    let fallback_key = |item: &TodoItem| {
        item.created_at
            .clone()
            .unwrap_or_else(|| format!("text:{}", item.text))
    };
    let mut id_by_fallback: HashMap<String, String> = HashMap::new();
    for item in b.items.iter().chain(&l.items).chain(&r.items) {
        if let Some(id) = &item.todo_id {
            id_by_fallback.insert(fallback_key(item), id.clone());
        }
    }
    let item_key = |item: &TodoItem| -> String {
        match item
            .todo_id
            .as_ref()
            .or_else(|| id_by_fallback.get(&fallback_key(item)))
        {
            Some(id) => format!("id:{id}"),
            None => fallback_key(item),
        }
    };
    let without_id = |items: &[TodoItem]| -> Vec<TodoItem> {
        items
            .iter()
            .map(|i| TodoItem {
                id: String::new(),
                ..i.clone()
            })
            .collect()
    };
    let items = merge_list(
        &without_id(&b.items),
        &without_id(&l.items),
        &without_id(&r.items),
        &item_key,
    );
    let milestones = merge_list::<Milestone>(&b.milestones, &l.milestones, &r.milestones, &|m| {
        m.id.clone()
    });
    let color = merge_scalar(b.color, l.color, r.color);
    let (Merged(items), Merged(milestones), Merged(color)) = (items, milestones, color) else {
        return Conflict;
    };
    let data = TodoData {
        milestones,
        items: items
            .into_iter()
            .enumerate()
            .map(|(i, item)| TodoItem {
                id: format!("item-{i}"),
                ..item
            })
            .collect(),
        is_legacy_format: false,
        color,
    };
    Merged(serialize_todos(&data))
}

/// Log entries have no id; identical lines are interchangeable, so an occurrence count
/// disambiguates them.
fn key_log_entries(entries: &[ActionLogEntry]) -> Vec<(String, ActionLogEntry)> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    entries
        .iter()
        .map(|e| {
            let base = format!("{}\u{0}{}", e.timestamp, e.description);
            let n = seen.entry(base.clone()).or_insert(0);
            let key = format!("{base}\u{0}{n}");
            *n += 1;
            (key, e.clone())
        })
        .collect()
}

fn is_chronological(entries: &[ActionLogEntry]) -> bool {
    entries.windows(2).all(|w| w[0].timestamp <= w[1].timestamp)
}

fn merge_read_it_later(base: &str, local: &str, remote: &str) -> Outcome<String> {
    let Some([b, l, r]) = parse_all(
        parse_read_it_later_text,
        serialize_read_it_later,
        [base, local, remote],
    ) else {
        return Unsupported;
    };
    match merge_list(&b.items, &l.items, &r.items, &|i: &ReadItem| i.id.clone()) {
        Merged(items) => Merged(serialize_read_it_later(&ReadItLaterConfig { items })),
        Conflict => Conflict,
        Unsupported => Unsupported,
    }
}

fn parse_read_it_later_text(text: &str) -> ReadItLaterConfig {
    parse_read_it_later(Some(text))
}

fn merge_action_log(base: &str, local: &str, remote: &str) -> Outcome<String> {
    let Some([b, l, r]) = parse_all(
        parse_action_log,
        serialize_action_log,
        [base, local, remote],
    ) else {
        return Unsupported;
    };
    let entries = merge_list(
        &key_log_entries(&b.entries),
        &key_log_entries(&l.entries),
        &key_log_entries(&r.entries),
        &|(key, _)| key.clone(),
    );
    let frontmatter = merge_list(&b.frontmatter, &l.frontmatter, &r.frontmatter, &|(k, _)| {
        k.clone()
    });
    let (Merged(entries), Merged(frontmatter)) = (entries, frontmatter) else {
        return Conflict;
    };
    let mut ordered: Vec<ActionLogEntry> = entries.into_iter().map(|(_, e)| e).collect();
    // The log is appended oldest first; keep it that way when both sides were, so entries
    // appended on both devices interleave by time instead of by device.
    if is_chronological(&l.entries) && is_chronological(&r.entries) {
        ordered.sort_by(|p, q| p.timestamp.cmp(&q.timestamp));
    }
    Merged(serialize_action_log(&ActionLogFile {
        frontmatter,
        entries: ordered,
    }))
}

/// One side's change against the base: base lines `start..end` become `lines`.
struct Hunk<'a> {
    start: usize,
    end: usize,
    lines: Vec<&'a str>,
}

/// LCS-based hunks of `side` against `base`.
fn hunks<'a>(base: &[&str], side: &[&'a str]) -> Vec<Hunk<'a>> {
    let pre = base.iter().zip(side).take_while(|(a, b)| a == b).count();
    let suf = base[pre..]
        .iter()
        .rev()
        .zip(side[pre..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (b, s) = (&base[pre..base.len() - suf], &side[pre..side.len() - suf]);
    let (n, m) = (b.len(), s.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if b[i] == s[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    let (mut hi, mut hj) = (0, 0);
    let flush = |hi: usize, i: usize, hj: usize, j: usize, out: &mut Vec<Hunk<'a>>| {
        if i > hi || j > hj {
            out.push(Hunk {
                start: pre + hi,
                end: pre + i,
                lines: side[pre + hj..pre + j].to_vec(),
            });
        }
    };
    while i < n && j < m {
        if b[i] == s[j] {
            flush(hi, i, hj, j, &mut out);
            i += 1;
            j += 1;
            (hi, hj) = (i, j);
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    flush(hi, n, hj, m, &mut out);
    out
}

fn overlaps(a: &Hunk, b: &Hunk) -> bool {
    a.start == b.start || (a.start < b.end && b.start < a.end)
}

/// Line-level 3-way merge (diff3): `None` on overlapping, different changes.
pub fn merge_lines(base: &str, local: &str, remote: &str) -> Option<String> {
    let split = |t: &'_ str| -> Vec<String> { t.split_inclusive('\n').map(String::from).collect() };
    let (b, l, r) = (split(base), split(local), split(remote));
    fn view(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }
    let (bv, lv, rv) = (view(&b), view(&l), view(&r));
    let (hl, hr) = (hunks(&bv, &lv), hunks(&bv, &rv));
    let (mut i, mut j, mut pos) = (0, 0, 0);
    let mut out = String::new();
    while i < hl.len() || j < hr.len() {
        let take_left = match (hl.get(i), hr.get(j)) {
            (Some(a), Some(b)) => {
                if overlaps(a, b) {
                    if a.start != b.start || a.end != b.end || a.lines != b.lines {
                        return None;
                    }
                    j += 1;
                    true
                } else {
                    a.start < b.start
                }
            }
            (Some(_), None) => true,
            _ => false,
        };
        let h = if take_left {
            i += 1;
            &hl[i - 1]
        } else {
            j += 1;
            &hr[j - 1]
        };
        for line in &bv[pos..h.start] {
            out.push_str(line);
        }
        for line in &h.lines {
            out.push_str(line);
        }
        pos = h.end;
    }
    for line in &bv[pos..] {
        out.push_str(line);
    }
    Some(out)
}

/// 3-way merge by file kind: the structural merger for the path's suffix, else a line merge.
/// `Err(())` = conflict.
pub fn merge_for_path(path: &str, base: &str, local: &str, remote: &str) -> Result<String, ()> {
    let lower = path.to_lowercase();
    let structural = STRUCTURAL_SUFFIXES
        .iter()
        .find(|s| lower.ends_with(*s))
        .and_then(|s| structural_merger(s))
        .and_then(|f| f(base, local, remote));
    match structural {
        Some(StructuralMergeResult::Clean(t)) => Ok(t),
        Some(StructuralMergeResult::Conflict) => Err(()),
        None => merge_lines(base, local, remote).ok_or(()),
    }
}

fn to_result(outcome: Outcome<String>) -> Option<StructuralMergeResult> {
    match outcome {
        Merged(content) => Some(StructuralMergeResult::Clean(content)),
        Conflict => Some(StructuralMergeResult::Conflict),
        Unsupported => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::todos::TodoStatus;

    fn merge_file(
        suffix: &str,
        base: &str,
        local: &str,
        remote: &str,
    ) -> Option<StructuralMergeResult> {
        structural_merger(suffix).expect("merger")(base, local, remote)
    }

    fn clean(r: Option<StructuralMergeResult>) -> String {
        match r {
            Some(StructuralMergeResult::Clean(s)) => s,
            other => panic!("expected clean, got {other:?}"),
        }
    }

    mod lines {
        use super::*;

        #[test]
        fn disjoint_edits_merge() {
            let b = "a\nb\nc\nd\n";
            assert_eq!(
                merge_lines(b, "A\nb\nc\nd\n", "a\nb\nc\nD\n").unwrap(),
                "A\nb\nc\nD\n"
            );
        }
        #[test]
        fn insertions_on_both_ends_merge() {
            let b = "a\nb\n";
            assert_eq!(
                merge_lines(b, "x\na\nb\n", "a\nb\ny\n").unwrap(),
                "x\na\nb\ny\n"
            );
        }
        #[test]
        fn same_change_applies_once() {
            assert_eq!(merge_lines("a\nb\n", "a\nX\n", "a\nX\n").unwrap(), "a\nX\n");
        }
        #[test]
        fn clashing_change_conflicts() {
            assert_eq!(merge_lines("a\nb\n", "a\nX\n", "a\nY\n"), None);
        }
        #[test]
        fn delete_and_edit_elsewhere() {
            assert_eq!(
                merge_lines("a\nb\nc\n", "b\nc\n", "a\nb\nC\n").unwrap(),
                "b\nC\n"
            );
        }
        #[test]
        fn path_uses_structural_merger_then_lines() {
            let r = merge_for_path(
                "x/a.readitlater.json",
                "{",
                "{\"items\": []}",
                "{ \"items\": [] }",
            );
            assert_eq!(r, Err(()), "declined structural, clashing lines");
            assert_eq!(
                merge_for_path("n.md", "a\n", "a\nb\n", "z\na\n").unwrap(),
                "z\na\nb\n"
            );
        }
    }

    mod read_it_later {
        use super::*;
        use serde_json::json;

        fn item(id: &str, name: &str) -> ReadItem {
            ReadItem {
                id: id.into(),
                url: json!(format!("https://example.com/{id}")),
                name: Some(json!(name)),
                status: Some("new".into()),
                tags: Some(json!([])),
                created_at: Some(1.into()),
                updated_at: Some(1.into()),
                ..Default::default()
            }
        }
        fn ser(items: Vec<ReadItem>) -> String {
            serialize_read_it_later(&ReadItLaterConfig { items })
        }
        fn ids(text: &str) -> Vec<String> {
            parse_read_it_later(Some(text))
                .items
                .into_iter()
                .map(|i| i.id)
                .collect()
        }
        fn base_items() -> Vec<ReadItem> {
            vec![item("1", "one"), item("2", "two"), item("3", "three")]
        }
        const SUFFIX: &str = ".readitlater.json";

        #[test]
        fn keeps_items_added_on_both_sides() {
            let mut l = base_items();
            l.push(item("L", "local"));
            let mut r = base_items();
            r.push(item("R", "remote"));
            let out = clean(merge_file(SUFFIX, &ser(base_items()), &ser(l), &ser(r)));
            assert_eq!(ids(&out), ["1", "2", "3", "R", "L"]);
        }

        #[test]
        fn read_mark_merges_with_delete_of_another() {
            let mut l = base_items();
            l[0].status = Some("read".into());
            l[0].updated_at = Some(99.into());
            let r = vec![item("1", "one"), item("3", "three")];
            let out = clean(merge_file(
                SUFFIX,
                &ser(base_items()),
                &ser(l.clone()),
                &ser(r),
            ));
            let got = parse_read_it_later(Some(&out)).items;
            assert_eq!(got, vec![l[0].clone(), item("3", "three")]);
        }

        #[test]
        fn delete_vs_modify_conflicts() {
            let mut l = base_items();
            l[1].status = Some("read".into());
            let r = vec![item("1", "one"), item("3", "three")];
            assert_eq!(
                merge_file(SUFFIX, &ser(base_items()), &ser(l), &ser(r)),
                Some(StructuralMergeResult::Conflict)
            );
        }

        #[test]
        fn invalid_json_declines() {
            assert_eq!(
                merge_file(SUFFIX, "{", "{\"items\": []}", "{ \"items\": [] }"),
                None
            );
        }
    }

    mod todos {
        use super::*;

        fn todo(text: &str, minute: u32) -> TodoItem {
            TodoItem {
                id: String::new(),
                text: text.into(),
                status: TodoStatus::Backlog,
                tags: vec![],
                milestone_id: None,
                priority: None,
                prompt: None,
                created_at: Some(format!("2026-11-05T10:{minute:02}:00.000Z")),
                updated_at: Some(1_000 + u64::from(minute)),
                due_date: None,
                due_time: None,
                repeat: None,
                done_log: None,
                todo_id: Some(format!("id{minute:06}")),
            }
        }
        fn data(items: Vec<TodoItem>) -> TodoData {
            TodoData {
                items: items
                    .into_iter()
                    .enumerate()
                    .map(|(i, t)| TodoItem {
                        id: format!("item-{i}"),
                        ..t
                    })
                    .collect(),
                ..TodoData::default()
            }
        }
        fn base_items() -> Vec<TodoItem> {
            vec![todo("a", 1), todo("b", 2), todo("c", 3)]
        }
        fn with(extra: TodoItem) -> Vec<TodoItem> {
            let mut v = base_items();
            v.push(extra);
            v
        }
        fn base() -> String {
            serialize_todos(&data(base_items()))
        }
        fn merge(local: TodoData, remote: TodoData) -> Option<StructuralMergeResult> {
            merge_file(
                ".todos.md",
                &base(),
                &serialize_todos(&local),
                &serialize_todos(&remote),
            )
        }
        fn texts(content: &str) -> Vec<String> {
            parse_todos(content)
                .items
                .into_iter()
                .map(|i| i.text)
                .collect()
        }
        fn edited(index: usize, f: impl Fn(&mut TodoItem)) -> TodoData {
            let mut items = base_items();
            f(&mut items[index]);
            data(items)
        }

        #[test]
        fn keeps_items_added_on_both_sides() {
            let r = merge(
                data(with(todo("local", 10))),
                data(with(todo("remote", 11))),
            );
            assert_eq!(texts(&clean(r)), ["a", "b", "c", "remote", "local"]);
        }

        #[test]
        fn places_a_remote_addition_after_its_remote_predecessor() {
            let mut remote = with(todo("r", 11));
            let moved = remote.pop().unwrap();
            remote.insert(1, moved);
            let r = merge(data(with(todo("l", 10))), data(remote));
            assert_eq!(texts(&clean(r)), ["a", "r", "b", "c", "l"]);
        }

        #[test]
        fn merges_a_deletion_on_one_side_with_a_status_change_on_the_other() {
            let local = data(base_items()[1..].to_vec());
            let remote = edited(1, |t| t.status = TodoStatus::Done);
            let items = parse_todos(&clean(merge(local, remote))).items;
            let got: Vec<_> = items.iter().map(|i| (i.text.as_str(), i.status)).collect();
            assert_eq!(got, [("b", TodoStatus::Done), ("c", TodoStatus::Backlog)]);
        }

        #[test]
        fn conflicts_when_one_side_deletes_an_item_the_other_modified() {
            let local = data(base_items()[1..].to_vec());
            let remote = edited(0, |t| t.text = "A".into());
            assert_eq!(merge(local, remote), Some(StructuralMergeResult::Conflict));
        }

        #[test]
        fn conflicts_when_both_sides_modify_the_same_item_differently() {
            let r = merge(
                edited(1, |t| t.text = "x".into()),
                edited(1, |t| t.text = "y".into()),
            );
            assert_eq!(r, Some(StructuralMergeResult::Conflict));
        }

        #[test]
        fn merges_milestones_and_colour_as_separate_fields() {
            let mut with_m = data(base_items());
            with_m.milestones.push(Milestone {
                id: "m1".into(),
                name: "Launch".into(),
                due_date: None,
            });
            let m_base = serialize_todos(&with_m);
            let mut local = with_m.clone();
            local.color = Some("sky".into());
            let mut remote = data(with(todo("r", 11)));
            remote.milestones = with_m.milestones.clone();
            remote.milestones[0].due_date = Some("2026-12-01".into());
            let out = clean(merge_file(
                ".todos.md",
                &m_base,
                &serialize_todos(&local),
                &serialize_todos(&remote),
            ));
            let d = parse_todos(&out);
            assert_eq!(d.color.as_deref(), Some("sky"));
            assert_eq!(
                d.milestones,
                [Milestone {
                    id: "m1".into(),
                    name: "Launch".into(),
                    due_date: Some("2026-12-01".into())
                }]
            );
            assert_eq!(texts(&out), ["a", "b", "c", "r"]);
        }

        #[test]
        fn declines_when_a_version_does_not_round_trip() {
            let b = base();
            let lossy = format!("Notes for the week\n\n{b}");
            let local = lossy.replacen("- [ ] a", "- [x] a", 1);
            let remote = lossy.replacen("- [ ] c", "- [x] c", 1);
            assert_eq!(merge_file(".todos.md", &lossy, &local, &remote), None);
            let r = serialize_todos(&data(with(todo("r", 9))));
            assert_eq!(merge_file(".todos.md", &b, &format!("{b}junk\n"), &r), None);
        }
    }

    #[test]
    fn unknown_suffix_has_no_merger() {
        assert!(structural_merger(".unknown").is_none());
    }

    mod action_log {
        use super::*;

        fn entry(description: &str, minute: u32) -> ActionLogEntry {
            ActionLogEntry {
                timestamp: format!("2026-11-05 10:{minute:02}:00"),
                description: description.into(),
                tags: vec![],
            }
        }
        fn file(entries: Vec<ActionLogEntry>) -> ActionLogFile {
            ActionLogFile {
                frontmatter: vec![("title".into(), "Log".into())],
                entries,
            }
        }
        fn base_entries() -> Vec<ActionLogEntry> {
            vec![entry("first", 1), entry("second", 2)]
        }
        fn plus(extra: &[ActionLogEntry]) -> Vec<ActionLogEntry> {
            let mut v = base_entries();
            v.extend_from_slice(extra);
            v
        }
        fn descriptions(content: &str) -> Vec<String> {
            parse_action_log(content)
                .entries
                .into_iter()
                .map(|e| e.description)
                .collect()
        }

        #[test]
        fn keeps_entries_appended_on_both_sides_in_time_order() {
            let base = serialize_action_log(&file(base_entries()));
            let local = serialize_action_log(&file(plus(&[entry("local later", 9)])));
            let remote = serialize_action_log(&file(plus(&[
                entry("remote early", 5),
                entry("remote late", 12),
            ])));
            let out = clean(merge_file(".actionlog.md", &base, &local, &remote));
            assert_eq!(
                descriptions(&out),
                [
                    "first",
                    "second",
                    "remote early",
                    "local later",
                    "remote late"
                ]
            );
            assert_eq!(
                parse_action_log(&out).frontmatter,
                [("title".to_string(), "Log".to_string())]
            );
        }

        #[test]
        fn applies_a_deletion_from_one_side() {
            let base = serialize_action_log(&file(base_entries()));
            let local = serialize_action_log(&file(base_entries()[1..].to_vec()));
            let remote = serialize_action_log(&file(plus(&[entry("third", 3)])));
            let out = clean(merge_file(".actionlog.md", &base, &local, &remote));
            assert_eq!(descriptions(&out), ["second", "third"]);
        }
    }

    mod todo_ids {
        use super::*;

        fn t(text: &str, id: Option<&str>, n: u32) -> String {
            let id = id.map_or(String::new(), |i| format!(" ::id:: {i}"));
            format!("- [ ] {text}\n::updated:: {n} ::created:: 2026-01-0{n}T00:00:00.000Z{id}\n")
        }

        #[test]
        fn matches_a_todo_by_id_when_its_text_changed_on_one_side_and_another_was_added() {
            let base = t("a", Some("aaaaaaaa"), 1);
            let remote = format!("{base}{}", t("b", Some("bbbbbbbb"), 2));
            let r = merge_file(".todos.md", &base, &t("a2", Some("aaaaaaaa"), 1), &remote);
            assert_eq!(
                r,
                Some(StructuralMergeResult::Clean(format!(
                    "{}{}",
                    t("a2", Some("aaaaaaaa"), 1),
                    t("b", Some("bbbbbbbb"), 2)
                )))
            );
        }

        #[test]
        fn treats_an_id_backfilled_on_one_side_as_the_same_todo() {
            let base = t("a", None, 1);
            let r = merge_file(".todos.md", &base, &t("a", Some("aaaaaaaa"), 1), &base);
            assert_eq!(
                r,
                Some(StructuralMergeResult::Clean(t("a", Some("aaaaaaaa"), 1)))
            );
        }

        #[test]
        fn conflicts_when_both_sides_edit_the_same_id_differently() {
            let base = t("a", Some("aaaaaaaa"), 1);
            let r = merge_file(
                ".todos.md",
                &base,
                &t("x", Some("aaaaaaaa"), 1),
                &t("y", Some("aaaaaaaa"), 1),
            );
            assert_eq!(r, Some(StructuralMergeResult::Conflict));
        }
    }
}
