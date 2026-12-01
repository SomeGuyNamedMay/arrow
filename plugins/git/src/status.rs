//! The status panel: what's staged, changed, untracked and conflicted, in a
//! key-driven list. A row's value is its section's letter and the path
//! (`U\tsrc/app.rs`), so each action knows which side of the index it's on.

use std::collections::{HashMap, HashSet};

use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::panels;
use crate::arrow::plugin::types::{
    ListAction, ListItem, ListItemKind, ListView, PanelContent, PanelSpec, Placement, Role,
};
use crate::jobs::{self, Output, Then};
use crate::{Git, update_segments};

/// The branch, from `git status --branch`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Branch {
    pub name: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
}

/// One changed file.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// 'S' staged, 'U' unstaged, 'N' untracked, 'C' conflicted.
    pub section: char,
    pub path: String,
    /// "modified", "added"…
    pub what: String,
}

#[derive(Default)]
pub struct Status {
    pub branch: Option<Branch>,
    pub entries: Vec<Entry>,
    /// The last output, to notice when nothing changed.
    raw: String,
    panel: Option<u32>,
    /// Rows showing their diff, and the diffs loaded for them.
    expanded: HashSet<String>,
    diffs: HashMap<String, String>,
    /// A discard waiting for a second `x`.
    confirm: Option<String>,
}

