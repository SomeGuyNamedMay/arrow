//! Git in Arrow, from the command menu (`:`; the commands aren't bound to
//! keys):
//!
//! | command | |
//! |---|---|
//! | `git-status` | the status panel: stage, unstage, discard, diff, commit, push… |
//! | `git-commit` | commit (a message box; Claude can draft the message) |
//! | `git-add` | stage the current file whole, a new (untracked) one too |
//! | `git-diff` / `git-diff-open` | the current file's diff in a buffer / from a diff line, go to the code |
//! | `git-next-hunk` / `git-previous-hunk` | next / previous change in this file (marked in the gutter) |
//! | `git-stage-hunk` / `git-reset-hunk` / `git-preview-hunk` | stage / reset / preview the change under the cursor |
//! | `git-log` / `git-file-history` | the log / this file's history |
//! | `git-branches` / `git-stashes` | branches / stashes |
//! | `git-push` / `git-pull` / `git-fetch` | push / pull / fetch |
//! | `git-blame-line` / `git-blame` | who changed this line (shown after it) / the whole file's blame |
//! | `git-keep-ours` / `git-keep-theirs` / `git-keep-both` | in a merge conflict: keep ours / theirs / both |
//!
//! Everything goes through the `git` program (the `process` interface) and
//! Arrow's UI: key-driven lists (`list-view`) for status, log, stashes and
//! blame; gutter signs and text after lines (`decorations`) for changes and
//! blame; a text area for the commit message; timers to notice commits made
//! elsewhere. The modules:
//!
//! - [`jobs`] runs git and hands each result to what was waiting for it;
//! - [`status`]: the status panel and its actions;
//! - [`signs`]: changes against the index, as gutter signs and hunks;
//! - [`diff`]: diffs and commits as buffers;
//! - [`commit`], [`history`] (log, branches, stashes), [`remote`], [`blame`],
//!   [`conflicts`].

mod blame;
mod commit;
mod conflicts;
mod diff;
mod history;
mod jobs;
mod remote;
mod signs;
mod status;

use std::cell::RefCell;

wit_bindgen::generate!({
    world: "plugin",
    path: "../../wit",
});

use arrow::plugin::editor as ed;
use arrow::plugin::registry as reg;
use arrow::plugin::status as bar;
use arrow::plugin::types::{EventKind, Role, StyledSpan};

/// How often to look for changes made outside Arrow (a commit in the
/// terminal, say).
const POLL_MS: u32 = 3000;

/// Everything the plugin keeps.
#[derive(Default)]
pub(crate) struct Git {
    pub jobs: jobs::Jobs,
    /// Whether the working directory is a repository (known after the first
    /// status).
    pub repo: Option<bool>,
    pub status: status::Status,
    pub signs: signs::Signs,
    pub commit: commit::Commit,
    pub history: history::History,
    pub blame: blame::Blame,
    /// A remote operation running: "pushing", "pulling", "fetching".
    pub remote: Option<&'static str>,
    /// The buffer last looked at, to notice switches.
    pub buffer: Option<u32>,
}

thread_local! {
    static GIT: RefCell<Git> = RefCell::new(Git::default());
}

/// The state, for one call into the plugin. Host calls made meanwhile never
/// call back in, so it's never borrowed twice.
fn with<R>(f: impl FnOnce(&mut Git) -> R) -> R {
    GIT.with_borrow_mut(f)
}

struct Plugin;

