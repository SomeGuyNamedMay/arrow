//! Push, pull and fetch, with what's happening in the status bar. Git never
//! waits for a password here (`GIT_TERMINAL_PROMPT=0`): it fails with a
//! message instead. On Windows, Git Credential Manager asks in its own window.

use crate::arrow::plugin::editor as ed;
use crate::jobs::{self, Output, Then};
use crate::{Git, update_segments};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Push,
    /// A push that also sets the upstream, after a plain one found none.
    PushNew,
    Pull,
    Fetch,
}

pub fn run(g: &mut Git, kind: Kind) {
    if let Some(doing) = g.remote {
        return ed::message(&format!("git: still {doing}"));
    }
    let branch = g.status.branch.as_ref().map(|b| b.name.clone()).unwrap_or_default();
    let (doing, args): (&'static str, Vec<&str>) = match kind {
        Kind::Push => ("pushing", vec!["push"]),
        Kind::PushNew => ("pushing", vec!["push", "--set-upstream", "origin", branch.as_str()]),
        Kind::Pull => ("pulling", vec!["pull", "--ff-only"]),
        Kind::Fetch => ("fetching", vec!["fetch", "--prune"]),
    };
    g.remote = Some(doing);
    jobs::git(g, &args, None, Then::Remote(kind));
    update_segments(g);
}

pub fn finished(g: &mut Git, kind: Kind, result: &Output) {
    g.remote = None;
    if !result.ok() {
        // A new branch has nowhere to go yet: push it to origin.
        if kind == Kind::Push && result.stderr.contains("has no upstream branch") {
            return run(g, Kind::PushNew);
        }
        ed::message(&format!("git: {}", result.error()));
    } else {
        let done = match kind {
            Kind::Push | Kind::PushNew => "pushed",
            Kind::Pull => "pulled",
            Kind::Fetch => "fetched",
        };
        ed::message(done);
        if kind == Kind::Pull {
            ed::run_command("reload-all", None);
        }
    }
    g.signs.forget_index();
    crate::status::refresh(g);
}
