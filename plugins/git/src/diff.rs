//! Diffs and commits as buffers (`*diff src/app.rs*`, `*commit 1a2b3c4*`),
//! colored with decorations, and the way back: `:git-diff-open` on a diff line
//! opens the file at the line it's about.

use crate::arrow::plugin::decorations::{self, Decoration, LineStyle, Reveal};
use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::types::Role;
use crate::jobs::{self, Output, Then};
use crate::{Git, file_name, line_starts};

const LAYER: &str = "git-diff";

/// The current file's changes since the last commit, staged or not.
pub fn file(g: &mut Git) {
    let Some(file) = file_name() else {
        return ed::message("git: this buffer isn't a file");
    };
    let name = format!("*diff {file}*");
    jobs::git(g, &["diff", "HEAD", "--", &file], None, Then::DiffBuffer(name));
}

/// A commit, with its message and changes.
pub fn commit(g: &mut Git, value: &str) {
    // Blame rows add their line after a tab.
    let hash = value.split('\t').next().unwrap_or_default();
    if hash.is_empty() {
        return;
    }
    let short: String = hash.chars().take(7).collect();
    jobs::git(g, &["show", "--stat", "--patch", hash], None, Then::DiffBuffer(format!("*commit {short}*")));
}

pub fn loaded(name: &str, result: &Output) {
    if !result.ok() {
        return ed::message(&format!("git: {}", result.error()));
    }
    let text = if result.stdout.is_empty() { "No changes.\n".to_string() } else { result.stdout.clone() };
    // Open it, or bring it up to date if it's open already.
    let id = ed::open_buffer(name, &text);
    if ed::slice(0, ed::len()) != text {
        ed::set_buffer_text(id, &text);
    }
    color(&text);
}

/// Added lines green, removed red, hunk headers and file headers marked.
fn color(text: &str) {
    let starts = line_starts(text);
    let mut decorated = Vec::new();
    let mut lines = Vec::new();
    for (n, line) in text.split('\n').enumerate() {
        let (Some(&start), Some(&next)) = (starts.get(n), starts.get(n + 1)) else {
            continue;
        };
        let (role, bold, shade) = if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") {
            (Role::Heading, true, false)
        } else if line.starts_with('+') {
            (Role::Success, false, true)
        } else if line.starts_with('-') {
            (Role::Error, false, true)
        } else if line.starts_with("@@") {
            (Role::Accent, false, false)
        } else if line.starts_with("commit ") {
            (Role::Warning, true, false)
        } else {
            continue;
        };
        decorated.push(Decoration {
            start,
            end: next - 1,
            role: Some(role),
            bold,
            italic: false,
            underline: false,
            strikethrough: false,
            code_background: false,
            conceal: None,
            pad: false,
            reveal: Reveal::Never,
        });
        if shade {
            lines.push(LineStyle { at: start, scale: 100, code_background: true, sign: None, after: None });
        }
    }
    decorations::set_layer(LAYER, &decorated, &lines);
}

/// On a line of a diff buffer, open the file it's about at that line.
pub fn open_line() {
    let text = ed::slice(0, ed::len());
    let cursor = ed::line_index(ed::get_selection().cursor) as usize;
    match place(&text, cursor) {
        Some((file, line)) => {
            ed::run_command("open-file", Some(&format!("{file}:{line}")));
        }
        None => ed::message("git: put the cursor on a line of a diff"),
    }
}

/// The file and line (from 1) that line `cursor` of a diff is about.
pub fn place(text: &str, cursor: usize) -> Option<(String, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    if cursor >= lines.len() {
        return None;
    }
    // Back to the hunk header, counting the new file's lines on the way.
    let mut counted = 0;
    let mut header = None;
    for n in (0..=cursor).rev() {
        let line = lines[n];
        if line.starts_with("@@") {
            header = Some(n);
            break;
        }
        if n < cursor && !line.starts_with('-') {
            counted += 1;
        }
    }
    let header = header?;
    // "@@ -12,3 +14,5 @@": the new side starts at 14.
    let new = lines[header].split(' ').find(|part| part.starts_with('+'))?;
    let start: usize = new.trim_start_matches('+').split(',').next()?.parse().ok()?;
    let file = lines[..header]
        .iter()
        .rev()
        .find_map(|line| line.strip_prefix("+++ b/"))?
        .to_string();
    Some((file, start + counted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_line_leads_to_its_place() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +12,4 @@ fn x\n ctx\n-old\n+new\n+more\n";
        assert_eq!(place(diff, 4), Some(("src/a.rs".to_string(), 12)), "context line");
        assert_eq!(place(diff, 6), Some(("src/a.rs".to_string(), 13)), "an added line");
        assert_eq!(place(diff, 7), Some(("src/a.rs".to_string(), 14)));
        assert_eq!(place(diff, 1), None, "before any hunk");
    }
}
