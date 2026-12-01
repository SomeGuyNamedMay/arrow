//! Merge conflicts in the current buffer: the `<<<<<<<`, `=======` and
//! `>>>>>>>` markers are dimmed, our side and theirs colored apart, and
//! `:git-keep-ours` / `-theirs` / `-both` keep ours, theirs or both of the conflict under
//! (or after) the cursor.

use crate::arrow::plugin::decorations::{self, Decoration, LineStyle, LineText, Reveal};
use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::types::Role;
use crate::line_starts;

const LAYER: &str = "git-conflicts";

/// One conflict, as line numbers (from 0): the markers, and between them
/// our lines and theirs (diff3's base section, if any, counts as neither).
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    pub start: usize,
    pub ours: (usize, usize),
    pub theirs: (usize, usize),
    /// The `>>>>>>>` line.
    pub end: usize,
}

#[derive(Clone, Copy)]
pub enum Side {
    Ours,
    Theirs,
    Both,
}

pub fn find(text: &str) -> Vec<Conflict> {
    let mut found = Vec::new();
    let (mut start, mut base, mut middle) = (None, None, None);
    for (n, line) in text.lines().enumerate() {
        if line.starts_with("<<<<<<<") {
            (start, base, middle) = (Some(n), None, None);
        } else if line.starts_with("|||||||") && start.is_some() {
            base = Some(n);
        } else if line.starts_with("=======") && start.is_some() {
            middle = Some(n);
        } else if line.starts_with(">>>>>>>")
            && let (Some(s), Some(m)) = (start, middle)
        {
            found.push(Conflict { start: s, ours: (s + 1, base.unwrap_or(m)), theirs: (m + 1, n), end: n });
            start = None;
        }
    }
    found
}

/// Mark the current buffer's conflicts (or clear the marks).
pub fn update() {
    let text = ed::slice(0, ed::len());
    if !text.contains("<<<<<<<") {
        decorations::clear_layer(LAYER);
        return;
    }
    let conflicts = find(&text);
    let starts = line_starts(&text);
    let at = |line: usize| starts.get(line).copied().unwrap_or(0);
    let mut decorated = Vec::new();
    let mut lines = Vec::new();
    let mut color = |from: usize, to: usize, role: Role| {
        if to > from {
            decorated.push(Decoration {
                start: at(from),
                end: at(to).saturating_sub(1).max(at(from)),
                role: Some(role),
                bold: false,
                italic: false,
                underline: false,
                strikethrough: false,
                code_background: false,
                conceal: None,
                pad: false,
                reveal: Reveal::Never,
            });
        }
    };
    for conflict in &conflicts {
        color(conflict.ours.0, conflict.ours.1, Role::Accent);
        color(conflict.theirs.0, conflict.theirs.1, Role::Link);
        for marker in [conflict.start, conflict.ours.1, conflict.end] {
            lines.push(LineStyle {
                at: at(marker),
                scale: 100,
                code_background: true,
                sign: Some(LineText { text: "!".to_string(), role: Role::Error }),
                after: (marker == conflict.start).then(|| LineText {
                    text: "conflict: :git-keep-ours · -theirs · -both".to_string(),
                    role: Role::Muted,
                }),
            });
        }
    }
    decorations::set_layer(LAYER, &decorated, &lines);
}

/// Resolve the conflict under (or else after) the cursor.
pub fn keep(side: Side) {
    let text = ed::slice(0, ed::len());
    let conflicts = find(&text);
    let line = ed::line_index(ed::get_selection().cursor) as usize;
    let Some(conflict) = conflicts.iter().find(|c| line <= c.end) else {
        return ed::message("git: no conflict here or below");
    };
    let all: Vec<&str> = text.split_inclusive('\n').collect();
    let part = |(from, to): (usize, usize)| all[from..to].concat();
    let kept = match side {
        Side::Ours => part(conflict.ours),
        Side::Theirs => part(conflict.theirs),
        Side::Both => part(conflict.ours) + &part(conflict.theirs),
    };
    let starts = line_starts(&text);
    let at = |line: usize| starts.get(line).copied().unwrap_or(ed::len());
    ed::edit(at(conflict.start), at(conflict.end + 1), &kept);
    update();
    let left = find(&ed::slice(0, ed::len())).len();
    ed::message(&match left {
        0 => "resolved; no conflicts left in this file (stage it to mark it done)".to_string(),
        n => format!("resolved; {n} left in this file"),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicts_are_found_with_their_sides() {
        let text = "a\n<<<<<<< HEAD\nours\n=======\ntheirs\nmore\n>>>>>>> other\nb\n";
        assert_eq!(find(text), [Conflict { start: 1, ours: (2, 3), theirs: (4, 6), end: 6 }]);
        let diff3 = "<<<<<<< HEAD\nx\n||||||| base\ny\n=======\nz\n>>>>>>> o\n";
        assert_eq!(find(diff3)[0].ours, (1, 2), "the base isn't ours");
    }
}
