//! Finds settings by words, and cuts what an agent reads to what it needs. Works on what `Session::all` says. Pure.

use serde_json::{Map, Value as Json, json};

use crate::cmd::settings::docs::{self, COSPACE};
use crate::cmd::settings::edit::Step;

/// So many answers to one search.
const MOST: usize = 25;
/// A longer value is only described, unless it is what was asked for.
const LONG: usize = 1500;

pub fn doc<'a>(all: &'a Json, id: &str) -> Result<&'a Json, String> {
    let docs = all["docs"].as_object();
    all["docs"].get(id).ok_or_else(|| {
        let known: Vec<&str> = docs
            .into_iter()
            .flat_map(|d| d.keys().map(String::as_str))
            .collect();
        let notice = all["notice"].as_str().unwrap_or_default();
        format!(
            "there is no doc {id:?}, only {}. {notice}",
            known.join(", ")
        )
    })
}

fn list(value: &Json) -> impl Iterator<Item = &Json> {
    value.as_array().into_iter().flatten()
}

fn text<'a>(value: &'a Json, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn at(group: &Json) -> Vec<Step> {
    text(group, "at")
        .split('.')
        .filter(|s| !s.is_empty())
        .map(|s| Step::Key(s.into()))
        .collect()
}

fn shown(path: &[Step]) -> Json {
    path.iter()
        .map(|s| match s {
            Step::At(i) => json!(i),
            Step::Key(k) => json!(k),
        })
        .collect()
}

pub fn overview(all: &Json) -> Json {
    let groups: Vec<Json> = list(&all["groups"])
        .map(|g| {
            let mut one = json!({ "doc": g["doc"], "path": shown(&at(g)), "title": g["title"] });
            if g["about"].is_string() {
                one["about"] = g["about"].clone();
            }
            one
        })
        .collect();
    let mut answer = json!({ "groups": groups });
    let wrong: Map<String, Json> = all["docs"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, d)| list(&d["problems"]).next().is_some())
        .map(|(id, d)| (id.clone(), d["problems"].clone()))
        .collect();
    if !wrong.is_empty() {
        answer["problems"] = Json::Object(wrong);
    }
    if let Some(notice) = all["notice"].as_str() {
        answer["notice"] = notice.into();
    }
    answer
}

/// One setting, or a list, table or map of them.
struct Entry<'a> {
    doc: &'a str,
    path: Vec<Step>,
    trail: String,
    /// The field, or the group if that is a list by itself.
    field: &'a Json,
}

fn whole(field: &Json) -> bool {
    matches!(text(field, "type"), "table" | "")
}

fn walk<'a>(doc: &'a str, fields: &'a Json, path: &[Step], trail: &str, out: &mut Vec<Entry<'a>>) {
    for field in list(fields) {
        let mut path = path.to_vec();
        path.push(Step::Key(text(field, "key").into()));
        let trail = format!("{trail} › {}", text(field, "title"));
        if whole(field) {
            walk(doc, &field["fields"], &path, &trail, out);
        } else {
            out.push(Entry {
                doc,
                path,
                trail,
                field,
            });
        }
    }
}

fn entries(all: &Json) -> Vec<Entry<'_>> {
    let mut out = Vec::new();
    for group in list(&all["groups"]) {
        let (doc, path, title) = (text(group, "doc"), at(group), text(group, "title"));
        if whole(group) {
            walk(doc, &group["fields"], &path, title, &mut out);
        } else {
            out.push(Entry {
                doc,
                path,
                trail: title.into(),
                field: group,
            });
        }
    }
    out
}

/// What to know about a setting, without its value.
fn describe(all: &Json, field: &Json) -> Map<String, Json> {
    let mut out = Map::new();
    for key in [
        "about", "type", "of", "unit", "min", "max", "default", "suggest", "required", "parts",
    ] {
        if let Some(value) = field.get(key).filter(|v| !v.is_null()) {
            out.insert(key.into(), value.clone());
        }
    }
    // A word instead of a list names one that is only known here.
    for key in ["options", "suggest"] {
        match &field[key] {
            Json::String(name) => {
                out.insert(key.into(), all["suggest"][name].clone());
            }
            Json::Array(_) => {
                out.insert(key.into(), field[key].clone());
            }
            _ => {}
        }
    }
    let fields: Vec<Json> = list(&field["fields"])
        .map(|f| {
            let mut one = describe(all, f);
            one.insert("key".into(), f["key"].clone());
            one.insert("title".into(), f["title"].clone());
            Json::Object(one)
        })
        .collect();
    if !fields.is_empty() {
        out.insert("fields".into(), fields.into());
    }
    if field["type"] == "keys" {
        out.insert("actions".into(), actions(all));
    }
    out
}

