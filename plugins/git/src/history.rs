//! History: the log (or one file's), branches to switch to or create, and
//! stashes. The log and stashes are key-driven lists; branches are a menu.

use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::panels;
use crate::arrow::plugin::types::{
    InputSpec, ListAction, ListItem, ListItemKind, ListView, Menu, MenuItem, PanelContent, PanelSpec, Placement, Role,
    TextBlock, TextSize, UiAction, UiEvent, Widget, WidgetKind,
};
use crate::arrow::plugin::ui;
use crate::jobs::{self, Output, Then};
use crate::{Git, ago, span};

/// The menu item that asks for a new branch's name.
const NEW_BRANCH: &str = "\u{1}new";
/// Field and record separators for git's `--format`.
const FIELD: char = '\u{1f}';
const RECORD: char = '\u{1e}';

#[derive(Default)]
pub struct History {
    log: Option<u32>,
    stashes: Option<u32>,
    /// The panel asking for a new branch's name.
    naming: Option<u32>,
}

/// The log, or (with `file`) the commits that changed a file.
pub fn log(g: &mut Git, file: Option<String>) {
    let format = format!("--format=%H{FIELD}%h{FIELD}%an{FIELD}%at{FIELD}%s{RECORD}");
    let mut args = vec!["log", "-n", "500", format.as_str()];
    if let Some(file) = &file {
        args.extend(["--follow", "--", file.as_str()]);
    }
    jobs::git(g, &args, None, Then::Log(file.clone()));
}

pub fn log_loaded(g: &mut Git, file: Option<String>, result: &Output) {
    if !result.ok() {
        return ed::message(&format!("git: {}", result.error()));
    }
    let title = match &file {
        Some(file) => format!("History of {file}"),
        None => "Log".to_string(),
    };
    let mut items = vec![header(&title)];
    for record in result.stdout.split(RECORD) {
        let fields: Vec<&str> = record.trim_start_matches('\n').split(FIELD).collect();
        let [hash, short, author, time, subject] = fields[..] else {
            continue;
        };
        items.push(ListItem {
            label: format!("{short}  {subject}"),
            value: hash.to_string(),
            annotation: format!("{author}, {}", ago(time.parse().unwrap_or(0))),
            role: Role::Normal,
            kind: ListItemKind::Item,
        });
    }
    if items.len() == 1 {
        items.push(text_row("No commits yet."));
    }
    let actions = vec![action("<ret>", "git-show", "show the commit")];
    let content = PanelContent::List(ListView { items, actions });
    show(&mut g.history.log, "log", Placement::Bottom, 45, &content);
}

/// Switch to a branch, or create one.
pub fn branches(g: &mut Git) {
    let format = format!("--format=%(refname:short){FIELD}%(HEAD){FIELD}%(upstream:short){FIELD}%(committerdate:relative)");
    jobs::git(g, &["branch", format.as_str()], None, Then::Branches);
}

pub fn branches_loaded(result: &Output) {
    if !result.ok() {
        return ed::message(&format!("git: {}", result.error()));
    }
    let mut items = vec![MenuItem {
        label: "Create a branch…".to_string(),
        value: NEW_BRANCH.to_string(),
        annotation: String::new(),
        detail: "from the current commit, and switch to it".to_string(),
    }];
    for line in result.stdout.lines() {
        let fields: Vec<&str> = line.split(FIELD).collect();
        let [name, head, upstream, when] = fields[..] else {
            continue;
        };
        let detail = if upstream.is_empty() { when.to_string() } else { format!("{when} · tracks {upstream}") };
        items.push(MenuItem {
            label: name.to_string(),
            value: name.to_string(),
            annotation: if head == "*" { "current".to_string() } else { String::new() },
            detail,
        });
    }
    ui::open_menu(&Menu {
        prompt: "branch".to_string(),
        input: String::new(),
        items,
        on_select: "git-switch".to_string(),
    });
}

pub fn switch(g: &mut Git, branch: &str) {
    if branch == NEW_BRANCH {
        return new_branch(g);
    }
    if !branch.is_empty() {
        jobs::git(g, &["switch", branch], None, Then::worktree(&format!("switched to {branch}")));
    }
}

