//! One change in a TOML text. Comments, order and spacing of everything else stay. Pure.

use serde::Deserialize;
use serde_json::{Map, Value as Json};
use toml_edit::{
    Array, ArrayOfTables, Decor, Document, DocumentMut, InlineTable, Item, Table, Value,
};

/// A key of a table, or a place in a list.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Step {
    At(usize),
    Key(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A table becomes an inline one.
    Set(Json),
    /// A table with a header of its own.
    Table(Map<String, Json>),
    /// At the end of the list that the path names; a table becomes a `[[..]]`.
    Add(Json),
    Remove,
    /// The entry that the path names goes to this place of its list.
    Move(usize),
}

const GONE: &str = "this is no longer in the file";

type Done<T = ()> = Result<T, String>;

pub fn apply(text: &str, path: &[Step], change: &Change) -> Done<String> {
    if let Change::Remove = change
        && let Some(rest) = cut_lines(text, path)?
    {
        return Ok(rest);
    }
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.message().to_owned())?;
    let Some((last, above)) = path.split_last() else {
        return Err("the path is empty".into());
    };
    match change {
        Change::Set(value) => put(&mut doc, above, last, item(value)?, false)?,
        Change::Table(map) => put(&mut doc, above, last, Item::Table(table(map)?), true)?,
        Change::Add(value) => add(&mut doc, path, value)?,
        Change::Remove => remove(&mut doc, above, last)?,
        Change::Move(to) => reorder(&mut doc, above, last, *to)?,
    }
    let mut out = doc.to_string();
    if !text.starts_with('\n') {
        out = out.trim_start_matches('\n').to_owned();
    }
    toml::from_str::<toml::Table>(&out)
        .map_err(|e| format!("the change does not fit into the file: {}", e.message()))?;
    Ok(out)
}

/// What somebody typed: TOML, or a text if it looks like nothing else.
pub fn typed(raw: &str) -> Done<Json> {
    let raw = raw.trim();
    let parsed = toml::from_str::<toml::Table>(&format!("x = {raw}"))
        .ok()
        .filter(|t| t.len() == 1);
    match parsed.and_then(|mut t| t.remove("x")) {
        Some(v) => serde_json::to_value(v).map_err(|e| e.to_string()),
        None if raw.is_empty() => Err("no value".into()),
        None if raw.starts_with(['[', '{', '"', '\'']) => Err("not a TOML value".into()),
        None => Ok(Json::from(raw)),
    }
}

/// The same apart from `1` and `1.0`.
pub fn same(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(a), Json::Number(b)) => a.as_f64() == b.as_f64(),
        (Json::Array(a), Json::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Json::Object(a), Json::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|b| same(v, b)))
        }
        _ => a == b,
    }
}

enum Node<'a> {
    Table(&'a mut Table),
    Inline(&'a mut InlineTable),
    Tables(&'a mut ArrayOfTables),
    Array(&'a mut Array),
    Leaf,
}

fn of_value(value: &mut Value) -> Node<'_> {
    match value {
        Value::Array(a) => Node::Array(a),
        Value::InlineTable(t) => Node::Inline(t),
        _ => Node::Leaf,
    }
}

fn of_item(item: &mut Item) -> Node<'_> {
    match item {
        Item::Table(t) => Node::Table(t),
        Item::ArrayOfTables(t) => Node::Tables(t),
        Item::Value(v) => of_value(v),
        Item::None => Node::Leaf,
    }
}

/// `make`: tables that are missing on the way come into being.
fn walk<'a>(mut at: Node<'a>, path: &[Step], make: bool) -> Done<Node<'a>> {
    for step in path {
        at = match (at, step) {
            (Node::Table(t), Step::Key(k)) => {
                if make && !t.contains_key(k) {
                    let mut new = Table::new();
                    new.set_implicit(true);
                    new.set_dotted(t.is_dotted());
                    t.insert(k, Item::Table(new));
                }
                of_item(t.get_mut(k).ok_or(GONE)?)
            }
            (Node::Inline(t), Step::Key(k)) => {
                if make && !t.contains_key(k) {
                    insert(t, k, InlineTable::new().into());
                }
                of_value(t.get_mut(k).ok_or(GONE)?)
            }
            (Node::Tables(t), Step::At(i)) => Node::Table(t.get_mut(*i).ok_or(GONE)?),
            (Node::Array(a), Step::At(i)) => of_value(a.get_mut(*i).ok_or(GONE)?),
            _ => return Err(GONE.into()),
        };
    }
    Ok(at)
}

