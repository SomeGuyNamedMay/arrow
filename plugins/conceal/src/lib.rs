//! Concealing for any language, like Vim's `conceal`: text drawn as something
//! else, such as `->` as `→` or `\` as `λ`, while the file keeps the real
//! text. A symbol shows as it really is while a dot touches it, so it can be
//! edited.
//!
//! What to conceal is a tree-sitter query per language, in the config
//! directory: `queries/<language>/conceal.scm`. Each pattern says what to
//! draw with `#set!`, so only real operators are concealed, not ones inside
//! strings or comments:
//!
//! ```scheme
//! ((operator) @arrow (#eq? @arrow "->") (#set! conceal "→"))
//! ("forall" @forall (#set! conceal "∀"))
//! ```
//!
//! Optional, per pattern:
//!
//! - `(#set! reveal "dot")` (the default), `"line"` or `"never"`: when the
//!   real text shows;
//! - `(#set! pad "false")`: don't pad the replacement to the width of what it
//!   replaces (padding is on by default, so columns stay aligned).
//!
//! The plugin knows nothing about any language: the host runs the query
//! over the tree it already keeps (WIT `syntax.captures`) and this turns what
//! matched into decorations (WIT `decorations`). `:conceal-toggle` turns it
//! off and on.

use std::cell::{Cell, RefCell};

wit_bindgen::generate!({
    world: "plugin",
    path: "../../wit",
});

use arrow::plugin::decorations::{self, Decoration, Reveal};
use arrow::plugin::editor as ed;
use arrow::plugin::registry as reg;
use arrow::plugin::syntax::{self, Capture, Query};
use arrow::plugin::types::EventKind;

/// This plugin's decorations layer.
const LAYER: &str = "conceal";
/// The query file, per language: `queries/<language>/conceal.scm`.
const QUERY: &str = "conceal";

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(true) };
    /// The last error shown, so a broken query isn't reported on every key.
    static LAST_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
}

struct Conceal;

impl Guest for Conceal {
    fn init() {
        reg::register_command(
            "conceal-toggle",
            "Draw symbols as their Unicode look-alikes (from queries/<language>/conceal.scm), or stop",
            false,
        );
        // Every change of text, switching buffers included.
        reg::subscribe(EventKind::Startup);
        reg::subscribe(EventKind::BufferChanged);
    }

    fn run_command(name: String, _arg: Option<String>) {
        if name == "conceal-toggle" {
            ENABLED.set(!ENABLED.get());
            refresh();
            ed::message(if ENABLED.get() { "conceal on" } else { "conceal off" });
        }
    }

    fn on_event(event: Event) {
        if matches!(event, Event::Startup | Event::BufferChanged) {
            refresh();
        }
    }
}

export!(Conceal);

/// Conceal what the current buffer's language's query finds, or nothing.
fn refresh() {
    if !ENABLED.get() || syntax::language().is_none() {
        decorations::clear_layer(LAYER);
        return;
    }
    match syntax::captures(&Query::File(QUERY.to_string()), 0, ed::len()) {
        Ok(captures) => {
            LAST_ERROR.with_borrow_mut(|last| *last = None);
            decorations::set_layer(LAYER, &concealed(captures), &[]);
        }
        Err(error) => {
            let error = format!("conceal: {error}");
            let new = LAST_ERROR.with_borrow_mut(|last| last.replace(error.clone()).as_ref() != Some(&error));
            if new {
                ed::message(&error);
            }
        }
    }
}

/// A decoration for each capture whose pattern says what to draw. Where two
/// patterns capture the same text, the first wins.
fn concealed(captures: Vec<Capture>) -> Vec<Decoration> {
    let mut decorations: Vec<Decoration> = Vec::new();
    for capture in captures {
        let property = |key: &str| {
            capture
                .properties
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, value)| value.clone().unwrap_or_default())
        };
        let Some(replacement) = property("conceal") else {
            continue;
        };
        if decorations.iter().any(|d| d.start == capture.start && d.end == capture.end) {
            continue;
        }
        let reveal = match property("reveal").as_deref() {
            Some("never") => Reveal::Never,
            Some("line") => Reveal::CursorLine,
            _ => Reveal::Dot,
        };
        decorations.push(Decoration {
            start: capture.start,
            end: capture.end,
            role: None,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            code_background: false,
            conceal: Some(replacement),
            pad: property("pad").as_deref() != Some("false"),
            reveal,
        });
    }
    decorations
}
