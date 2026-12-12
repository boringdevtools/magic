//! The one integration-test binary of this crate: a module per topic.
//! Mod lines are declared up front by T4.1 (plan section 5); each task fills its own file.

mod fake_github;
mod harness;

mod gh; // T4.1
mod plugin; // T4.1

mod bookmarks; // T4.6 (bookmarks, prompts, commands, contribute)
mod braindump; // T4.10
mod files; // T4.7 (files, ideas, capture, business, actions)
mod login; // T4.9 (auth::login, cli)
mod native_host; // T4.9
mod repos; // T4.8 (repos, github, work)
mod store; // kh T0 (GitHub store)
mod usage; // T4.11