/// (command, description), for the command menu.
const COMMANDS: &[(&str, &str)] = &[
    ("git-status", "Git status: stage, unstage, discard, diff, commit"),
    ("git-commit", "Commit the staged changes"),
    ("git-add", "Stage the current file, whole (a new file too)"),
    ("git-diff", "The current file's changes, as a diff buffer"),
    ("git-diff-open", "In a diff, go to the code the cursor's line is about"),
    ("git-next-hunk", "Go to the next change in this file"),
    ("git-previous-hunk", "Go to the previous change in this file"),
    ("git-stage-hunk", "Stage the change under the cursor"),
    ("git-reset-hunk", "Undo the change under the cursor (back to what's staged)"),
    ("git-preview-hunk", "Show the change under the cursor"),
    ("git-log", "The commit log"),
    ("git-file-history", "The commits that changed this file"),
    ("git-branches", "Switch or create a branch"),
    ("git-stashes", "Stashes: apply, pop, drop, or stash the changes"),
    ("git-push", "Push the current branch"),
    ("git-pull", "Pull the current branch (fast-forward only)"),
    ("git-fetch", "Fetch from the remotes"),
    ("git-blame-line", "Show who last changed the cursor's line (again to stop)"),
    ("git-blame", "Blame the whole file, by commit"),
    ("git-keep-ours", "In a merge conflict, keep our side"),
    ("git-keep-theirs", "In a merge conflict, keep their side"),
    ("git-keep-both", "In a merge conflict, keep both sides"),
];

/// Commands the panels' keys run; not bound in the editor.
const PANEL_COMMANDS: &[(&str, &str)] = &[
    ("git-stage", "Stage a file (in the status panel)"),
    ("git-unstage", "Unstage a file (in the status panel)"),
    ("git-discard", "Throw away a file's changes (in the status panel)"),
    ("git-open", "Open a file (in the status panel)"),
    ("git-toggle-diff", "Show or hide a file's diff (in the status panel)"),
    ("git-stage-all", "Stage everything"),
    ("git-unstage-all", "Unstage everything"),
    ("git-refresh", "Look at the repository again"),
    ("git-show", "Show a commit as a diff buffer"),
    ("git-switch", "Switch to a branch"),
    ("git-new-branch", "Create a branch and switch to it"),
    ("git-stash", "Stash the changes"),
    ("git-stash-apply", "Apply a stash, keeping it"),
    ("git-stash-pop", "Apply a stash and drop it"),
    ("git-stash-drop", "Drop a stash"),
    ("git-goto-line", "Go to a line of the blamed file"),
    ("git-commit-amend", "Amend the last commit instead (again to stop)"),
    ("git-commit-draft", "Ask Claude Code to draft the commit message"),
    ("git-commit-focus", "Type the commit message"),
];

impl Guest for Plugin {
    fn init() {
        for (command, description) in COMMANDS.iter().chain(PANEL_COMMANDS) {
            reg::register_command(command, description, false);
        }
        commit::define_mode();
        for kind in [EventKind::Startup, EventKind::BufferChanged, EventKind::SelectionChanged, EventKind::CommandExecuted] {
            reg::subscribe(kind);
        }
    }

    fn run_command(name: String, arg: Option<String>) {
        with(|g| command(g, &name, arg.unwrap_or_default()));
    }

    fn on_event(event: Event) {
        with(|g| match event {
            Event::Startup => {
                status::refresh(g);
                reg::set_timer("poll", POLL_MS);
            }
            Event::BufferChanged => {
                // Wait for a pause in typing before diffing.
                reg::set_timer("signs", 150);
                if g.blame.line {
                    reg::set_timer("blame", 700);
                }
            }
            Event::SelectionChanged(_) => blame::show_line(g),
            Event::CommandExecuted(name) => {
                if name == "write" {
                    status::refresh(g);
                }
                // A command may have switched buffers.
                if g.buffer != Some(ed::get_buffer_id()) {
                    buffer_switched(g);
                }
            }
            Event::Timer(name) => match name.as_str() {
                "poll" => {
                    status::refresh(g);
                    reg::set_timer("poll", POLL_MS);
                }
                "signs" => {
                    signs::update(g);
                    conflicts::update();
                }
                "blame" => blame::refresh(g),
                _ => {}
            },
            Event::ProcessOutput(output) => g.jobs.output(output),
            Event::ProcessExited(exit) => {
                if let Some((then, result)) = g.jobs.exited(exit) {
                    finished(g, then, result);
                }
            }
            Event::Ui(ui) => {
                commit::ui_event(g, ui.clone());
                history::ui_event(g, ui);
            }
            _ => {}
        });
    }
}

export!(Plugin);