fn number(n: &serde_json::Number) -> Value {
    n.as_i64()
        .map_or_else(|| n.as_f64().unwrap_or_default().into(), Value::from)
}

/// As people write an entry.
fn name_first(map: &Map<String, Json>) -> impl Iterator<Item = (&String, &Json)> {
    map.iter()
        .filter(|(k, _)| *k == "name")
        .chain(map.iter().filter(|(k, _)| *k != "name"))
}

fn value(json: &Json) -> Done<Value> {
    Ok(match json {
        Json::Null => return Err("no value".into()),
        Json::Bool(b) => (*b).into(),
        Json::Number(n) => number(n),
        Json::String(s) => s.as_str().into(),
        Json::Array(all) => Value::Array(
            all.iter()
                .map(value)
                .collect::<Done<Vec<_>>>()?
                .into_iter()
                .collect(),
        ),
        Json::Object(map) => {
            let mut table = InlineTable::new();
            for (k, v) in name_first(map) {
                table.insert(k, value(v)?);
            }
            Value::InlineTable(table)
        }
    })
}

fn item(json: &Json) -> Done<Item> {
    value(json).map(Item::Value)
}

fn table(map: &Map<String, Json>) -> Done<Table> {
    let mut table = Table::new();
    for (k, v) in name_first(map) {
        table.insert(k, item(v)?);
    }
    Ok(table)
}

fn json(value: &Value) -> Json {
    match value {
        Value::String(s) => s.value().as_str().into(),
        Value::Integer(i) => (*i.value()).into(),
        Value::Float(f) => (*f.value()).into(),
        Value::Boolean(b) => (*b.value()).into(),
        Value::Datetime(d) => d.value().to_string().into(),
        Value::Array(a) => a.iter().map(json).collect(),
        Value::InlineTable(t) => {
            Json::Object(t.iter().map(|(k, v)| (k.to_owned(), json(v))).collect())
        }
    }
}

/// `new` in the place of `old`, with the spacing and the comments of `old`.
fn replaced(old: &Value, new: Value) -> Value {
    let mut new = match (old, new) {
        (Value::Array(old), Value::Array(new)) => {
            let mut list = old.clone();
            fill(&mut list, new.iter().cloned().collect());
            return Value::Array(list);
        }
        (Value::InlineTable(old), Value::InlineTable(new)) => {
            let mut table = old.clone();
            table.retain(|k, _| new.contains_key(k));
            for (k, v) in &new {
                insert(&mut table, k, v.clone());
            }
            return Value::InlineTable(table);
        }
        (Value::Float(_), Value::Integer(i)) => Value::from(*i.value() as f64),
        (_, new) => new,
    };
    *new.decor_mut() = old.decor().clone();
    new
}

fn prefix(decor: &Decor) -> &str {
    decor.prefix().and_then(|p| p.as_str()).unwrap_or_default()
}

