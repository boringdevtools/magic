//! `magic vv` (`vv`): terminal editor, all of it in `crates/vv`.

pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    match vv::cli::run(args.into_iter()) {
        0 => Ok(()),
        c => std::process::exit(c.into()),
    }
}