fn actions(all: &Json) -> Json {
    let words = |a: &Json| {
        Some(format!(
            "{}: {}",
            text(a, "action").trim(),
            a["words"].as_str()?
        ))
    };
    list(&all["actions"]).filter_map(words).collect()
}

fn full(all: &Json, entry: &Entry) -> Json {
    let doc = &all["docs"][entry.doc];
    let mut out = describe(all, entry.field);
    out.insert("doc".into(), entry.doc.into());
    out.insert("path".into(), shown(&entry.path));
    out.insert("title".into(), entry.trail.clone().into());
    let now = docs::at(&doc["value"], &entry.path).cloned();
    if let Some(now) = now {
        out.insert("now".into(), now);
        if let Some(file) = file(doc, &entry.path) {
            out.insert("file".into(), file);
        }
    }
    Json::Object(out)
}

/// The file that a value stands in.
fn file(doc: &Json, path: &[Step]) -> Option<Json> {
    (1..=path.len()).rev().find_map(|n| {
        let layer = doc["from"].get(shown(&path[..n]).to_string())?.as_u64()?;
        Some(doc["files"][layer as usize]["path"].clone())
    })
}

/// Only the size of what is long.
fn short(mut entry: Json) -> Json {
    for key in ["now", "fields", "actions"] {
        let long = entry.get(key).is_some_and(|v| v.to_string().len() > LONG);
        if long {
            let what = match &entry[key] {
                Json::Array(all) => format!("{} entries", all.len()),
                Json::Object(all) => format!(
                    "entries: {}",
                    all.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
                _ => "long".into(),
            };
            entry[key] = format!("({what}; ask for doc and path to see them)").into();
        }
    }
    entry
}

/// How well it fits: the title or path counts more than the explanation. `None`: a word is missing.
fn score(words: &[String], name: &str, rest: &str) -> Option<usize> {
    let (name, rest) = (name.to_lowercase(), rest.to_lowercase());
    words
        .iter()
        .try_fold(0, |sum, w| match (name.contains(w), rest.contains(w)) {
            (true, _) => Some(sum + 2),
            (false, true) => Some(sum + 1),
            _ => None,
        })
}

pub fn find(all: &Json, words: &str) -> Json {
    let words: Vec<String> = words
        .to_lowercase()
        .split_whitespace()
        .map(Into::into)
        .collect();
    let mut found: Vec<(usize, Json)> = Vec::new();
    for entry in entries(all) {
        let name = format!("{} {} {}", entry.trail, entry.doc, shown(&entry.path));
        let rest = format!("{} {}", entry.field["about"], entry.field["fields"]);
        if let Some(score) = score(&words, &name, &rest) {
            found.push((score, short(full(all, &entry))));
        }
    }
    for key in list(&all["keys"]) {
        let (mode, combo) = (text(key, "mode"), text(key, "combo"));
        let mut path = vec![Step::Key("keys".into())];
        path.extend((!mode.is_empty()).then(|| Step::Key(mode.into())));
        path.push(Step::Key(combo.into()));
        // The files may spell it in another way than cospace does.
        let doc = &all["docs"][COSPACE];
        let path = super::tools::spelled(COSPACE, &doc["value"], path);
        let now = docs::at(&doc["value"], &path).cloned();
        let name = format!("{combo} {} {}", text(key, "keys"), text(key, "words"));
        if let Some(score) = score(
            &words,
            &name,
            &format!("shortcut key {}", now.clone().unwrap_or_default()),
        ) {
            let mut one = json!({ "doc": COSPACE, "path": shown(&path), "title": format!("Shortcut: {}", text(key, "words")) });
            // Without a file the built-in shortcuts count, and only their words are known.
            if let Some(now) = now {
                one["now"] = now;
            }
            found.push((score, one));
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    let more = found.len().saturating_sub(MOST);
    let found: Vec<Json> = found.into_iter().take(MOST).map(|f| f.1).collect();
    let mut answer = json!({ "found": found });
    if more > 0 {
        answer["more"] = format!("{more} more; use more words").into();
    }
    if list(&answer["found"]).next().is_none() {
        answer["hint"] =
            "nothing has all these words: try one, or no arguments for the groups".into();
    }
    answer
}

/// What stands at `path`, and what can.
pub fn one(all: &Json, id: &str, path: &[Step]) -> Result<Json, String> {
    let doc = doc(all, id)?;
    let path = super::tools::spelled(id, &doc["value"], path.to_vec());
    let found = entries(all);
    let mine = found.iter().filter(|e| e.doc == id);
    let now = docs::at(&doc["value"], &path);
    // The setting itself, or the list that has it.
    if let Some(entry) = mine
        .clone()
        .filter(|e| path.starts_with(&e.path))
        .max_by_key(|e| e.path.len())
        && !path.is_empty()
    {
        let mut out = full(all, entry);
        if entry.path != path {
            out["path"] = shown(&path);
            out["of_list"] = shown(&entry.path);
            out["now"] = now.cloned().unwrap_or_default();
        }
        return Ok(out);
    }
    if mine.clone().any(|e| e.path.starts_with(&path)) {
        let below: Vec<Json> = mine
            .filter(|e| e.path.starts_with(&path))
            .map(|e| {
                let mut one = short(full(all, e));
                if let Some(map) = one.as_object_mut() {
                    map.remove("doc");
                    map.remove("file");
                }
                one
            })
            .collect();
        return Ok(
            json!({ "doc": id, "files": doc["files"], "problems": doc["problems"], "settings": below }),
        );
    }
    match now {
        Some(now) => Ok(json!({ "doc": id, "path": shown(&path), "now": now })),
        None => Err(format!(
            "{id} has no setting {}; look for it with `find`",
            shown(&path)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Json {
        json!({
            "groups": [
                { "doc": "cospace", "title": "Windows", "at": "look", "fields": [
                    { "key": "gap", "title": "Gap between windows", "type": "int", "min": 0, "default": 10 },
                    { "key": "blur", "title": "Blur", "type": "number" },
                    { "key": "sub", "title": "Sub", "type": "table", "fields": [
                        { "key": "x", "title": "Theme", "type": "choice", "options": "themes" },
                    ] },
                ] },
                { "doc": "cospace", "title": "Rules", "at": "rule", "type": "tables", "about": "For windows.", "fields": [
                    { "key": "app_id", "title": "App id", "type": "regex" },
                ] },
                { "doc": "cospace", "title": "Shortcuts", "at": "keys", "type": "keys" },
            ],
            "docs": { "cospace": {
                "value": { "look": { "gap": 4 }, "rule": [{ "app_id": "a" }], "keys": { "Super+Q": "close" } },
                "from": { "[\"look\",\"gap\"]": 1, "[\"rule\"]": 0 },
                "files": [{ "path": "~/a.toml" }, { "path": "~/b.toml" }], "problems": [],
            } },
            "keys": [{ "mode": "", "combo": "super+q", "keys": "Super+Q", "words": "Close the window" }],
            "actions": [{ "action": "close", "words": "Close the window" }],
            "suggest": { "themes": ["nord"] },
            "notice": null,
        })
    }

    #[test]
    fn words_find_settings_and_shortcuts() {
        let found = find(&all(), "GAP window");
        assert_eq!(found["found"][0]["path"], json!(["look", "gap"]));
        assert_eq!(found["found"][0]["now"], 4);
        assert_eq!(found["found"][0]["file"], "~/b.toml");
        assert_eq!(found["found"].as_array().unwrap().len(), 1);
        let found = find(&all(), "close");
        assert_eq!(found["found"][0]["path"], json!(["keys", "Super+Q"]));
        assert_eq!(found["found"][0]["now"], "close");
        assert_eq!(
            find(&all(), "theme")["found"][0]["options"],
            json!(["nord"])
        );
        assert!(find(&all(), "zzz")["hint"].is_string());
    }

    #[test]
    fn a_path_shows_one_a_list_or_all_below() {
        let path = |p: &[&str]| p.iter().map(|k| Step::Key((*k).into())).collect::<Vec<_>>();
        let one = |p: Vec<Step>| super::one(&all(), "cospace", &p);
        assert_eq!(one(path(&["look", "gap"])).unwrap()["default"], 10);
        let mut item = path(&["rule"]);
        item.push(Step::At(0));
        let item = one(item).unwrap();
        assert_eq!(
            (&item["now"], &item["of_list"]),
            (&json!({"app_id": "a"}), &json!(["rule"]))
        );
        assert_eq!(
            one(path(&["look"])).unwrap()["settings"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(
            one(Vec::new()).unwrap()["settings"]
                .as_array()
                .unwrap()
                .len(),
            5
        );
        assert!(one(path(&["nope"])).is_err());
        assert!(
            super::one(&all(), "nope", &[])
                .unwrap_err()
                .contains("only cospace")
        );
    }

    #[test]
    fn long_values_are_only_named_in_a_search() {
        let mut all = all();
        all["docs"]["cospace"]["value"]["rule"] =
            json!(vec![json!({"app_id": "a".repeat(100)}); 30]);
        let found = find(&all, "rules");
        assert!(
            found["found"][0]["now"]
                .as_str()
                .unwrap()
                .contains("30 entries")
        );
        let one = one(&all, "cospace", &[Step::Key("rule".into())]).unwrap();
        assert_eq!(one["now"].as_array().unwrap().len(), 30);
    }
}
