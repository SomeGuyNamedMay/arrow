//! `git status` in a menu: `<space>g` (or `:git-status`) lists the files with
//! changes, and choosing one opens it.
//!
//! This is also the example of running a program from a plugin, through the
//! host's `process` interface (see `wit/arrow.wit`):
//!
//! 1. `process::spawn` starts the program and returns an id. The plugin has to
//!    be allowed to run it; the host allows this bundled plugin `git`, and
//!    other plugins are allowed programs by the user's config plugin.
//! 2. The command returns straight away. Plugins only run when the host calls
//!    them, so the program's output comes later, as `process-output` events,
//!    sent only to the plugin that started it (no subscription needed).
//! 3. One `process-exited` event follows the last output. Here, that is when
//!    the collected output is turned into a menu.
//!
//! A longer conversation with a program, as a proof assistant needs, works the
//! same way: keep the id, `process::write` each request to its stdin, and
//! handle the replies as they arrive in `on-event`.
//!
//! It also shows the current branch in the status bar (`status::set-segment`),
//! asked of git at startup and whenever `git-status` runs. Clicking it runs
//! `git-status`. Outside a git repository there's no segment.

use std::cell::RefCell;
use std::collections::HashMap;

wit_bindgen::generate!({
    world: "plugin",
    path: "../../wit",
});

use arrow::plugin::editor as ed;
use arrow::plugin::process::{self, Command};
use arrow::plugin::registry as reg;
use arrow::plugin::status::{self, Segment, Side};
use arrow::plugin::types::{Menu, MenuItem, OutputStream, Role, StyledSpan};
use arrow::plugin::ui;

/// What a running git command has said so far, and what it was for.
struct Run {
    purpose: Purpose,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// `git status`, for the menu of changed files.
    Status,
    /// `git rev-parse`, for the branch in the status bar.
    Branch,
}

thread_local! {
    /// Runs in progress, by process id. Plugin state lasts as long as the
    /// plugin, so it's here when the program's output arrives.
    static RUNS: RefCell<HashMap<u32, Run>> = RefCell::new(HashMap::new());
}

struct Git;

impl Guest for Git {
    fn init() {
        reg::register_command(
            "git-status",
            "List files with changes (git status) and open the one chosen",
            false,
        );
        if let Err(error) = reg::bind_key("normal", "<space>g", "git-status") {
            ed::message(&format!("git: {error}"));
        }
        start(Purpose::Branch);
    }

    fn run_command(name: String, _arg: Option<String>) {
        if name == "git-status" {
            start(Purpose::Status);
            // The branch may have changed since; check it too.
            start(Purpose::Branch);
        }
    }

    fn on_event(event: Event) {
        match event {
            Event::ProcessOutput(output) => RUNS.with(|runs| {
                if let Some(run) = runs.borrow_mut().get_mut(&output.id) {
                    match output.stream {
                        OutputStream::Stdout => run.stdout.extend(output.data),
                        OutputStream::Stderr => run.stderr.extend(output.data),
                    }
                }
            }),
            Event::ProcessExited(exit) => {
                let Some(run) = RUNS.with(|runs| runs.borrow_mut().remove(&exit.id)) else {
                    return;
                };
                let stdout = String::from_utf8_lossy(&run.stdout);
                match (run.purpose, exit.code == Some(0)) {
                    (Purpose::Status, true) => show_changes(&stdout),
                    (Purpose::Status, false) => {
                        let error = String::from_utf8_lossy(&run.stderr);
                        let first = error.lines().next().unwrap_or("git status failed");
                        ed::message(&format!("git: {first}"));
                    }
                    (Purpose::Branch, true) => show_branch(stdout.trim()),
                    // Not a git repository (or no git): no branch to show.
                    (Purpose::Branch, false) => status::remove_segment("branch"),
                }
            }
            _ => {}
        }
    }
}

export!(Git);

/// Start git for `purpose`.
fn start(purpose: Purpose) {
    let args: &[&str] = match purpose {
        // `--short` paths are relative to the working directory, which is
        // where the file manager opens files from.
        Purpose::Status => &["-c", "color.status=false", "status", "--short", "--untracked-files=all"],
        Purpose::Branch => &["rev-parse", "--abbrev-ref", "HEAD"],
    };
    let command = Command {
        program: "git".to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        cwd: None,
        env: Vec::new(),
    };
    match process::spawn(&command) {
        Ok(id) => {
            let run = Run {
                purpose,
                stdout: Vec::new(),
                stderr: Vec::new(),
            };
            RUNS.with(|runs| runs.borrow_mut().insert(id, run));
            if purpose == Purpose::Status {
                ed::message("git status…");
            }
        }
        // The branch is a nicety: say nothing if git can't run.
        Err(error) if purpose == Purpose::Status => ed::message(&format!("git: {error}")),
        Err(_) => {}
    }
}

/// Show the branch in the status bar: on the left, between the mode and the
/// file name, as Powerline does.
fn show_branch(branch: &str) {
    // A detached HEAD reports "HEAD".
    let name = if branch == "HEAD" { "detached" } else { branch };
    status::set_segment(&Segment {
        id: "branch".to_string(),
        text: vec![StyledSpan {
            text: format!("⎇ {name}"),
            role: Role::Accent,
            bold: false,
            italic: false,
            monospace: true,
            strikethrough: false,
            link: None,
        }],
        side: Side::Left,
        // After the mode (100), before the file name (85).
        priority: 90,
        buffer: None,
        on_click: Some("git-status".to_string()),
    });
}

/// Open a menu of the changed files. Choosing one runs the files plugin's
/// `open-file` with its path.
fn show_changes(status: &str) {
    let items: Vec<MenuItem> = status.lines().filter_map(change).collect();
    if items.is_empty() {
        ed::message("git: nothing changed");
        return;
    }
    ed::message(&format!("git: {} changed", items.len()));
    ui::open_menu(&Menu {
        prompt: "git".to_string(),
        input: String::new(),
        items,
        on_select: "open-file".to_string(),
    });
}

/// One line of `git status --short`: two status letters, a space, the path
/// (or `old -> new` for a rename).
fn change(line: &str) -> Option<MenuItem> {
    let code = line.get(..2)?;
    let path = line.get(3..)?;
    let path = path.rsplit(" -> ").next()?.trim_matches('"');
    let detail = match code.trim() {
        "M" | "MM" | "AM" => "modified",
        "A" => "added",
        "D" => "deleted",
        "R" | "RM" => "renamed",
        "??" => "untracked",
        "UU" | "AA" | "DD" => "conflict",
        _ => "changed",
    };
    Some(MenuItem {
        label: path.to_string(),
        value: path.to_string(),
        annotation: code.trim().to_string(),
        detail: detail.to_string(),
    })
}