fn command(g: &mut Git, name: &str, arg: String) {
    match name {
        "git-status" => status::open(g),
        "git-stage" => status::stage(g, &arg),
        "git-unstage" => status::unstage(g, &arg),
        "git-discard" => status::discard(g, &arg),
        "git-open" => status::open_file(&arg),
        "git-toggle-diff" => status::toggle_diff(g, &arg),
        "git-stage-all" => jobs::git(g, &["add", "-A"], None, jobs::Then::changed("staged everything")),
        "git-unstage-all" => jobs::git(g, &["reset", "-q"], None, jobs::Then::changed("unstaged everything")),
        "git-refresh" => status::refresh(g),
        "git-commit" => commit::open(g),
        "git-add" => add_current_file(g),
        "git-commit-amend" => commit::toggle_amend(g),
        "git-commit-draft" => commit::draft(g),
        "git-commit-focus" => commit::focus(g),
        "git-diff" => diff::file(g),
        "git-diff-open" => diff::open_line(),
        "git-show" => diff::commit(g, &arg),
        "git-next-hunk" => signs::step(g, true),
        "git-previous-hunk" => signs::step(g, false),
        "git-stage-hunk" => signs::stage(g),
        "git-reset-hunk" => signs::reset(g),
        "git-preview-hunk" => signs::preview(g),
        "git-log" => history::log(g, None),
        "git-file-history" => match file_name() {
            Some(file) => history::log(g, Some(file)),
            None => ed::message("git: this buffer isn't a file"),
        },
        "git-branches" => history::branches(g),
        "git-switch" => history::switch(g, &arg),
        "git-new-branch" => history::new_branch(g),
        "git-stashes" => history::stashes(g),
        "git-stash" => jobs::git(g, &["stash", "push", "--include-untracked"], None, jobs::Then::worktree("stashed the changes")),
        "git-stash-apply" => history::stash(g, "apply", &arg),
        "git-stash-pop" => history::stash(g, "pop", &arg),
        "git-stash-drop" => history::stash(g, "drop", &arg),
        "git-push" => remote::run(g, remote::Kind::Push),
        "git-pull" => remote::run(g, remote::Kind::Pull),
        "git-fetch" => remote::run(g, remote::Kind::Fetch),
        "git-blame-line" => blame::toggle_line(g),
        "git-blame" => blame::panel(g),
        "git-goto-line" => blame::goto_line(&arg),
        "git-keep-ours" => conflicts::keep(conflicts::Side::Ours),
        "git-keep-theirs" => conflicts::keep(conflicts::Side::Theirs),
        "git-keep-both" => conflicts::keep(conflicts::Side::Both),
        _ => {}
    }
    update_segments(g);
}

/// Stage the current buffer's file as it is on disk, whether git tracks it
/// yet or not.
fn add_current_file(g: &mut Git) {
    let name = ed::get_buffer_name();
    if name.starts_with('*') && name.ends_with('*') {
        return ed::message(&format!("{name} isn't a file"));
    }
    // git stages what's on disk, so unsaved edits wouldn't be in it.
    let id = ed::get_buffer_id();
    if ed::list_buffers().iter().any(|b| b.id == id && b.modified) {
        return ed::message(&format!("{name} has unsaved changes: :write it first, so they're staged too"));
    }
    jobs::git(g, &["add", "--", &name], None, jobs::Then::changed(&format!("staged {name}")));
}

/// A job finished: hand its result to whatever was waiting for it.
fn finished(g: &mut Git, then: jobs::Then, result: jobs::Output) {
    use jobs::Then;
    match then {
        Then::Status => status::parsed(g, &result),
        Then::Index(path) => signs::index_loaded(g, path, &result),
        Then::InlineDiff(value) => status::diff_loaded(g, value, &result),
        Then::Changed { message, worktree } => {
            if result.ok() {
                ed::message(&message);
            } else {
                ed::message(&format!("git: {}", result.error()));
            }
            if worktree {
                // Files changed on disk: open buffers follow, unless they
                // have unsaved changes.
                ed::run_command("reload-all", None);
            }
            g.signs.forget_index();
            status::refresh(g);
        }
        Then::DiffBuffer(name) => diff::loaded(&name, &result),
        Then::Commit => commit::committed(g, &result),
        Then::StagedAllToCommit(message) => commit::staged_all(g, message, &result),
        Then::LastMessage => commit::last_message(g, &result),
        Then::DraftDiff => commit::draft_with(g, &result),
        Then::Draft => commit::drafted(g, &result),
        Then::Log(file) => history::log_loaded(g, file, &result),
        Then::Branches => history::branches_loaded(&result),
        Then::Stashes => history::stashes_loaded(g, &result),
        Then::Remote(kind) => remote::finished(g, kind, &result),
        Then::Blame(path) => blame::loaded(g, path, &result),
    }
    update_segments(g);
}

