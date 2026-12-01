//! Changes in the current buffer against what's staged, as gutter signs
//! (`+` added, `~` changed, `_` removed below) and hunks to move between,
//! stage, reset or preview.
//!
//! The comparison is with the buffer's text, unsaved changes included, so
//! the signs follow typing. The staged text of each file is asked of git
//! once (`git show :path`) and kept until the repository changes.

use std::collections::HashMap;

use similar::{DiffOp, TextDiff};

use crate::arrow::plugin::decorations::{self, LineStyle, LineText};
use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::panels;
use crate::arrow::plugin::types::{ListItem, ListItemKind, ListView, PanelContent, PanelSpec, Placement, Role};
use crate::jobs::{self, Output, Then};
use crate::{Git, file_name, go_to_line, line_starts};

const LAYER: &str = "git-signs";

/// A file's staged text, as far as known.
enum Index {
    Loading,
    /// Not in the index: untracked, so no signs.
    Missing,
    Text(String),
}

/// One change: lines `old` of the staged text became lines `new` of the
/// buffer (from 0, end exclusive).
#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    pub old: (usize, usize),
    pub new: (usize, usize),
    pub removed: Vec<String>,
    pub added: Vec<String>,
}

#[derive(Default)]
pub struct Signs {
    index: HashMap<String, Index>,
    /// The current buffer's hunks, and which file they're for.
    hunks: Vec<Hunk>,
    file: Option<String>,
    preview: Option<u32>,
    /// The buffer has "\r\n" line endings where the index has "\n".
    crlf: bool,
}

impl Signs {
    /// The repository changed: staged texts may have.
    pub fn forget_index(&mut self) {
        self.index.retain(|_, index| matches!(index, Index::Loading));
    }
}

/// Diff the current buffer and show its signs.
pub fn update(g: &mut Git) {
    let file = file_name().filter(|_| g.repo == Some(true));
    let Some(file) = file else {
        clear(g);
        return;
    };
    let staged = match g.signs.index.get(&file) {
        Some(Index::Text(text)) => text.clone(),
        Some(Index::Loading) => return,
        Some(Index::Missing) => return clear(g),
        None => {
            g.signs.index.insert(file.clone(), Index::Loading);
            jobs::git(g, &["show", &format!(":{file}")], None, Then::Index(file));
            return;
        }
    };
    let text = ed::slice(0, ed::len());
    // Git on Windows usually stores "\n" and checks out "\r\n"
    // (core.autocrlf), so compare in the buffer's line endings, and stage in
    // the index's.
    g.signs.crlf = text.contains("\r\n") && !staged.contains("\r\n");
    let staged = if g.signs.crlf { staged.replace('\n', "\r\n") } else { staged };
    let hunks = hunks(&staged, &text);
    let starts = line_starts(&text);
    let mut lines = Vec::new();
    for hunk in &hunks {
        let sign = |text: &str, role: Role| Some(LineText { text: text.to_string(), role });
        let (from, to) = hunk.new;
        let (mark, role) = match (hunk.removed.is_empty(), hunk.added.is_empty()) {
            (true, _) => ("+", Role::Success),
            (false, false) => ("~", Role::Warning),
            (false, true) => ("_", Role::Error),
        };
        // A removal is marked on the line before it (or the first line).
        let marked = if from == to { from.saturating_sub(1)..from.max(1) } else { from..to };
        for line in marked {
            if let Some(&at) = starts.get(line) {
                lines.push(LineStyle { at, scale: 100, code_background: false, sign: sign(mark, role), after: None });
            }
        }
    }
    decorations::set_layer(LAYER, &[], &lines);
    g.signs.hunks = hunks;
    g.signs.file = Some(file);
}

fn clear(g: &mut Git) {
    decorations::clear_layer(LAYER);
    g.signs.hunks.clear();
    g.signs.file = None;
}

pub fn index_loaded(g: &mut Git, file: String, result: &Output) {
    let index = if result.ok() { Index::Text(result.stdout.clone()) } else { Index::Missing };
    g.signs.index.insert(file, index);
    update(g);
}

/// The changes from `old` to `new`, line by line.
pub fn hunks(old: &str, new: &str) -> Vec<Hunk> {
    let diff = TextDiff::from_lines(old, new);
    let old_lines: Vec<&str> = diff.old_slices().to_vec();
    let new_lines: Vec<&str> = diff.new_slices().to_vec();
    let mut hunks: Vec<Hunk> = Vec::new();
    for op in diff.ops() {
        let (old, new) = match *op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete { old_index, old_len, new_index } => ((old_index, old_index + old_len), (new_index, new_index)),
            DiffOp::Insert { old_index, new_index, new_len } => ((old_index, old_index), (new_index, new_index + new_len)),
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                ((old_index, old_index + old_len), (new_index, new_index + new_len))
            }
        };
        // Neighbouring operations (a delete next to an insert) are one hunk.
        if let Some(last) = hunks.last_mut()
            && last.old.1 == old.0
            && last.new.1 == new.0
        {
            last.old.1 = old.1;
            last.new.1 = new.1;
        } else {
            hunks.push(Hunk { old, new, removed: Vec::new(), added: Vec::new() });
        }
    }
    for hunk in &mut hunks {
        hunk.removed = old_lines[hunk.old.0..hunk.old.1].iter().map(|l| l.to_string()).collect();
        hunk.added = new_lines[hunk.new.0..hunk.new.1].iter().map(|l| l.to_string()).collect();
    }
    hunks
}

