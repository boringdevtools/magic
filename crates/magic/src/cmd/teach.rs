//! `magic teach` (`tch`): short tool pages for agents (auth, local values, tasks, gotchas).
//! Plan: docs/plans/teach-3-plan.md (decisions: teach-2-eval.md). `show` starts no process and
//! uses no network. Exit codes: 0 ok, 1 error, 2 usage, 3 no such doc, 4 integrity.
// Phase 0 skeleton: stubs are wired by T4; remove this allow then.
#![allow(dead_code)]

mod args;
mod doc;
mod git;
mod helpparse;
mod index;
mod market;
mod new;
mod openapi;
mod overlay;
mod paths;
mod render;
mod store;
mod trust;
mod types;

use std::fmt;

use anyhow::{Result, bail};

/// An error with its own exit code; `run` prints `teach: <msg>` and exits with `code`.
#[derive(Debug)]
pub struct Coded {
    pub code: i32,
    pub msg: String,
}

impl fmt::Display for Coded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Coded {}

pub fn coded(code: i32, msg: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(Coded {
        code,
        msg: msg.into(),
    })
}

pub fn run(args: Vec<String>) -> Result<()> {
    let res = dispatch(&args);
    if let Err(e) = &res
        && let Some(c) = e.downcast_ref::<Coded>()
    {
        if !c.msg.is_empty() {
            eprintln!("teach: {c}");
        }
        std::process::exit(c.code);
    }
    res
}

fn dispatch(_args: &[String]) -> Result<()> {
    bail!("todo")
}