/// Entries that stay keep their comments; those of entries that go move on to the next one.
fn fill(list: &mut Array, new: Vec<Value>) {
    let old: Vec<Value> = list.iter().cloned().collect();
    let have: Vec<Json> = old.iter().map(json).collect();
    let want: Vec<Json> = new.iter().map(json).collect();
    let mut from: Vec<Option<usize>> = vec![None; new.len()];
    let mut used = vec![false; old.len()];
    let mut take = |from: &mut Vec<Option<usize>>, i: usize, j: usize| {
        if from[i].is_none() && !used[j] {
            from[i] = Some(j);
            used[j] = true;
        }
    };
    for i in 0..new.len().min(old.len()) {
        if same(&want[i], &have[i]) {
            take(&mut from, i, i);
        }
    }
    for (i, want) in want.iter().enumerate() {
        for (j, have) in have.iter().enumerate() {
            if same(want, have) {
                take(&mut from, i, j);
            }
        }
    }
    if new.len() == old.len() {
        for i in 0..new.len() {
            take(&mut from, i, i);
        }
    }
    let lines = old
        .iter()
        .map(|v| prefix(v.decor()))
        .find(|p| p.contains('\n'));
    let indent = lines.map(|p| format!("\n{}", p.rsplit('\n').next().unwrap_or_default()));
    let mut lost = vec![String::new(); new.len() + 1];
    for (j, v) in old.iter().enumerate().filter(|(j, _)| !used[*j]) {
        // What stands behind the entry before it is in here too.
        let comment = prefix(v.decor()).trim_end();
        if comment.contains('#') {
            let next = from
                .iter()
                .position(|f| f.is_some_and(|f| f > j))
                .unwrap_or(new.len());
            lost[next] += comment;
        }
    }
    list.clear();
    for (i, v) in new.into_iter().enumerate() {
        let mut v = match from[i] {
            Some(j) => replaced(&old[j], v),
            None => v,
        };
        let own = prefix(v.decor()).to_owned();
        let space = match &indent {
            Some(_) if own.contains('\n') => own,
            Some(indent) => indent.clone(),
            None if i == 0 => String::new(),
            None => " ".into(),
        };
        v.decor_mut()
            .set_prefix(std::mem::take(&mut lost[i]) + &space);
        if indent.is_none() {
            v.decor_mut().set_suffix("");
        }
        list.push_formatted(v);
    }
    let rest = lost.pop().unwrap_or_default();
    if !rest.is_empty() {
        let end = list.trailing().as_str().unwrap_or_default().to_owned();
        list.set_trailing(if end.contains('\n') {
            rest + &end
        } else {
            rest + "\n"
        });
    }
}

fn insert(table: &mut InlineTable, key: &str, new: Value) {
    if let Some(old) = table.get_mut(key) {
        *old = replaced(old, new);
        return;
    }
    let last = table.iter_mut().last().map(|(_, v)| v.decor_mut());
    let end = last.map(|d| {
        let end = d
            .suffix()
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_owned();
        d.set_suffix("");
        end
    });
    table.insert(key, new);
    if let (Some(end), Some(new)) = (end, table.get_mut(key)) {
        new.decor_mut().set_suffix(end);
    }
}

/// All tables with a header, below `table` and itself.
fn tables(table: &mut Table, each: &mut dyn FnMut(&mut Table)) {
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(t) => tables(t, each),
            Item::ArrayOfTables(all) => all.iter_mut().for_each(|t| tables(t, each)),
            _ => {}
        }
    }
    each(table);
}

/// Comments with an empty line below them do not belong to what follows.
fn split(comments: &str) -> (&str, &str) {
    comments
        .rfind("\n\n")
        .filter(|at| comments[..*at].contains('#'))
        .map_or(("", comments), |at| comments.split_at(at + 1))
}

/// Comments that stood alone at the top of the file, for the first key or table that comes above them.
fn head(doc: &mut DocumentMut, key: bool) -> String {
    let root = doc.as_table_mut();
    if root.is_empty() {
        let text = doc.trailing().as_str().unwrap_or_default().to_owned();
        doc.set_trailing("");
        return if text.trim().is_empty() {
            String::new()
        } else {
            format!("{}\n\n", text.trim_end())
        };
    }
    if !key || root.iter().any(|(_, i)| i.is_value()) {
        return String::new();
    }
    let mut first = isize::MAX;
    tables(root, &mut |t| {
        first = first.min(t.position().unwrap_or(isize::MAX))
    });
    let mut text = String::new();
    tables(root, &mut |t| {
        if t.position() == Some(first) {
            let all = prefix(t.decor()).to_owned();
            let (alone, own) = split(&all);
            if alone.is_empty() && !all.starts_with('\n') {
                t.decor_mut().set_prefix(format!("\n{all}"));
            } else {
                t.decor_mut().set_prefix(own);
                text = if alone.is_empty() {
                    String::new()
                } else {
                    format!("{alone}\n")
                };
            }
        }
    });
    text
}