/// When the current buffer changes: its signs, conflicts and blame.
fn buffer_switched(g: &mut Git) {
    g.buffer = Some(ed::get_buffer_id());
    signs::update(g);
    conflicts::update();
    if g.blame.line {
        blame::refresh(g);
    }
}

/// The current buffer's file, if it's a file (not `*scratch*`, say).
pub(crate) fn file_name() -> Option<String> {
    let name = ed::get_buffer_name();
    let special = name.starts_with('*') && name.ends_with('*');
    (!name.is_empty() && !special).then(|| name.replace('\\', "/"))
}

/// The branch on the left of the status bar, and what a remote operation is
/// doing on the right.
pub(crate) fn update_segments(g: &Git) {
    match (&g.status.branch, g.repo) {
        (Some(branch), Some(true)) => {
            let mut text = format!("⎇ {}", branch.name);
            if branch.ahead > 0 {
                text.push_str(&format!(" ↑{}", branch.ahead));
            }
            if branch.behind > 0 {
                text.push_str(&format!(" ↓{}", branch.behind));
            }
            bar::set_segment(&bar::Segment {
                id: "branch".to_string(),
                text: vec![span(&text, Role::Accent)],
                side: bar::Side::Left,
                // After the mode (100), before the file name (85).
                priority: 90,
                buffer: None,
                on_click: Some("git-status".to_string()),
            });
        }
        _ => bar::remove_segment("branch"),
    }
    match g.remote.or(g.commit.drafting.then_some("drafting a message")) {
        Some(doing) => bar::set_segment(&bar::Segment {
            id: "busy".to_string(),
            text: vec![span(&format!("git: {doing}…"), Role::Warning)],
            side: bar::Side::Right,
            priority: 40,
            buffer: None,
            on_click: None,
        }),
        None => bar::remove_segment("busy"),
    }
}

pub(crate) fn span(text: &str, role: Role) -> StyledSpan {
    StyledSpan {
        text: text.to_string(),
        role,
        bold: false,
        italic: false,
        monospace: false,
        strikethrough: false,
        link: None,
    }
}

/// The character index each line of `text` starts at.
pub(crate) fn line_starts(text: &str) -> Vec<u32> {
    let mut starts = vec![0];
    let mut at = 0u32;
    for c in text.chars() {
        at += 1;
        if c == '\n' {
            starts.push(at);
        }
    }
    starts
}

/// Put the cursor at the start of line `line` (from 0) of the current buffer.
pub(crate) fn go_to_line(line: usize) {
    let text = ed::slice(0, ed::len());
    let starts = line_starts(&text);
    let at = starts.get(line).or(starts.last()).copied().unwrap_or(0);
    let at = at.min(ed::len().saturating_sub(1));
    ed::set_selection(arrow::plugin::types::Selection { anchor: at, cursor: at });
}

/// "3 days ago" for a Unix time.
pub(crate) fn ago(seconds: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(seconds, |d| d.as_secs() as i64);
    let delta = (now - seconds).max(0);
    let (amount, unit) = match delta {
        0..60 => return "just now".to_string(),
        60..3600 => (delta / 60, "minute"),
        3600..86_400 => (delta / 3600, "hour"),
        86_400..2_592_000 => (delta / 86_400, "day"),
        2_592_000..31_536_000 => (delta / 2_592_000, "month"),
        _ => (delta / 31_536_000, "year"),
    };
    format!("{amount} {unit}{} ago", if amount == 1 { "" } else { "s" })
}
