//! Whether the files of the repository would work, before they replace those of this computer; the
//! same for `magic config check`, which somebody runs who changes the repository itself.

use super::bring;
use super::files::{MAX_PICTURE, MAX_SIZE, Places, SETTINGS, Settings, picture, secret};
use crate::cmd::common::which;
use crate::cmd::teach::git::{Spec, run};
use crate::cmd::{audio, monitors, settings};
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const COSPACE: &str = "config/cospace/cospace.toml";
const FOLDER: &str = "config/cospace/";
const LIMIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// As in the repository.
    pub name: String,
    pub line: Option<u64>,
    pub what: String,
}

impl Problem {
    fn new(name: &str, line: Option<u64>, what: impl Into<String>) -> Problem {
        Problem {
            name: name.to_owned(),
            line,
            // serde lists all that it knows.
            what: match what.into() {
                w if w.contains("unknown") => {
                    w.split(", expected ").next().unwrap_or(&w).to_owned()
                }
                w => w,
            },
        }
    }

    pub fn text(&self, file: &str) -> String {
        match self.line {
            Some(line) => format!("{file}, line {line}: {}", self.what),
            None => format!("{file}: {}", self.what),
        }
    }

    /// The program here may be older than the setting.
    pub fn unknown(&self) -> bool {
        self.what.contains("unknown")
    }
}

/// The program, also where the service has a shorter PATH than the desktop.
pub fn cospace(places: &Places) -> Option<PathBuf> {
    which("cospace").or_else(|| {
        let own = places.home.join(".local/bin/cospace");
        own.is_file().then_some(own)
    })
}

fn output(program: &Path, args: &[&str]) -> Option<crate::cmd::teach::git::Output> {
    let spec = Spec {
        program: program.display().to_string(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        env: Vec::new(),
        cwd: None,
    };
    run(&spec, LIMIT).ok()
}

/// What cospace says of its config, all files together. `None`: it cannot tell.
fn ask_cospace(
    program: &Path,
    main: &Path,
    name: &dyn Fn(&Path) -> Option<String>,
) -> Option<Option<Problem>> {
    let out = output(program, &["check", main.to_str()?, "--json"])?;
    let answer: serde_json::Value = serde_json::from_str(&out.stdout).ok()?;
    if answer["ok"] == true {
        return Some(None);
    }
    let what = answer["problem"].as_str()?;
    let file = answer["file"].as_str().and_then(|f| name(Path::new(f)));
    let file = file.unwrap_or_else(|| COSPACE.into());
    Some(Some(Problem::new(&file, answer["line"].as_u64(), what)))
}

fn toml_problem(name: &str, text: &str) -> Option<Problem> {
    let e = text.parse::<toml::Table>().err()?;
    let line = e.span().map(|s| {
        let before = &text.as_bytes()[..s.start.min(text.len())];
        before.iter().filter(|b| **b == b'\n').count() as u64 + 1
    });
    Some(Problem::new(name, line, e.message()))
}

fn one(name: &str, path: &Path, places: &Places) -> Option<Problem> {
    let file = name.rsplit('/').next().unwrap_or(name);
    if file.starts_with(".zsh") || file.ends_with(".zsh") {
        let out = output(&which("zsh")?, &["-n", path.to_str()?])?;
        let said = out.stderr.lines().next().unwrap_or("not valid");
        // `/path/.zshrc:12: parse error near `fi'`
        let said = said.strip_prefix(path.to_str()?).unwrap_or(said);
        let mut parts = said.trim_start_matches(':').splitn(2, ": ");
        let (line, what) = (parts.next().and_then(|l| l.parse().ok()), parts.next());
        return (out.code != Some(0)).then(|| Problem::new(name, line, what.unwrap_or(said)));
    }
    if !name.ends_with(".toml") && !name.starts_with("state/") {
        return None;
    }
    let text = match String::from_utf8(std::fs::read(path).ok()?) {
        Ok(text) => text,
        Err(_) => return Some(Problem::new(name, None, "is no text")),
    };
    let json = |r: serde_json::Result<()>| {
        let e = r.err()?;
        Some(Problem::new(name, Some(e.line() as u64), e.to_string()))
    };
    match name {
        "state/magic/monitors.json" => return json(monitors::check(&text)),
        "state/magic/audio.json" => return json(audio::check(&text)),
        _ => {}
    }
    toml_problem(name, &text).or_else(|| {
        let all = settings::docs::file_problems(name, &text, &places.home);
        (!all.is_empty()).then(|| Problem::new(name, None, all.join("; ")))
    })
}

/// What is wrong with `names`, each of which is at `at(name)`; and whether cospace itself has looked.
fn look<'a>(
    names: impl Iterator<Item = &'a str>,
    at: &dyn Fn(&str) -> Option<PathBuf>,
    name_of: &dyn Fn(&Path) -> Option<String>,
    places: &Places,
) -> (Vec<Problem>, bool) {
    let (mut all, mut asked) = (Vec::new(), false);
    if let (Some(main), Some(program)) = (at(COSPACE).filter(|p| p.is_file()), cospace(places))
        && let Some(said) = ask_cospace(&program, &main, name_of)
    {
        asked = true;
        all.extend(said);
    }
    for name in names {
        if let Some(problem) = at(name).and_then(|path| one(name, &path, places))
            && !all.iter().any(|p: &Problem| p.name == name)
        {
            all.push(problem);
        }
    }
    (all, asked)
}

