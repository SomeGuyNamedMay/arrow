//! Blame: who last changed each line. `:git-blame-line` shows it after the cursor's
//! line as you move (GitLens-style); `:git-blame` lists the whole file by
//! commit. Blame runs on the buffer's text (`--contents -`), unsaved changes
//! included, so lines line up while editing.

use std::collections::HashMap;

use crate::arrow::plugin::decorations::{self, LineStyle, LineText};
use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::panels;
use crate::arrow::plugin::types::{ListAction, ListItem, ListItemKind, ListView, PanelContent, PanelSpec, Placement, Role};
use crate::jobs::{self, Output, Then};
use crate::{Git, ago, file_name, go_to_line};

const LAYER: &str = "git-blame";
/// The hash git gives lines that aren't committed.
const UNCOMMITTED: &str = "0000000000000000000000000000000000000000";

/// Who last changed one line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub hash: String,
    pub author: String,
    pub time: i64,
    pub summary: String,
}

#[derive(Default)]
pub struct Blame {
    /// Showing the cursor line's blame.
    pub line: bool,
    file: Option<String>,
    lines: Vec<Line>,
    /// The whole-file list is waiting for blame to load.
    want_panel: bool,
    panel: Option<u32>,
}

pub fn toggle_line(g: &mut Git) {
    g.blame.line = !g.blame.line;
    if g.blame.line {
        refresh(g);
        ed::message("blame on: who last changed the cursor's line");
    } else {
        decorations::clear_layer(LAYER);
    }
}

pub fn panel(g: &mut Git) {
    g.blame.want_panel = true;
    refresh(g);
}

/// Blame the current buffer's text.
pub fn refresh(g: &mut Git) {
    let Some(file) = file_name().filter(|_| g.repo == Some(true)) else {
        decorations::clear_layer(LAYER);
        return;
    };
    if g.jobs.running(|t| matches!(t, Then::Blame(_))) {
        return;
    }
    let text = ed::slice(0, ed::len());
    jobs::git(g, &["blame", "--porcelain", "--contents", "-", "--", &file], Some(&text), Then::Blame(file.clone()));
}

pub fn loaded(g: &mut Git, file: String, result: &Output) {
    if !result.ok() {
        g.blame.want_panel = false;
        return ed::message(&format!("git blame: {}", result.error()));
    }
    g.blame.lines = parse(&result.stdout);
    g.blame.file = Some(file);
    show_line(g);
    if std::mem::take(&mut g.blame.want_panel) {
        show_panel(g);
    }
}

/// `git blame --porcelain`: each line's commit, with the commit's details
/// given the first time it appears.
pub fn parse(porcelain: &str) -> Vec<Line> {
    let mut commits: HashMap<String, Line> = HashMap::new();
    let mut lines = Vec::new();
    let mut current = String::new();
    for row in porcelain.lines() {
        if row.starts_with('\t') {
            lines.push(commits.get(&current).cloned().unwrap_or_default());
            continue;
        }
        let (key, value) = row.split_once(' ').unwrap_or((row, ""));
        if key.len() == 40 && key.chars().all(|c| c.is_ascii_hexdigit()) {
            current = key.to_string();
            commits.entry(current.clone()).or_insert_with(|| Line { hash: current.clone(), ..Line::default() });
            continue;
        }
        let Some(commit) = commits.get_mut(&current) else {
            continue;
        };
        match key {
            "author" => commit.author = value.to_string(),
            "author-time" => commit.time = value.parse().unwrap_or(0),
            "summary" => commit.summary = value.to_string(),
            _ => {}
        }
    }
    lines
}

/// "Mason, 3 days ago · fix scrolling", or that it's not committed.
fn describe(line: &Line) -> String {
    if line.hash == UNCOMMITTED {
        "not committed yet".to_string()
    } else {
        format!("{}, {} · {}", line.author, ago(line.time), line.summary)
    }
}

/// Show the cursor line's blame after it.
pub fn show_line(g: &mut Git) {
    if !g.blame.line {
        return;
    }
    if file_name() != g.blame.file {
        decorations::clear_layer(LAYER);
        return;
    }
    let cursor = ed::get_selection().cursor;
    let line = ed::line_index(cursor) as usize;
    let Some(blamed) = g.blame.lines.get(line) else {
        decorations::clear_layer(LAYER);
        return;
    };
    let style = LineStyle {
        at: ed::line_start(cursor),
        scale: 100,
        code_background: false,
        sign: None,
        after: Some(LineText { text: describe(blamed), role: Role::Muted }),
    };
    decorations::set_layer(LAYER, &[], &[style]);
}

/// The file's lines grouped by commit, in a list: Enter shows the commit,
/// `o` goes to the lines.
fn show_panel(g: &mut Git) {
    let title = g.blame.file.clone().unwrap_or_default();
    let mut items = vec![ListItem {
        label: format!("Blame of {title}"),
        value: String::new(),
        annotation: String::new(),
        role: Role::Heading,
        kind: ListItemKind::Header,
    }];
    let mut start = 0;
    while start < g.blame.lines.len() {
        let line = &g.blame.lines[start];
        let end = (start..g.blame.lines.len()).find(|&n| g.blame.lines[n].hash != line.hash).unwrap_or(g.blame.lines.len());
        let short: String = line.hash.chars().take(7).collect();
        let lines = if end - start == 1 { format!("line {}", start + 1) } else { format!("lines {}–{end}", start + 1) };
        items.push(ListItem {
            label: format!("{short}  {}", describe(line)),
            value: format!("{}\t{start}", line.hash),
            annotation: lines,
            role: if line.hash == UNCOMMITTED { Role::Warning } else { Role::Normal },
            kind: ListItemKind::Item,
        });
        start = end;
    }
    let action = |key: &str, command: &str, description: &str| ListAction {
        key: key.to_string(),
        command: command.to_string(),
        description: description.to_string(),
    };
    let actions = vec![action("<ret>", "git-show", "show the commit"), action("o", "git-goto-line", "go to the lines")];
    let content = PanelContent::List(ListView { items, actions });
    if let Some(panel) = g.blame.panel
        && panels::set_panel_content(panel, &content)
    {
        panels::focus_panel(Some(panel));
        return;
    }
    let spec = PanelSpec { title: "blame".to_string(), placement: Placement::Right, size: 45, mode: None };
    let panel = panels::open_panel(&spec, &content);
    panels::focus_panel(Some(panel));
    g.blame.panel = Some(panel);
}

/// From the blame list: go to a group's first line in the editor.
pub fn goto_line(value: &str) {
    if let Some(line) = value.split_once('\t').and_then(|(_, line)| line.parse::<usize>().ok()) {
        go_to_line(line);
        panels::focus_panel(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_blame_is_parsed() {
        let a = "a".repeat(40);
        let porcelain = format!(
            "{a} 1 1 2\nauthor Ada\nauthor-time 100\nsummary first\nfilename x\n\tline one\n{a} 2 2\n\tline two\n{UNCOMMITTED} 3 3 1\nauthor Not Committed Yet\nauthor-time 200\nsummary Version of x\n\tnew\n"
        );
        let lines = parse(&porcelain);
        assert_eq!(lines.len(), 3);
        assert_eq!((lines[0].author.as_str(), lines[0].summary.as_str()), ("Ada", "first"));
        assert_eq!(lines[1], lines[0], "details carry over");
        assert_eq!(describe(&lines[2]), "not committed yet");
    }
}