fn put(doc: &mut DocumentMut, above: &[Step], last: &Step, new: Item, header: bool) -> Done {
    let fresh = match (above.first(), last) {
        (None, Step::Key(k)) | (Some(Step::Key(k)), _) => !doc.contains_key(k),
        _ => false,
    };
    let key = above.is_empty() && !header;
    let mut comments = if fresh { head(doc, key) } else { String::new() };
    // A new table goes behind all others, and behind the comments at the end.
    let mut end = None;
    if fresh && !key {
        let mut most = -1;
        tables(doc.as_table_mut(), &mut |t| {
            most = most.max(t.position().unwrap_or(-1))
        });
        end = Some(most + 1);
        let rest = doc.trailing().as_str().unwrap_or_default().to_owned();
        if !rest.trim().is_empty() {
            doc.set_trailing("");
            comments = format!("{}\n\n", rest.trim_end());
        }
    }
    let as_value = |new: Item| new.into_value().map_err(|_| GONE.to_owned());
    match (walk(Node::Table(doc.as_table_mut()), above, true)?, last) {
        (Node::Table(t), Step::Key(k)) => {
            let old = t.get(k).and_then(Item::as_value).cloned();
            let new = match (old, new) {
                (Some(old), Item::Value(new)) => Item::Value(replaced(&old, new)),
                (_, new) if t.is_dotted() => Item::Value(as_value(new)?),
                (_, new) => new,
            };
            match t.get_mut(k) {
                Some(old) => *old = new,
                None => drop(t.insert(k, new)),
            }
            if fresh {
                place(t, k, above.is_empty(), &comments, end);
            }
        }
        (Node::Inline(t), Step::Key(k)) => {
            insert(t, k, as_value(new)?);
        }
        (Node::Array(a), Step::At(i)) => {
            let new = as_value(new)?;
            let old = a.get(*i).ok_or(GONE)?;
            let new = replaced(old, new);
            a.replace_formatted(*i, new);
        }
        _ => return Err(GONE.into()),
    }
    Ok(())
}

/// Puts comments above the new key, or above the header of its table, and that table where it belongs.
fn place(t: &mut Table, key: &str, root: bool, comments: &str, position: Option<isize>) {
    let own = t
        .get(key)
        .is_some_and(|i| i.is_table() || i.is_array_of_tables());
    if root && !own {
        if let Some(mut key) = t.key_mut(key).filter(|_| !comments.is_empty()) {
            key.leaf_decor_mut().set_prefix(comments);
        }
        return;
    }
    let table = if own {
        let new = t.get_mut(key).and_then(|i| match i {
            Item::ArrayOfTables(all) => all.get_mut(0),
            other => other.as_table_mut(),
        });
        let Some(new) = new else { return };
        new
    } else {
        t
    };
    if !comments.is_empty() {
        table.decor_mut().set_prefix(comments);
    }
    table.set_position(position);
}

fn add(doc: &mut DocumentMut, path: &[Step], new: &Json) -> Done {
    let (last, above) = path.split_last().ok_or(GONE)?;
    let there = walk(Node::Table(doc.as_table_mut()), path, false).is_ok();
    if there {
        return match walk(Node::Table(doc.as_table_mut()), path, false)? {
            Node::Tables(all) => {
                all.push(table(new.as_object().ok_or("not a table")?)?);
                Ok(())
            }
            Node::Array(list) => {
                let mut all: Vec<Value> = list.iter().cloned().collect();
                all.push(value(new)?);
                fill(list, all);
                Ok(())
            }
            _ => Err("not a list".into()),
        };
    }
    let plain = matches!(
        walk(Node::Table(doc.as_table_mut()), above, false),
        Ok(Node::Inline(_))
    );
    match new.as_object().filter(|_| !plain) {
        Some(map) => {
            let mut all = ArrayOfTables::new();
            all.push(table(map)?);
            put(doc, above, last, Item::ArrayOfTables(all), true)
        }
        None => put(
            doc,
            above,
            last,
            item(&Json::Array(vec![new.clone()]))?,
            false,
        ),
    }
}