/// Look at the repository again (unless already looking).
pub fn refresh(g: &mut Git) {
    if g.repo == Some(false) || g.jobs.running(|t| matches!(t, Then::Status)) {
        return;
    }
    jobs::git(g, &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"], None, Then::Status);
}

pub fn parsed(g: &mut Git, result: &Output) {
    if !result.ok() {
        // Not a repository (or no git): stop asking.
        g.repo = Some(false);
        update_segments(g);
        return;
    }
    g.repo = Some(true);
    if result.stdout == g.status.raw {
        return;
    }
    g.status.raw = result.stdout.clone();
    let (branch, entries) = parse(&result.stdout);
    g.status.branch = Some(branch);
    g.status.entries = entries;
    // Something changed: staged text may have too, and old diffs are stale.
    g.status.diffs.clear();
    g.signs.forget_index();
    crate::signs::update(g);
    for value in g.status.expanded.clone() {
        load_diff(g, &value);
    }
    redraw(g);
}

/// `git status --porcelain=v2 --branch -z`.
fn parse(raw: &str) -> (Branch, Vec<Entry>) {
    let mut branch = Branch::default();
    let mut entries = Vec::new();
    let what = |code: char| match code {
        'M' => "modified",
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        'T' => "type changed",
        _ => "changed",
    };
    let mut fields = raw.split('\0');
    while let Some(field) = fields.next() {
        let mut parts = field.splitn(2, ' ');
        let (kind, rest) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        match kind {
            "#" => {
                let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
                match key {
                    "branch.head" => branch.name = value.to_string(),
                    "branch.upstream" => branch.upstream = Some(value.to_string()),
                    "branch.ab" => {
                        for count in value.split(' ') {
                            if let Some(n) = count.strip_prefix('+') {
                                branch.ahead = n.parse().unwrap_or(0);
                            } else if let Some(n) = count.strip_prefix('-') {
                                branch.behind = n.parse().unwrap_or(0);
                            }
                        }
                    }
                    _ => {}
                }
            }
            // Ordinary (1) and renamed or copied (2) entries: XY, then
            // fields, then the path (a rename's old path is the next field).
            "1" | "2" => {
                let skip = if kind == "1" { 7 } else { 8 };
                let columns: Vec<&str> = rest.splitn(skip + 1, ' ').collect();
                let xy: Vec<char> = columns.first().unwrap_or(&"..").chars().collect();
                let path = columns.get(skip).unwrap_or(&"").to_string();
                if kind == "2" {
                    fields.next();
                }
                if xy[0] != '.' {
                    entries.push(Entry { section: 'S', path: path.clone(), what: what(xy[0]).to_string() });
                }
                if xy.get(1).is_some_and(|&y| y != '.') {
                    entries.push(Entry { section: 'U', path, what: what(xy[1]).to_string() });
                }
            }
            "u" => {
                let path = rest.splitn(10, ' ').nth(9).unwrap_or_default().to_string();
                entries.push(Entry { section: 'C', path, what: "both changed".to_string() });
            }
            "?" => entries.push(Entry { section: 'N', path: rest.to_string(), what: "new".to_string() }),
            _ => {}
        }
    }
    (branch, entries)
}

pub fn open(g: &mut Git) {
    match g.status.panel {
        Some(panel) => {
            panels::focus_panel(Some(panel));
        }
        None => {
            let spec = PanelSpec {
                title: "git".to_string(),
                placement: Placement::Left,
                size: 35,
                mode: None,
            };
            let panel = panels::open_panel(&spec, &content(g));
            panels::focus_panel(Some(panel));
            g.status.panel = Some(panel);
        }
    }
    refresh(g);
}

pub fn redraw(g: &mut Git) {
    if let Some(panel) = g.status.panel
        && !panels::set_panel_content(panel, &content(g))
    {
        g.status.panel = None;
    }
}

fn content(g: &Git) -> PanelContent {
    let mut items = Vec::new();
    let row = |label: String, value: String, annotation: &str, role: Role, kind: ListItemKind| ListItem {
        label,
        value,
        annotation: annotation.to_string(),
        role,
        kind,
    };
    match (&g.status.branch, g.repo) {
        (_, Some(false)) => items.push(row("Not a git repository.".into(), String::new(), "", Role::Muted, ListItemKind::Text)),
        (Some(branch), _) => {
            let mut head = format!("Head: {}", branch.name);
            if let Some(upstream) = &branch.upstream {
                head.push_str(&format!("  →  {upstream}  ↑{} ↓{}", branch.ahead, branch.behind));
            }
            items.push(row(head, String::new(), "", Role::Heading, ListItemKind::Header));
        }
        (None, _) => items.push(row("Looking…".into(), String::new(), "", Role::Muted, ListItemKind::Text)),
    }
    let sections = [('C', "Conflicts"), ('S', "Staged"), ('U', "Unstaged"), ('N', "Untracked")];
    for (section, title) in sections {
        let entries: Vec<&Entry> = g.status.entries.iter().filter(|e| e.section == section).collect();
        if entries.is_empty() {
            continue;
        }
        items.push(row(format!("{title} ({})", entries.len()), String::new(), "", Role::Heading, ListItemKind::Header));
        for entry in entries {
            let value = format!("{section}\t{}", entry.path);
            let role = match section {
                'C' => Role::Error,
                'S' => Role::Success,
                _ => Role::Normal,
            };
            items.push(row(entry.path.clone(), value.clone(), &entry.what, role, ListItemKind::Item));
            if g.status.expanded.contains(&value) {
                match g.status.diffs.get(&value) {
                    Some(diff) => items.extend(diff_rows(diff)),
                    None => items.push(row("  loading…".into(), String::new(), "", Role::Muted, ListItemKind::Text)),
                }
            }
        }
    }
    if g.repo == Some(true) && g.status.entries.is_empty() {
        items.push(row("Nothing to commit; the working tree is clean.".into(), String::new(), "", Role::Muted, ListItemKind::Text));
    }
    let action = |key: &str, command: &str, description: &str| ListAction {
        key: key.to_string(),
        command: command.to_string(),
        description: description.to_string(),
    };
    let actions = vec![
        action("s", "git-stage", "stage"),
        action("u", "git-unstage", "unstage"),
        action("x", "git-discard", "discard"),
        action("<ret>", "git-open", "open"),
        action("=", "git-toggle-diff", "diff"),
        action("c", "git-commit", "commit"),
        action("S", "git-stage-all", "stage all"),
        action("U", "git-unstage-all", "unstage all"),
        action("P", "git-push", "push"),
        action("F", "git-pull", "pull"),
        action("f", "git-fetch", "fetch"),
        action("b", "git-branches", "branches"),
        action("l", "git-log", "log"),
        action("z", "git-stash", "stash"),
        action("Z", "git-stashes", "stashes"),
        action("r", "git-refresh", "refresh"),
    ];
    PanelContent::List(ListView { items, actions })
}

/// A diff's lines, colored, under its file's row.
pub fn diff_rows(diff: &str) -> Vec<ListItem> {
    diff.lines()
        .skip_while(|line| !line.starts_with("@@"))
        .take(400)
        .map(|line| {
            let role = match line.chars().next() {
                Some('+') => Role::Success,
                Some('-') => Role::Error,
                Some('@') => Role::Accent,
                _ => Role::Muted,
            };
            ListItem {
                label: format!("  {line}"),
                value: String::new(),
                annotation: String::new(),
                role,
                kind: ListItemKind::Text,
            }
        })
        .collect()
}

/// A row's section and path.
fn split(value: &str) -> Option<(char, &str)> {
    let (section, path) = value.split_once('\t')?;
    Some((section.chars().next()?, path))
}

pub fn stage(g: &mut Git, value: &str) {
    match split(value) {
        Some(('S', _)) => ed::message("git: already staged"),
        Some((_, path)) => jobs::git(g, &["add", "--", path], None, Then::changed(&format!("staged {path}"))),
        None => {}
    }
}

pub fn unstage(g: &mut Git, value: &str) {
    match split(value) {
        Some(('S', path)) => jobs::git(g, &["restore", "--staged", "--", path], None, Then::changed(&format!("unstaged {path}"))),
        Some(_) => ed::message("git: not staged"),
        None => {}
    }
}

/// Throw away a file's changes: `x` twice, since it can't be undone.
pub fn discard(g: &mut Git, value: &str) {
    let Some((section, path)) = split(value) else {
        return;
    };
    if g.status.confirm.as_deref() != Some(value) {
        g.status.confirm = Some(value.to_string());
        let what = if section == 'N' { "delete" } else { "throw away the changes to" };
        ed::message(&format!("x again to {what} {path}; it can't be undone"));
        return;
    }
    g.status.confirm = None;
    match section {
        'U' => jobs::git(g, &["restore", "--", path], None, Then::worktree(&format!("discarded the changes to {path}"))),
        'N' => jobs::git(g, &["clean", "-f", "--", path], None, Then::worktree(&format!("deleted {path}"))),
        'S' => ed::message("git: unstage it first (u)"),
        _ => ed::message("git: resolve the conflict instead"),
    }
}

pub fn open_file(value: &str) {
    if let Some((_, path)) = split(value) {
        ed::run_command("open-file", Some(path));
        panels::focus_panel(None);
    }
}

pub fn toggle_diff(g: &mut Git, value: &str) {
    if value.is_empty() {
        return;
    }
    if !g.status.expanded.remove(value) {
        g.status.expanded.insert(value.to_string());
        load_diff(g, value);
    }
    redraw(g);
}

fn load_diff(g: &mut Git, value: &str) {
    let Some((section, path)) = split(value) else {
        return;
    };
    let then = Then::InlineDiff(value.to_string());
    match section {
        'S' => jobs::git(g, &["diff", "--cached", "--", path], None, then),
        // An untracked file is all new.
        'N' => jobs::git(g, &["diff", "--no-index", "--", "/dev/null", path], None, then),
        _ => jobs::git(g, &["diff", "--", path], None, then),
    }
}

pub fn diff_loaded(g: &mut Git, value: String, result: &Output) {
    // `diff --no-index` exits 1 when there are differences.
    let diff = if result.stdout.is_empty() && !result.ok() { format!("  {}", result.error()) } else { result.stdout.clone() };
    g.status.diffs.insert(value, diff);
    redraw(g);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_v2_is_parsed() {
        let raw = "# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
            1 .M N... 100644 100644 100644 aaa bbb src/app.rs\0\
            1 M. N... 100644 100644 100644 aaa bbb README.md\0\
            2 R. N... 100644 100644 100644 aaa bbb R100 new name.rs\0old.rs\0\
            ? notes.md\0";
        let (branch, entries) = parse(raw);
        assert_eq!(branch, Branch { name: "main".into(), upstream: Some("origin/main".into()), ahead: 2, behind: 1 });
        let got: Vec<(char, &str, &str)> = entries.iter().map(|e| (e.section, e.path.as_str(), e.what.as_str())).collect();
        assert_eq!(got, [
            ('U', "src/app.rs", "modified"),
            ('S', "README.md", "modified"),
            ('S', "new name.rs", "renamed"),
            ('N', "notes.md", "new"),
        ]);
    }
}