/// What speaks against writing the working tree `dir` to this computer. A file that has a problem
/// here already does not: it cannot get worse, and this may be the way out.
pub fn against(dir: &Path, tracked: &[String], places: &Places) -> Result<Vec<Problem>> {
    if let Err(e) = Settings::load(dir) {
        let text = std::fs::read_to_string(dir.join(SETTINGS)).unwrap_or_default();
        let problem = toml_problem(SETTINGS, &text);
        let what = e.root_cause().to_string();
        let what = what.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("");
        return Ok(vec![
            problem.unwrap_or_else(|| Problem::new(SETTINGS, None, what)),
        ]);
    }
    let settings = Settings::load(dir)?;
    let names = || {
        let names = tracked.iter().map(String::as_str);
        names.filter(|n| places.managed(&settings, n))
    };
    let there = |name: &str| Some(dir.join(name));
    let inside = |path: &Path| Some(path.strip_prefix(dir).ok()?.to_str()?.to_owned());
    let (mut new, _) = look(names(), &there, &inside, places);
    if new.is_empty() {
        return Ok(new);
    }
    let (old, _) = look(
        names(),
        &|n| places.to_home(n),
        &|p| places.to_repo(p),
        places,
    );
    // Those of cospace count together.
    let group = |name: &str| match name.starts_with(FOLDER) {
        true => FOLDER.to_owned(),
        false => name.to_owned(),
    };
    let known: BTreeSet<_> = old.iter().map(|p| group(&p.name)).collect();
    new.retain(|p| !known.contains(&group(&p.name)));
    Ok(new)
}

fn walk(dir: &Path, name: &str, out: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| dir.display().to_string())? {
        let entry = entry?;
        let Some(file) = entry.file_name().to_str().map(|f| format!("{name}/{f}")) else {
            continue;
        };
        if entry.file_type()?.is_dir() {
            walk(&entry.path(), &file, out)?;
        } else {
            out.push(file);
        }
    }
    Ok(())
}

pub struct Report {
    pub files: usize,
    pub problems: Vec<Problem>,
    pub cospace: bool,
}

/// Everything about a checkout of the repository, also what a sync would only leave out.
pub fn report(dir: &Path, places: &Places) -> Result<Report> {
    let mut names = Vec::new();
    for top in ["config", "home", "state"] {
        if dir.join(top).is_dir() {
            walk(&dir.join(top), top, &mut names)?;
        }
    }
    names.sort();
    let there = |name: &str| Some(dir.join(name));
    let inside = |path: &Path| Some(path.strip_prefix(dir).ok()?.to_str()?.to_owned());
    let (mut problems, asked) = look(names.iter().map(String::as_str), &there, &inside, places);
    let settings = match Settings::load(dir) {
        Ok(settings) => settings,
        Err(_) => {
            problems.extend(against(dir, &names, places)?);
            Settings::default()
        }
    };
    for name in &names {
        let mut bad = |what: String| problems.push(Problem::new(name, None, what));
        if !places.managed(&settings, name) {
            bad(format!(
                "no computer takes this: `paths` in {SETTINGS} does not have it, or it is a file that never syncs"
            ));
            continue;
        }
        let path = dir.join(name);
        let size = std::fs::metadata(&path)?.len();
        let large = size > MAX_SIZE;
        if size > MAX_PICTURE || large && !picture(&path)? {
            bad("too large: 5 MiB is the most, 50 MiB for a picture".into());
        } else if !large
            && !settings.allow.contains(&places.shown(name))
            && secret(&std::fs::read(&path)?)
        {
            bad("looks like it holds a secret: keep it in `ee`".into());
        }
    }
    for (name, written) in bring::named_in(dir, &names) {
        let shown = bring::kept_as(&name, &written, places);
        if !shown.is_some_and(|n| dir.join(n).is_file()) {
            let what = format!("the wallpaper {written} is not in the repository");
            problems.push(Problem::new(&name, None, what));
        }
    }
    Ok(Report {
        files: names.len(),
        problems,
        cospace: asked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_has_its_line() {
        let p = toml_problem("x.toml", "a = 1\nb = \n").unwrap();
        assert_eq!(p.line, Some(2));
        assert!(p.text("~/x.toml").starts_with("~/x.toml, line 2: "));
        assert_eq!(toml_problem("x.toml", "a = 1\n"), None);
    }
}