/// A key with a value of its own goes with its line, comments above it stay. `None`: this is something else.
fn cut_lines(text: &str, path: &[Step]) -> Done<Option<String>> {
    let doc = Document::parse(text).map_err(|e| e.message().to_owned())?;
    let Some((Step::Key(last), above)) = path.split_last() else {
        return Ok(None);
    };
    let mut at = doc.as_table();
    let mut steps = above.iter().peekable();
    while let Some(step) = steps.next() {
        let Step::Key(k) = step else { return Ok(None) };
        at = match (at.get(k), steps.peek()) {
            (Some(Item::Table(t)), _) => t,
            (Some(Item::ArrayOfTables(all)), Some(Step::At(i))) => {
                steps.next();
                all.get(*i).ok_or(GONE)?
            }
            (None, _) => return Err(GONE.into()),
            _ => return Ok(None),
        };
    }
    let Some((key, Item::Value(value))) = at.get_key_value(last) else {
        return Ok(None);
    };
    let (Some(key), Some(value)) = (key.span(), value.span()) else {
        return Ok(None);
    };
    let start = text[..key.start].rfind('\n').map_or(0, |i| i + 1);
    let end = text[value.end..]
        .find('\n')
        .map_or(text.len(), |i| value.end + i + 1);
    Ok(Some(format!("{}{}", &text[..start], &text[end..])))
}

fn remove(doc: &mut DocumentMut, above: &[Step], last: &Step) -> Done {
    let mut gone: Vec<Table> = Vec::new();
    match (walk(Node::Table(doc.as_table_mut()), above, false)?, last) {
        (Node::Table(t), Step::Key(k)) => match t.remove(k).ok_or(GONE)? {
            Item::Table(t) => gone.push(t),
            Item::ArrayOfTables(all) => gone.extend(all),
            _ => {}
        },
        (Node::Inline(t), Step::Key(k)) => drop(t.remove(k).ok_or(GONE)?),
        (Node::Tables(all), Step::At(i)) if *i < all.len() => gone.push(all.remove(*i)),
        (Node::Array(list), Step::At(i)) if *i < list.len() => {
            let mut all: Vec<Value> = list.iter().cloned().collect();
            all.remove(*i);
            fill(list, all);
        }
        _ => return Err(GONE.into()),
    }
    for table in gone {
        let (comments, _) = split(prefix(table.decor()));
        if !comments.is_empty() {
            keep(doc, table.position().unwrap_or(isize::MAX), comments);
        }
    }
    Ok(())
}

/// Puts `comments` above the first table after `position`, or at the end.
fn keep(doc: &mut DocumentMut, position: isize, comments: &str) {
    let mut next = isize::MAX;
    tables(doc.as_table_mut(), &mut |t| {
        if let Some(p) = t.position().filter(|p| *p > position) {
            next = next.min(p);
        }
    });
    if next == isize::MAX {
        let text = format!("{comments}{}", doc.trailing().as_str().unwrap_or_default());
        return doc.set_trailing(text);
    }
    tables(doc.as_table_mut(), &mut |t| {
        if t.position() == Some(next) {
            let text = format!("{comments}{}", prefix(t.decor()));
            t.decor_mut().set_prefix(text);
        }
    });
}

