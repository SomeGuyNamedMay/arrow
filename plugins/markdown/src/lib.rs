//! Markdown previews, two ways:
//!
//! - **Inline** (on by default, `<space>M` or `:markdown-inline` toggles it):
//!   `.md` buffers are drawn styled in place, with their markup hidden except
//!   on the cursor's line. See [`inline`], the example user of the host's
//!   `decorations` interface.
//! - **In a panel**: `<space>m` (or `:markdown-preview`) opens a panel
//!   beside the editor showing the current buffer rendered, and keeps it up
//!   to date as you type and as you switch buffers. `<space>m` again, or `q`
//!   in the panel, closes it. Clicking a link to another file opens that file.
//!
//! The panel is the example of a plugin with UI of its own.
//! This is also the example of a plugin with UI of its own, through the
//! host's `panels` interface (see `wit/panels.wit`):
//!
//! 1. `panels::open-panel` opens the panel, with a spec (title, where it goes,
//!    how big) and its content: here, widgets. The host draws it, scrolls it
//!    (j/k, PageUp/PageDown, g/G when it has the keys; Ctrl-w moves them
//!    there) and closes it on `q`.
//! 2. Widgets are a flat list, each naming its parent column or row, because
//!    WIT can't describe a tree directly. [`render`] turns Markdown into one.
//! 3. `panels::set-panel-content` replaces the content. Here that happens on
//!    every `buffer-changed` event, and when a command switches buffers.
//! 4. What the user does comes back as `ui` events, sent only to this
//!    plugin: a clicked link, or the panel being closed.

mod inline;
mod render;

use std::cell::Cell;

wit_bindgen::generate!({
    world: "plugin",
    path: "../../wit",
});

use arrow::plugin::editor as ed;
use arrow::plugin::panels;
use arrow::plugin::registry as reg;
use arrow::plugin::types::{
    EventKind, PanelContent, PanelSpec, Placement, Role, StyledSpan, TextBlock, TextSize, UiAction, Widget,
    WidgetKind,
};

thread_local! {
    /// The preview panel, while it's open.
    static PANEL: Cell<Option<u32>> = const { Cell::new(None) };
    /// The buffer it last showed, to notice switches.
    static SHOWN: Cell<Option<u32>> = const { Cell::new(None) };
    /// Whether `.md` buffers are previewed inline.
    static INLINE: Cell<bool> = const { Cell::new(true) };
}

struct Markdown;

impl Guest for Markdown {
    fn init() {
        reg::register_command(
            "markdown-preview",
            "Show the current Markdown buffer rendered in a panel (again to close it)",
            false,
        );
        reg::register_command(
            "markdown-inline",
            "Draw Markdown buffers styled in place, with their markup hidden (again to stop)",
            false,
        );
        for (keys, command) in [("<space>m", "markdown-preview"), ("<space>M", "markdown-inline")] {
            if let Err(error) = reg::bind_key("normal", keys, command) {
                ed::message(&format!("markdown: {error}"));
            }
        }
        // Typing changes the text, and so does switching buffers; switches
        // also happen inside commands.
        reg::subscribe(EventKind::Startup);
        reg::subscribe(EventKind::BufferChanged);
        reg::subscribe(EventKind::CommandExecuted);
    }

    fn run_command(name: String, _arg: Option<String>) {
        if name == "markdown-inline" {
            INLINE.set(!INLINE.get());
            refresh_inline();
            ed::message(if INLINE.get() { "inline Markdown preview on" } else { "inline Markdown preview off" });
            return;
        }
        if name != "markdown-preview" {
            return;
        }
        match PANEL.get() {
            Some(panel) => {
                panels::close_panel(panel);
                PANEL.set(None);
            }
            None => open(),
        }
    }

    fn on_event(event: Event) {
        if matches!(event, Event::Startup | Event::BufferChanged) {
            refresh_inline();
        }
        let Some(panel) = PANEL.get() else {
            return;
        };
        match event {
            Event::BufferChanged => refresh(panel),
            // A command may have switched buffers.
            Event::CommandExecuted(_) if SHOWN.get() != Some(ed::get_buffer_id()) => refresh(panel),
            Event::Ui(ui) if ui.panel == panel => match ui.action {
                UiAction::Closed => PANEL.set(None),
                UiAction::LinkClicked(link) => follow(&link),
                _ => {}
            },
            _ => {}
        }
    }
}

export!(Markdown);

fn open() {
    let spec = PanelSpec {
        title: "preview".to_string(),
        placement: Placement::Right,
        size: 45,
        // The host's panel keys (scrolling, q, Esc) are all this needs.
        mode: None,
    };
    let panel = panels::open_panel(&spec, &content());
    PANEL.set(Some(panel));
}

fn refresh(panel: u32) {
    if !panels::set_panel_content(panel, &content()) {
        // Gone (closed some other way): stop following.
        PANEL.set(None);
    }
}

/// The current buffer rendered, or a note if it isn't Markdown.
fn content() -> PanelContent {
    SHOWN.set(Some(ed::get_buffer_id()));
    let name = ed::get_buffer_name();
    if !is_markdown(&name) {
        return PanelContent::Widgets(vec![note(&format!(
            "{name} isn't a Markdown file. Switch to a .md buffer to preview it."
        ))]);
    }
    let text = ed::slice(0, ed::len());
    let mut widgets = render::render(&text);
    if widgets.is_empty() {
        widgets.push(note("(empty)"));
    }
    PanelContent::Widgets(widgets)
}

/// Decorate the current buffer if it's Markdown and inline previews are on;
/// otherwise make sure it has none of ours.
fn refresh_inline() {
    if INLINE.get() && is_markdown(&ed::get_buffer_name()) {
        inline::decorate(&ed::slice(0, ed::len()));
    } else {
        inline::clear();
    }
}

fn is_markdown(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

fn note(text: &str) -> Widget {
    Widget {
        id: "note".to_string(),
        parent: None,
        kind: WidgetKind::Text(TextBlock {
            spans: vec![StyledSpan {
                text: text.to_string(),
                role: Role::Muted,
                bold: false,
                italic: true,
                monospace: false,
                strikethrough: false,
                link: None,
            }],
            size: TextSize::Normal,
        }),
    }
}

/// A link was clicked: open a linked file, relative to this one.
fn follow(link: &str) {
    if link.contains("://") || link.starts_with("mailto:") {
        ed::message(&format!("link: {link}"));
        return;
    }
    let target = link.split('#').next().unwrap_or_default();
    if target.is_empty() {
        ed::message("links within the page aren't supported yet");
        return;
    }
    let name = ed::get_buffer_name();
    let dir = name.rfind(['/', '\\']).map_or("", |slash| &name[..=slash]);
    let path = format!("{dir}{target}");
    if !ed::run_command("open-file", Some(&path)) {
        ed::message("markdown: opening files needs the files plugin");
    }
}
