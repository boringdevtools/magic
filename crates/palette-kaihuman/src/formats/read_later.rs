//! Port of REF formats `read-later` (`*.readitlater.json`) and `addReadLaterEntry` of `entries`.
//! Items keep unknown keys; `parse_read_it_later` unlinks non-http(s) urls (`url: null`).

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::safe_url::to_safe_url;

/// One saved page. Field order is the order the console writes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadItem {
    #[serde(default)]
    pub id: String,
    /// A string, or `null` when the stored value is not an http(s) url.
    #[serde(default)]
    pub url: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Value>,
    #[serde(
        default,
        rename = "readMinutes",
        skip_serializing_if = "Option::is_none"
    )]
    pub read_minutes: Option<Value>,
    #[serde(default, rename = "createdAt", skip_serializing_if = "Option::is_none")]
    pub created_at: Option<Value>,
    #[serde(default, rename = "updatedAt", skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ReadItem {
    pub fn url_str(&self) -> Option<&str> {
        self.url.as_str()
    }

    pub fn is_read(&self) -> bool {
        self.status.as_deref() == Some("read")
    }

    pub fn name_str(&self) -> &str {
        self.name.as_ref().and_then(Value::as_str).unwrap_or("")
    }

    pub fn tag_list(&self) -> Vec<String> {
        match &self.tags {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ReadItLaterConfig {
    pub items: Vec<ReadItem>,
}

fn items_of(parsed: &Value) -> Vec<ReadItem> {
    parsed
        .get("items")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| serde_json::from_value::<ReadItem>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Reads a list; empty, missing or broken input is an empty list. Non-http(s) urls become `null`.
pub fn parse_read_it_later(content: Option<&str>) -> ReadItLaterConfig {
    let Some(content) = content.filter(|c| !c.trim().is_empty()) else {
        return ReadItLaterConfig::default();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(content) else {
        return ReadItLaterConfig::default();
    };
    let items = items_of(&parsed)
        .into_iter()
        .map(|mut item| {
            item.url = item
                .url
                .as_str()
                .and_then(to_safe_url)
                .map_or(Value::Null, |u| Value::String(u.as_str().to_string()));
            item
        })
        .collect();
    ReadItLaterConfig { items }
}

/// `JSON.stringify(config, null, 2)`: no trailing newline.
pub fn serialize_read_it_later(config: &ReadItLaterConfig) -> String {
    serde_json::to_string_pretty(config).unwrap_or_default()
}

fn touch(config: &ReadItLaterConfig, id: &str, status: &str, now: i64) -> ReadItLaterConfig {
    let items = config
        .items
        .iter()
        .map(|item| {
            if item.id == id {
                let mut item = item.clone();
                item.status = Some(status.to_string());
                item.updated_at = Some(now.into());
                item
            } else {
                item.clone()
            }
        })
        .collect();
    ReadItLaterConfig { items }
}

pub fn mark_as_read(config: &ReadItLaterConfig, id: &str, now: i64) -> ReadItLaterConfig {
    touch(config, id, "read", now)
}

pub fn mark_as_new(config: &ReadItLaterConfig, id: &str, now: i64) -> ReadItLaterConfig {
    touch(config, id, "new", now)
}

pub fn delete_item(config: &ReadItLaterConfig, id: &str) -> ReadItLaterConfig {
    ReadItLaterConfig {
        items: config
            .items
            .iter()
            .filter(|i| i.id != id)
            .cloned()
            .collect(),
    }
}

pub fn delete_all_read(config: &ReadItLaterConfig) -> ReadItLaterConfig {
    ReadItLaterConfig {
        items: config
            .items
            .iter()
            .filter(|i| !i.is_read())
            .cloned()
            .collect(),
    }
}

/// Every item gone, unread ones included.
pub fn delete_all(_config: &ReadItLaterConfig) -> ReadItLaterConfig {
    ReadItLaterConfig::default()
}

/// The list about to be changed: a file that is not valid JSON is an error, never "empty", and
/// urls are kept as stored.
pub fn parse_read_it_later_for_write(content: &str) -> Result<ReadItLaterConfig> {
    if content.trim().is_empty() {
        return Ok(ReadItLaterConfig::default());
    }
    let Ok(parsed) = serde_json::from_str::<Value>(content) else {
        bail!("The read-later list is not valid JSON — fix it in the console first");
    };
    Ok(ReadItLaterConfig {
        items: items_of(&parsed),
    })
}

/// Marks one item read, in the file's text.
pub fn mark_read_it_later_status(
    content: &str,
    id: &str,
    status: &str,
    now: i64,
) -> Result<String> {
    let config = parse_read_it_later_for_write(content)?;
    if !config.items.iter().any(|i| i.id == id) {
        bail!("That item is no longer on the list");
    }
    Ok(serialize_read_it_later(&touch(&config, id, status, now)))
}

/// Marks one item read, in the file's text (REF `markReadItLaterRead`).
pub fn mark_read_it_later_read(content: &str, id: &str, now: i64) -> Result<String> {
    mark_read_it_later_status(content, id, "read", now)
}

#[derive(Clone, Debug, Default)]
pub struct ReadLaterPage {
    pub url: String,
    pub title: String,
    pub summary: Option<String>,
    pub tags: Vec<String>,
    pub read_minutes: Option<u64>,
}

/// Whether `url` is on the list unread (`add` skips it then).
pub fn has_unread(config: &ReadItLaterConfig, url: &str) -> bool {
    config
        .items
        .iter()
        .any(|i| i.url_str() == Some(url) && i.status.as_deref() == Some("new"))
}

/// A page at the end of the list, unless it is already there unread (REF `addReadLaterEntry`).
pub fn add_read_later_entry(
    content: &str,
    page: &ReadLaterPage,
    id: &str,
    now: i64,
) -> Result<String> {
    let Some(url) = to_safe_url(&page.url) else {
        bail!("Only http(s) pages can be saved");
    };
    let url = url.as_str().to_string();
    let mut config = parse_read_it_later_for_write(content)?;
    if has_unread(&config, &url) {
        bail!("Already on the read-later list");
    }
    let title = page.title.trim();
    config.items.push(ReadItem {
        id: id.to_string(),
        url: Value::String(url.clone()),
        name: Some(Value::String(if title.is_empty() {
            url
        } else {
            title.to_string()
        })),
        status: Some("new".into()),
        tags: Some(Value::from(page.tags.clone())),
        summary: page
            .summary
            .clone()
            .filter(|s| !s.is_empty())
            .map(Value::String),
        read_minutes: page.read_minutes.filter(|m| *m != 0).map(Value::from),
        created_at: Some(now.into()),
        updated_at: Some(now.into()),
        extra: Map::new(),
    });
    Ok(serialize_read_it_later(&config))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> String {
        serde_json::json!({"items":[
            {"id":"a","url":"https://a.example","name":"A","status":"new","tags":[],"createdAt":1},
            {"id":"b","url":"https://b.example","name":"B","status":"read","tags":[],"createdAt":2}
        ]})
        .to_string()
    }

    fn ids(c: &ReadItLaterConfig) -> Vec<&str> {
        c.items.iter().map(|i| i.id.as_str()).collect()
    }

    fn page(url: &str, title: &str) -> ReadLaterPage {
        ReadLaterPage {
            url: url.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    #[test]
    fn deletes_the_read_items_or_every_item() {
        let c = parse_read_it_later(Some(&list()));
        assert_eq!(ids(&delete_all_read(&c)), ["a"]);
        assert!(delete_all(&c).items.is_empty());
        assert_eq!(ids(&delete_item(&c, "a")), ["b"]);
    }

    #[test]
    fn reads_an_empty_file_or_none_as_an_empty_list() {
        assert_eq!(parse_read_it_later(Some("")), ReadItLaterConfig::default());
        assert_eq!(parse_read_it_later(None), ReadItLaterConfig::default());
        assert_eq!(
            parse_read_it_later(Some("{ broken")),
            ReadItLaterConfig::default()
        );
    }

    #[test]
    fn marks_an_item_read_keeping_the_rest() {
        let next: Value =
            serde_json::from_str(&mark_read_it_later_read(&list(), "a", 99).unwrap()).unwrap();
        assert_eq!(next["items"][0]["id"], "a");
        assert_eq!(next["items"][0]["status"], "read");
        assert_eq!(next["items"][0]["updatedAt"], 99);
        assert_eq!(next["items"].as_array().unwrap().len(), 2);
        let e = mark_read_it_later_read(&list(), "gone", 1).unwrap_err();
        assert!(e.to_string().contains("no longer on the list"));
    }

    #[test]
    fn adds_a_page_once_to_a_new_file_too() {
        let out = add_read_later_entry("", &page("https://d.example", " D "), "d", 5).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            v["items"],
            serde_json::json!([{"id":"d","url":"https://d.example","name":"D","status":"new",
                "tags":[],"createdAt":5,"updatedAt":5}])
        );
        // byte layout: REF key order, two-space indent
        assert!(out.starts_with("{\n  \"items\": [\n    {\n      \"id\": \"d\",\n      \"url\""));
        let e = add_read_later_entry(&list(), &page("https://a.example", "A"), "x", 1).unwrap_err();
        assert!(e.to_string().contains("Already on the read-later list"));
        // a read copy does not block a new one
        assert!(add_read_later_entry(&list(), &page("https://b.example", "B"), "x", 1).is_ok());
    }

    #[test]
    fn never_writes_over_a_list_it_could_not_read() {
        let e =
            add_read_later_entry("{ broken", &page("https://d.example", ""), "d", 1).unwrap_err();
        assert!(e.to_string().contains("not valid JSON"));
        let e = mark_read_it_later_read("{ broken", "a", 1).unwrap_err();
        assert!(e.to_string().contains("not valid JSON"));
    }

    fn file(url: Value) -> String {
        serde_json::json!({"items":[{"id":"x","url":url,"name":"X","status":"new","tags":[],"createdAt":1}]})
            .to_string()
    }

    #[test]
    fn keeps_an_entry_with_a_javascript_link_but_unlinks_it() {
        let c = parse_read_it_later(Some(&file("javascript:alert(1)".into())));
        assert_eq!(c.items.len(), 1);
        assert_eq!(c.items[0].id, "x");
        assert_eq!(c.items[0].name_str(), "X");
        assert_eq!(c.items[0].url, Value::Null);
    }

    #[test]
    fn unlinks_a_missing_or_non_string_url_and_keeps_an_https_one() {
        let missing = r#"{"items":[{"id":"x","name":"X","status":"new","tags":[],"createdAt":1}]}"#;
        assert_eq!(parse_read_it_later(Some(missing)).items[0].url, Value::Null);
        assert_eq!(
            parse_read_it_later(Some(&file(42.into()))).items[0].url,
            Value::Null
        );
        assert_eq!(
            parse_read_it_later(Some(&file("https://ok.example/a".into()))).items[0].url_str(),
            Some("https://ok.example/a")
        );
    }

    #[test]
    fn refuses_to_save_a_non_http_page() {
        let e = add_read_later_entry("", &page("javascript:alert(1)", "x"), "i", 1).unwrap_err();
        assert!(e.to_string().contains("http(s)"));
    }

    #[test]
    fn keeps_unknown_keys_through_a_write() {
        let src = r#"{"items":[{"id":"a","url":"https://a.example","name":"A","status":"new","tags":[],"createdAt":1,"color":"red"}]}"#;
        let out = mark_read_it_later_read(src, "a", 7).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["items"][0]["color"], "red");
        assert_eq!(v["items"][0]["status"], "read");
    }
}