fn reorder(doc: &mut DocumentMut, above: &[Step], last: &Step, to: usize) -> Done {
    let Step::At(from) = *last else {
        return Err("not in a list".into());
    };
    match walk(Node::Table(doc.as_table_mut()), above, false)? {
        Node::Array(list) if from.max(to) < list.len() => {
            let mut all: Vec<Value> = list.iter().cloned().collect();
            let one = all.remove(from);
            all.insert(to, one);
            fill(list, all);
            Ok(())
        }
        Node::Tables(list) if from.max(to) < list.len() => {
            let mut all: Vec<Table> = list.iter().cloned().collect();
            let top = prefix(all[0].decor()).to_owned();
            let (alone, own) = split(&top);
            let gap = if own.starts_with('\n') { "" } else { "\n" };
            all[0].decor_mut().set_prefix(format!("{gap}{own}"));
            let mut places: Vec<isize> = Vec::new();
            for t in &mut all {
                tables(t, &mut |t| places.extend(t.position()));
            }
            places.sort_unstable();
            let one = all.remove(from);
            all.insert(to, one);
            let first = prefix(all[0].decor()).to_owned();
            let first = if gap.is_empty() {
                &first
            } else {
                first.trim_start_matches('\n')
            };
            all[0].decor_mut().set_prefix(format!("{alone}{first}"));
            // Each entry with its own tables takes the next places.
            let mut free = places.into_iter();
            for t in &mut all {
                let mut own: Vec<isize> = Vec::new();
                tables(t, &mut |t| own.extend(t.position()));
                own.sort_unstable();
                let new: Vec<isize> = free.by_ref().take(own.len()).collect();
                tables(t, &mut |t| {
                    if let Some(i) = t.position().and_then(|p| own.binary_search(&p).ok()) {
                        t.set_position(Some(new[i]));
                    }
                });
            }
            list.clear();
            all.into_iter().for_each(|t| list.push(t));
            Ok(())
        }
        _ => Err(GONE.into()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn path(json: Json) -> Vec<Step> {
        serde_json::from_value(json).unwrap()
    }

    fn set(text: &str, at: Json, value: Json) -> String {
        apply(text, &path(at), &Change::Set(value)).unwrap()
    }

    fn remove(text: &str, at: Json) -> String {
        apply(text, &path(at), &Change::Remove).unwrap()
    }

    fn add(text: &str, at: Json, value: Json) -> String {
        apply(text, &path(at), &Change::Add(value)).unwrap()
    }

    fn go(text: &str, at: Json, to: usize) -> String {
        apply(text, &path(at), &Change::Move(to)).unwrap()
    }

    const FILE: &str = "\
# My settings
# second line

name = 'a'   # why

[look]
# gaps
gap   = 10 # px
fine = 0.5

[look.deep]
x = 1

# the first
[[rule]]
id = \"one\"
[rule.sub]
y = 1

# the second
[[rule]]
id = \"two\"

# the end
";

    #[test]
    fn a_value_changes_alone() {
        assert_eq!(
            set(FILE, json!(["look", "gap"]), json!(12)),
            FILE.replace("= 10 #", "= 12 #")
        );
        assert_eq!(
            set(FILE, json!(["name"]), json!("b")),
            FILE.replace("'a'", "\"b\"")
        );
        assert_eq!(
            set(FILE, json!(["look", "fine"]), json!(1)),
            FILE.replace("0.5", "1.0")
        );
        assert_eq!(
            set(FILE, json!(["rule", 1, "id"]), json!("x")),
            FILE.replace("two", "x")
        );
        assert_eq!(
            set(FILE, json!(["rule", 0, "sub", "y"]), json!(2)),
            FILE.replace("y = 1", "y = 2")
        );
    }

    #[test]
    fn new_keys_and_tables() {
        assert_eq!(
            set(FILE, json!(["look", "new"]), json!(true)),
            FILE.replace("0.5\n", "0.5\nnew = true\n")
        );
        assert_eq!(
            set(FILE, json!(["top"]), json!(1)),
            FILE.replace("# why\n", "# why\ntop = 1\n")
        );
        let out = set(FILE, json!(["input", "touchpad", "speed"]), json!(1.5));
        assert!(out.contains("\n[input.touchpad]\nspeed = 1.5\n"), "{out}");
        assert!(!out.contains("[input]"), "{out}");
        assert_eq!(set("", json!(["a", "b"]), json!(1)), "[a]\nb = 1\n");
        assert_eq!(
            set("", json!(["b"]), json!({"action": "x", "locked": true})),
            "b = { action = \"x\", locked = true }\n"
        );
    }

    #[test]
    fn comments_at_the_end_stay_where_they_are() {
        assert_eq!(
            set("[a]\nb = 1\n\n# end\n", json!(["c", "d"]), json!(1)),
            "[a]\nb = 1\n\n# end\n\n[c]\nd = 1\n"
        );
        assert_eq!(
            add("a = 1\n# end\n", json!(["c"]), json!({"d": 1})),
            "a = 1\n# end\n\n[[c]]\nd = 1\n"
        );
        assert_eq!(
            set("[a]\n[b]\n[a.x]\n", json!(["c", "d"]), json!(1)),
            "[a]\n[b]\n[a.x]\n\n[c]\nd = 1\n"
        );
    }

    #[test]
    fn comments_at_the_top_stay_there() {
        assert_eq!(
            set("# all\n# of it\n", json!(["b"]), json!(1)),
            "# all\n# of it\n\nb = 1\n"
        );
        assert_eq!(
            set("# all\n", json!(["a", "b"]), json!(1)),
            "# all\n\n[a]\nb = 1\n"
        );
        assert_eq!(
            set("# all\n\n# a\n[a]\nb = 1\n", json!(["c"]), json!(1)),
            "# all\n\nc = 1\n\n# a\n[a]\nb = 1\n"
        );
        assert_eq!(
            set("[a]\nb = 1\n", json!(["c"]), json!(1)),
            "c = 1\n\n[a]\nb = 1\n"
        );
        assert_eq!(
            add("# all\n", json!(["a"]), json!({"b": 1})),
            "# all\n\n[[a]]\nb = 1\n"
        );
    }

    #[test]
    fn a_removed_key_leaves_the_comments() {
        assert_eq!(
            remove(FILE, json!(["look", "gap"])),
            FILE.replace("gap   = 10 # px\n", "")
        );
        assert_eq!(remove("a = [\n  1, # x\n]\nb = 2", json!(["a"])), "b = 2");
        assert_eq!(
            remove("a = { b = 1, c = 2 }\n", json!(["a", "b"])).replace(' ', ""),
            "a={c=2}\n"
        );
        assert!(apply(FILE, &path(json!(["look", "zzz"])), &Change::Remove).is_err());
        assert!(apply(FILE, &path(json!(["zzz", "zzz"])), &Change::Remove).is_err());
    }

    #[test]
    fn entries_come_and_go() {
        let out = add(FILE, json!(["rule"]), json!({"id": "three"}));
        assert_eq!(
            out,
            FILE.replace("\"two\"\n", "\"two\"\n\n[[rule]]\nid = \"three\"\n")
        );
        assert_eq!(
            remove(FILE, json!(["rule", 1])),
            FILE.replace("\n# the second\n[[rule]]\nid = \"two\"\n", "")
        );
        let out = remove(FILE, json!(["rule", 0]));
        assert!(
            !out.contains("one") && !out.contains("y = 1") && !out.contains("the first"),
            "{out}"
        );
        assert!(
            out.contains("# the second\n[[rule]]\nid = \"two\"\n"),
            "{out}"
        );
        assert_eq!(add("", json!(["a"]), json!("x")), "a = [\"x\"]\n");
        assert_eq!(
            add("", json!(["a"]), json!({"color": 1, "name": 2})),
            "[[a]]\nname = 2\ncolor = 1\n"
        );
        assert_eq!(
            add("a = [{ b = 1 }]\n", json!(["a"]), json!({"b": 2})),
            "a = [{ b = 1 }, { b = 2 }]\n"
        );
        assert_eq!(
            add("[[p]]\nn = 1\n", json!(["p", 0, "w"]), json!({"b": 2})),
            "[[p]]\nn = 1\n\n[[p.w]]\nb = 2\n"
        );
    }

    #[test]
    fn a_comment_of_its_own_outlives_the_entry_below_it() {
        let text = "a = 1\n\n# Rules: see the docs\n\n# one\n[[r]]\nx = 1\n\n[[r]]\nx = 2\n";
        assert_eq!(
            remove(text, json!(["r", 0])),
            "a = 1\n\n# Rules: see the docs\n\n[[r]]\nx = 2\n"
        );
        assert_eq!(remove("# all\n\n[a]\nx = 1\n", json!(["a"])), "# all\n");
    }

    #[test]
    fn entries_move_with_their_tables() {
        let out = go(FILE, json!(["rule", 0]), 1);
        let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("{s}: {out}"));
        assert!(
            at("# the second") < at("\"two\"") && at("\"two\"") < at("# the first"),
            "{out}"
        );
        assert!(
            at("# the first") < at("\"one\"") && at("\"one\"") < at("[rule.sub]"),
            "{out}"
        );
        assert!(at("y = 1") < at("# the end"), "{out}");
        assert_eq!(go(&out, json!(["rule", 1]), 0), FILE);
        let two = "# all\n\n# a\n[[r]]\nx = 1\n\n# b\n[[r]]\nx = 2\n";
        assert_eq!(
            go(two, json!(["r", 1]), 0),
            "# all\n\n# b\n[[r]]\nx = 2\n\n# a\n[[r]]\nx = 1\n"
        );
        assert_eq!(
            go("[[r]]\nx = 1\n\n[[r]]\nx = 2\n", json!(["r", 1]), 0),
            "[[r]]\nx = 2\n\n[[r]]\nx = 1\n"
        );
        assert!(apply(FILE, &path(json!(["rule", 0])), &Change::Move(2)).is_err());
    }

    #[test]
    fn lists_keep_their_lines_and_comments() {
        let list = "a = [\n  \"one\", # first\n  # about two\n  \"two\",\n  \"three\",\n]\n";
        assert_eq!(
            set(list, json!(["a"]), json!(["one", "two", "three", "four"])),
            list.replace("\"three\",\n", "\"three\",\n  \"four\",\n")
        );
        assert_eq!(
            set(list, json!(["a"]), json!(["one", "2", "three"])),
            list.replace("\"two\"", "\"2\"")
        );
        let less = set(list, json!(["a"]), json!(["one", "three"]));
        assert_eq!(less, list.replace("  \"two\",\n", ""));
        assert_eq!(
            set("a = [1, 2]\n", json!(["a"]), json!([2, 1, 3])),
            "a = [2, 1, 3]\n"
        );
        assert_eq!(
            set("a = []\n", json!(["a"]), json!(["x", "y"])),
            "a = [\"x\", \"y\"]\n"
        );
        assert_eq!(set("a = [1, 2]\n", json!(["a"]), json!([])), "a = []\n");
        assert_eq!(remove("a = [1, 2]\n", json!(["a", 0])), "a = [2]\n");
        assert_eq!(go("a = [1, 2]\n", json!(["a", 0]), 1), "a = [2, 1]\n");
    }

    #[test]
    fn inline_tables_stay_inline() {
        let text = "k = { action = \"close\", locked = true } # c\n";
        assert_eq!(
            set(text, json!(["k", "locked"]), json!(false)),
            text.replace("true", "false")
        );
        assert_eq!(
            set(text, json!(["k", "deep", "x"]), json!(1)),
            text.replace("true }", "true, deep = { x = 1 } }")
        );
        assert_eq!(
            set(text, json!(["k"]), json!("close")),
            "k = \"close\" # c\n"
        );
        assert_eq!(
            set("k = \"close\" # c\n", json!(["k"]), json!({"action": "x"})),
            "k = { action = \"x\" } # c\n"
        );
    }

    #[test]
    fn dotted_keys_stay_dotted() {
        assert_eq!(
            set("a.b = 1\n", json!(["a", "c"]), json!(2)),
            "a.b = 1\na.c = 2\n"
        );
        assert_eq!(
            set("a.b = 1\n", json!(["a", "c", "d"]), json!(2)),
            "a.b = 1\na.c.d = 2\n"
        );
        assert_eq!(remove("a.b = 1\na.c = 2\n", json!(["a", "b"])), "a.c = 2\n");
    }

    #[test]
    fn a_table_of_its_own_gets_a_header() {
        let out = apply(
            "[p]\nx = 1\n",
            &path(json!(["p", "w", "mail"])),
            &Change::Table(Map::new()),
        )
        .unwrap();
        assert_eq!(out, "[p]\nx = 1\n\n[p.w.mail]\n");
        assert_eq!(
            set(&out, json!(["p", "w", "mail", "t"]), json!("a")),
            "[p]\nx = 1\n\n[p.w.mail]\nt = \"a\"\n"
        );
    }

    #[test]
    fn typed_values() {
        assert_eq!(typed("12"), Ok(json!(12)));
        assert_eq!(typed(" [1, 2] "), Ok(json!([1, 2])));
        assert_eq!(typed("{ a = 1 }"), Ok(json!({"a": 1})));
        assert_eq!(typed("left-of laptop"), Ok(json!("left-of laptop")));
        assert_eq!(typed("\"12\""), Ok(json!("12")));
        assert!(typed("[1").is_err() && typed("  ").is_err());
        assert_eq!(typed("1\ny = 2"), Ok(json!("1\ny = 2")), "one value only");
    }
}
