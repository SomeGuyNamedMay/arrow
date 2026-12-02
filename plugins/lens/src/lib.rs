//! Code lens, as in Lapce: a zoomed-out view of a file. Its outline (the
//! declarations: functions, types, impls…) stays at full size, and every
//! other line shrinks to a sliver, so a whole file's shape fits on screen
//! and you can see where the bulk of it is. Move around as usual, then turn
//! it off to be back at full size wherever the cursor is.
//!
//! `Space l` (or `Ctrl-e`, or `:code-lens`) turns it on or off for the
//! current buffer. The
//! cursor's line is always full size, so you can see what you're on.
//!
//! Which lines are the outline:
//!
//! - with a grammar and a `queries/<language>/lens.scm` in the config
//!   directory, the first line of everything the query captures. For Rust,
//!   say:
//!
//!   ```scheme
//!   (source_file (_) @item)
//!   (declaration_list (_) @item)
//!   ```
//!
//!   keeps top-level items and what's inside `impl` and `trait` blocks;
//! - otherwise, the lines that aren't indented and aren't blank.
//!
//! It's all decorations (WIT `decorations`): one layer shrinks the lines,
//! and a second keeps the cursor's line full size (a line's biggest scale
//! wins). The host moves them with the text; on every change to a lensed
//! buffer the outline is worked out again.

use std::cell::RefCell;
use std::collections::HashMap;

wit_bindgen::generate!({
    world: "plugin",
    path: "../../wit",
});

use arrow::plugin::decorations::{self, LineStyle};
use arrow::plugin::editor as ed;
use arrow::plugin::registry as reg;
use arrow::plugin::syntax::{self, Query};
use arrow::plugin::types::EventKind;

/// The layer that shrinks everything but the outline.
const LAYER: &str = "lens";
/// The layer that keeps the cursor's line full size.
const CURSOR_LAYER: &str = "lens-cursor";
/// How big a line off the outline is drawn, in percent: a sliver, enough to
/// show that there's code there and how much.
const SLIVER: u16 = 15;
/// The query file, per language: `queries/<language>/lens.scm`.
const QUERY: &str = "lens";

thread_local! {
    /// Buffers in the lens view, by id, with the line the cursor was last
    /// drawn full size on.
    static LENSED: RefCell<HashMap<u32, Option<u32>>> = RefCell::new(HashMap::new());
}

struct Lens;

impl Guest for Lens {
    fn init() {
        reg::register_command(
            "code-lens",
            "Zoom out to the file's outline, the rest shrunk to slivers (again to zoom back in)",
            false,
        );
        for keys in ["<space>l", "<c-e>"] {
            if let Err(error) = reg::bind_key("normal", keys, "code-lens") {
                ed::message(&format!("lens: {error}"));
            }
        }
        // Edits (and switching buffers) change the outline; moving changes
        // which line is full size.
        reg::subscribe(EventKind::BufferChanged);
        reg::subscribe(EventKind::SelectionChanged);
    }

    fn run_command(name: String, _arg: Option<String>) {
        if name != "code-lens" {
            return;
        }
        let buffer = ed::get_buffer_id();
        let was_on = LENSED.with_borrow_mut(|lensed| lensed.remove(&buffer).is_some());
        if was_on {
            decorations::clear_layer(LAYER);
            decorations::clear_layer(CURSOR_LAYER);
            ed::message("code lens off");
        } else {
            LENSED.with_borrow_mut(|lensed| lensed.insert(buffer, None));
            let from = draw_outline();
            draw_cursor_line(true);
            ed::message(&format!("code lens: the outline {from}; Space l again to zoom back in"));
        }
    }

    fn on_event(event: Event) {
        if !LENSED.with_borrow(|lensed| lensed.contains_key(&ed::get_buffer_id())) {
            return;
        }
        match event {
            Event::BufferChanged => {
                draw_outline();
                draw_cursor_line(true);
            }
            Event::SelectionChanged(_) => draw_cursor_line(false),
            _ => {}
        }
    }
}

export!(Lens);

/// Shrink every line of the current buffer that isn't part of its outline.
/// Returns where the outline came from, to tell the user.
fn draw_outline() -> &'static str {
    let text = ed::slice(0, ed::len());
    // The buffer ends with a newline, which doesn't start another line.
    let lines: Vec<&str> = text.strip_suffix('\n').unwrap_or(&text).split('\n').collect();
    let (outline, from) = match query_outline(lines.len()) {
        Some(outline) => (outline, "from lens.scm"),
        None => (indentation_outline(&lines), "by indentation"),
    };
    let mut styles = Vec::new();
    let mut start = 0u32;
    for (line, keep) in lines.iter().zip(&outline) {
        if !keep {
            styles.push(LineStyle { at: start, scale: SLIVER, code_background: false, sign: None, after: None });
        }
        start += line.chars().count() as u32 + 1;
    }
    decorations::set_layer(LAYER, &[], &styles);
    from
}

/// Which lines start something the language's `lens.scm` captures. `None`
/// without a grammar, a query, or any capture: then indentation decides.
fn query_outline(line_count: usize) -> Option<Vec<bool>> {
    syntax::language()?;
    let captures = syntax::captures(&Query::File(QUERY.to_string()), 0, ed::len()).ok()?;
    if captures.is_empty() {
        return None;
    }
    let mut outline = vec![false; line_count];
    for capture in captures {
        if let Some(keep) = outline.get_mut(ed::line_index(capture.start) as usize) {
            *keep = true;
        }
    }
    Some(outline)
}

/// Lines that aren't indented and aren't blank: top-level declarations in
/// most languages.
fn indentation_outline(lines: &[&str]) -> Vec<bool> {
    lines
        .iter()
        .map(|line| !line.trim().is_empty() && !line.starts_with([' ', '\t']))
        .collect()
}

/// Keep the cursor's line full size. Moving within a line changes nothing,
/// so that's skipped unless `force`: after an edit, which can drop the old
/// style (the host drops styles on text an edit touches).
fn draw_cursor_line(force: bool) {
    let buffer = ed::get_buffer_id();
    let cursor = ed::get_selection().cursor;
    let line = ed::line_index(cursor);
    let moved = LENSED.with_borrow_mut(|lensed| {
        let last = lensed.entry(buffer).or_insert(None);
        let moved = *last != Some(line);
        *last = Some(line);
        moved
    });
    if moved || force {
        let style = LineStyle { at: ed::line_start(cursor), scale: 100, code_background: false, sign: None, after: None };
        decorations::set_layer(CURSOR_LAYER, &[], &[style]);
    }
}