/// The cursor's line, from 0.
fn cursor_line() -> usize {
    let selection = ed::get_selection();
    ed::line_index(selection.cursor) as usize
}

/// The hunk under the cursor (a removal counts on the line before it).
fn current(g: &Git) -> Option<Hunk> {
    let line = cursor_line();
    g.signs
        .hunks
        .iter()
        .find(|h| (h.new.0..h.new.1.max(h.new.0 + 1)).contains(&line) || (h.new.0 == h.new.1 && h.new.0 == line + 1))
        .cloned()
}

/// Go to the next (or previous) hunk, round the end of the file.
pub fn step(g: &mut Git, forward: bool) {
    update(g);
    let line = cursor_line();
    let starts: Vec<usize> = g.signs.hunks.iter().map(|h| h.new.0.min(ed::line_index(ed::len().saturating_sub(1)) as usize)).collect();
    let target = if forward {
        starts.iter().find(|&&s| s > line).or(starts.first())
    } else {
        starts.iter().rev().find(|&&s| s < line).or(starts.last())
    };
    match target {
        Some(&line) => {
            go_to_line(line);
            let n = starts.iter().position(|&s| s == line).unwrap_or(0) + 1;
            ed::message(&format!("change {n} of {}", starts.len()));
        }
        None => ed::message("git: no changes in this file"),
    }
}

/// Stage just the hunk under the cursor: a patch of it, applied to the index.
pub fn stage(g: &mut Git) {
    update(g);
    let (Some(hunk), Some(file)) = (current(g), g.signs.file.clone()) else {
        return ed::message("git: no change under the cursor");
    };
    let mut patch = patch(&file, &hunk);
    if g.signs.crlf {
        patch = patch.replace("\r\n", "\n");
    }
    jobs::git(g, &["apply", "--cached", "--unidiff-zero", "-"], Some(&patch), Then::changed("staged the change"));
}

/// A patch for one hunk with no context, against the index alone.
pub fn patch(file: &str, hunk: &Hunk) -> String {
    let (old_len, new_len) = (hunk.old.1 - hunk.old.0, hunk.new.1 - hunk.new.0);
    // An empty range names the line before it; others their first line.
    let old_start = if old_len == 0 { hunk.old.0 } else { hunk.old.0 + 1 };
    let new_start = if new_len == 0 { hunk.old.0 } else { hunk.old.0 + 1 };
    let mut patch = format!("--- a/{file}\n+++ b/{file}\n@@ -{old_start},{old_len} +{new_start},{new_len} @@\n");
    for line in &hunk.removed {
        patch.push('-');
        patch.push_str(line);
    }
    for line in &hunk.added {
        patch.push('+');
        patch.push_str(line);
    }
    if !patch.ends_with('\n') {
        patch.push_str("\n\\ No newline at end of file\n");
    }
    patch
}

/// Put the hunk under the cursor back as it's staged.
pub fn reset(g: &mut Git) {
    update(g);
    let Some(hunk) = current(g) else {
        return ed::message("git: no change under the cursor");
    };
    let text = ed::slice(0, ed::len());
    let starts = line_starts(&text);
    let at = |line: usize| starts.get(line).copied().unwrap_or(ed::len());
    ed::edit(at(hunk.new.0), at(hunk.new.1), &hunk.removed.concat());
    update(g);
    ed::message("reset the change");
}

/// Show the hunk under the cursor in a small panel (q closes it).
pub fn preview(g: &mut Git) {
    update(g);
    let Some(hunk) = current(g) else {
        return ed::message("git: no change under the cursor");
    };
    let row = |line: &str, mark: char, role: Role| ListItem {
        label: format!("{mark} {}", line.trim_end_matches(['\n', '\r'])),
        value: String::new(),
        annotation: String::new(),
        role,
        kind: ListItemKind::Text,
    };
    let mut items: Vec<ListItem> = hunk.removed.iter().map(|l| row(l, '-', Role::Error)).collect();
    items.extend(hunk.added.iter().map(|l| row(l, '+', Role::Success)));
    let content = PanelContent::List(ListView { items, actions: Vec::new() });
    if let Some(panel) = g.signs.preview
        && panels::set_panel_content(panel, &content)
    {
        return;
    }
    let spec = PanelSpec { title: "change".to_string(), placement: Placement::Bottom, size: 25, mode: None };
    g.signs.preview = Some(panels::open_panel(&spec, &content));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunks_and_their_patches() {
        let old = "a\nb\nc\nd\n";
        let new = "a\nB\nc\nd\ne\n";
        let found = hunks(old, new);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].old, found[0].new), ((1, 2), (1, 2)));
        assert_eq!(found[0].removed, ["b\n"]);
        assert_eq!(found[0].added, ["B\n"]);
        assert_eq!((found[1].old, found[1].new), ((4, 4), (4, 5)));
        assert_eq!(patch("f", &found[0]), "--- a/f\n+++ b/f\n@@ -2,1 +2,1 @@\n-b\n+B\n");
        assert_eq!(patch("f", &found[1]), "--- a/f\n+++ b/f\n@@ -4,0 +5,1 @@\n+e\n");
    }
}
