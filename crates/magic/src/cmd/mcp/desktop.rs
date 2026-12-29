//! The desktop as it is: what is on it, and what can be done with it, through `cospace ctl`.

use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Map, Value as Json, json};

/// They would let an agent run any program, answer for the user, show others more, or end the session.
const USER_ONLY: [&str; 12] = [
    "spawn",
    "scratch",
    "allow",
    "deny",
    "takeover",
    "resume",
    "private",
    "stage",
    "peek",
    "quit",
    "subscribe",
    "state",
];

fn ctl(cospace: Option<&Path>, words: &[&str]) -> Result<Json, String> {
    let program =
        cospace.ok_or("cospace is not installed here; `settings` and `run` work for magic")?;
    let out = Command::new(program)
        .args(["--json", "ctl", "--"])
        .args(words)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run cospace: {e}"))?;
    let answer: Json = serde_json::from_slice(&out.stdout).unwrap_or_default();
    if out.status.success() {
        return Ok(answer);
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let why = answer["error"]["message"]
        .as_str()
        .or(err.lines().find(|l| !l.trim().is_empty()));
    Err(why.unwrap_or("cospace gave no reason").trim().to_owned())
}

pub fn state(cospace: Option<&Path>) -> Result<Json, String> {
    let answer = ctl(cospace, &["state"])
        .map_err(|why| format!("{why} (the desktop answers only while cospace runs)"))?;
    Ok(tidy(&answer["state"]))
}

/// Without what is empty or no use to an agent. Commands of the shells can hold passwords, and what the user marked as
/// private is nobody's business.
fn tidy(state: &Json) -> Json {
    const DROP: [&str; 6] = ["pid", "shell", "label", "spot", "bar", "from"];
    match state {
        Json::Object(all) => {
            let private = all.get("private") == Some(&Json::Bool(true));
            let keep = |(k, v): (&String, &Json)| {
                let v = tidy(v);
                let empty = match &v {
                    Json::Null | Json::Bool(false) => true,
                    Json::String(s) => s.is_empty(),
                    Json::Array(a) => a.is_empty(),
                    Json::Object(o) => o.is_empty(),
                    Json::Number(_) | Json::Bool(true) => false,
                };
                (!empty && !DROP.contains(&k.as_str()) && !(private && k == "title"))
                    .then(|| (k.clone(), v))
            };
            Json::Object(all.iter().filter_map(keep).collect::<Map<_, _>>())
        }
        Json::Array(all) => all.iter().map(tidy).collect(),
        other => other.clone(),
    }
}

fn words(action: &str) -> Result<Vec<&str>, String> {
    let words: Vec<&str> = action.split_whitespace().collect();
    let first = *words.first().ok_or("an action is empty")?;
    let stage = matches!(first, "send" | "send-window" | "move") && words.last() == Some(&"stage");
    if USER_ONLY.contains(&first) || stage {
        return Err(format!("`{action}` is for the user only; nothing was done"));
    }
    Ok(words)
}

pub fn act(cospace: Option<&Path>, actions: &[String]) -> Result<Json, String> {
    if actions.is_empty() {
        return Err("give at least one action".into());
    }
    let all = actions
        .iter()
        .map(|a| words(a))
        .collect::<Result<Vec<_>, _>>()?;
    for (i, words) in all.iter().enumerate() {
        ctl(cospace, words).map_err(|why| {
            let before = if i > 0 {
                format!("; done before it: {}", actions[..i].join(", "))
            } else {
                String::new()
            };
            format!("`{}`: {why}{before}", actions[i])
        })?;
    }
    Ok(json!({ "done": actions.len(), "desktop": state(cospace)? }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_is_short_and_keeps_secrets() {
        let state = json!({
            "windows": [
                { "id": 1, "title": "a", "pid": 5, "shell": { "command": "x --password y" }, "urgent": false, "agent": null },
                { "id": 2, "title": "salary", "app_id": "calc", "private": true },
            ],
            "approvals": [], "mode": "",
        });
        let windows =
            json!([{ "id": 1, "title": "a" }, { "id": 2, "app_id": "calc", "private": true }]);
        assert_eq!(tidy(&state), json!({ "windows": windows }));
    }

    #[test]
    fn some_things_stay_with_the_user() {
        for no in [
            "spawn rm -rf x",
            "allow",
            " quit",
            "send stage",
            "send-window 7 stage",
            "scratch a b",
            "",
        ] {
            assert!(words(no).is_err(), "{no}");
        }
        assert_eq!(words("resize x -100").unwrap(), ["resize", "x", "-100"]);
    }

    #[test]
    fn nothing_is_done_if_one_is_refused() {
        // Would say that there is no cospace if it tried the first one.
        let why = act(None, &["balance".into(), "quit".into()]).unwrap_err();
        assert!(why.contains("nothing was done"), "{why}");
    }
}