/// Ask for a new branch's name, in a one-line box.
pub fn new_branch(g: &mut Git) {
    let content = PanelContent::Widgets(vec![
        Widget {
            id: "prompt".to_string(),
            parent: None,
            kind: WidgetKind::Text(TextBlock {
                spans: vec![span("New branch, from the current commit (Enter creates it, Esc cancels):", Role::Muted)],
                size: TextSize::Normal,
            }),
        },
        Widget {
            id: "name".to_string(),
            parent: None,
            kind: WidgetKind::Input(InputSpec { placeholder: "branch name".to_string(), value: String::new() }),
        },
    ]);
    show(&mut g.history.naming, "new branch", Placement::Bottom, 15, &content);
    if let Some(panel) = g.history.naming {
        panels::focus_input(panel, "name");
    }
}

pub fn ui_event(g: &mut Git, ui: UiEvent) {
    if Some(ui.panel) == g.history.naming {
        match ui.action {
            UiAction::Submitted(name) if !name.trim().is_empty() => {
                let name = name.trim().to_string();
                if let Some(panel) = g.history.naming.take() {
                    panels::close_panel(panel);
                }
                jobs::git(g, &["switch", "-c", &name], None, Then::changed(&format!("created and switched to {name}")));
            }
            UiAction::Closed => g.history.naming = None,
            _ => {}
        }
        return;
    }
    if let UiAction::Closed = ui.action {
        if Some(ui.panel) == g.history.log {
            g.history.log = None;
        }
        if Some(ui.panel) == g.history.stashes {
            g.history.stashes = None;
        }
    }
}

pub fn stashes(g: &mut Git) {
    let format = format!("--format=%gd{FIELD}%s{FIELD}%ct");
    jobs::git(g, &["stash", "list", format.as_str()], None, Then::Stashes);
}

pub fn stashes_loaded(g: &mut Git, result: &Output) {
    if !result.ok() {
        return ed::message(&format!("git: {}", result.error()));
    }
    let mut items = vec![header("Stashes")];
    for line in result.stdout.lines() {
        let fields: Vec<&str> = line.split(FIELD).collect();
        let [name, subject, time] = fields[..] else {
            continue;
        };
        items.push(ListItem {
            label: format!("{name}  {subject}"),
            value: name.to_string(),
            annotation: ago(time.parse().unwrap_or(0)),
            role: Role::Normal,
            kind: ListItemKind::Item,
        });
    }
    if items.len() == 1 {
        items.push(text_row("No stashes. z stashes the current changes."));
    }
    let actions = vec![
        action("a", "git-stash-apply", "apply"),
        action("p", "git-stash-pop", "pop"),
        action("d", "git-stash-drop", "drop"),
        action("z", "git-stash", "stash the changes"),
        action("<ret>", "git-show", "show"),
    ];
    let content = PanelContent::List(ListView { items, actions });
    show(&mut g.history.stashes, "stashes", Placement::Bottom, 30, &content);
}

/// Apply, pop or drop a stash, then look at the stashes again.
pub fn stash(g: &mut Git, verb: &str, name: &str) {
    if name.is_empty() {
        return;
    }
    let done = match verb {
        "apply" => format!("applied {name}"),
        "pop" => format!("popped {name}"),
        _ => format!("dropped {name}"),
    };
    jobs::git(g, &["stash", verb, name], None, Then::worktree(&done));
    stashes(g);
}

/// Open a panel in `slot`, or give the open one new content; either way it
/// gets the keys.
fn show(slot: &mut Option<u32>, title: &str, placement: Placement, size: u8, content: &PanelContent) {
    if let Some(panel) = *slot
        && panels::set_panel_content(panel, content)
    {
        panels::focus_panel(Some(panel));
        return;
    }
    let spec = PanelSpec { title: title.to_string(), placement, size, mode: None };
    let panel = panels::open_panel(&spec, content);
    panels::focus_panel(Some(panel));
    *slot = Some(panel);
}

fn header(title: &str) -> ListItem {
    ListItem { label: title.to_string(), value: String::new(), annotation: String::new(), role: Role::Heading, kind: ListItemKind::Header }
}

fn text_row(text: &str) -> ListItem {
    ListItem { label: text.to_string(), value: String::new(), annotation: String::new(), role: Role::Muted, kind: ListItemKind::Text }
}

fn action(key: &str, command: &str, description: &str) -> ListAction {
    ListAction { key: key.to_string(), command: command.to_string(), description: description.to_string() }
}
