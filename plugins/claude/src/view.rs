//! The panel: the prompt box at the top, then what's waiting for the user,
//! then the conversation, newest first. The prompt and the newest replies
//! stay in view however long the conversation gets, with no need to scroll.
//!
//! There are no buttons: the panel is driven from the keyboard, and each part
//! says which keys do what.

use serde_json::Value;

use crate::arrow::plugin::types::{BoxStyle, PanelContent, Role, StyledSpan, TextAreaSpec, TextBlock, TextSize, Widget, WidgetKind};
use crate::{Entry, PROMPT, Pending, State, span};

/// Most entries shown; older ones are still part of the conversation.
const MAX_ENTRIES: usize = 200;
/// Most lines of each side of a diff shown.
const MAX_DIFF_LINES: usize = 60;

pub fn content(state: &State) -> PanelContent {
    let mut widgets = vec![Widget {
        id: PROMPT.to_string(),
        parent: None,
        kind: WidgetKind::TextArea(TextAreaSpec {
            placeholder: "Ask Claude…  (Ctrl-Enter sends)".to_string(),
            value: String::new(),
            rows: 4,
        }),
    }];

    // What's going on, and the keys for it.
    let doing = if state.busy {
        "Claude is working…"
    } else if state.claude.is_some() {
        "Ready."
    } else if state.bridge.is_some() {
        "Starting Claude Code…"
    } else {
        "Claude Code starts with your first message."
    };
    widgets.push(text("doing", None, vec![muted(doing)]));
    // Which mode, said plainly, since it decides whether edits wait.
    let mode = if state.auto {
        vec![bold("Auto mode", Role::Accent), muted("  edits are saved without asking; Claude Code decides which tools are safe")]
    } else {
        vec![bold("Asking first", Role::Accent), muted("  every edit and tool use waits for y or n")]
    };
    widgets.push(text("mode", None, mode));
    let mut keys = vec![("Ctrl-Enter", "send"), ("Esc", "leave the box"), ("i", "type")];
    if state.busy {
        keys.push(("c", "stop"));
    } else if state.last_prompt.is_some() {
        keys.push(("r", "resend"));
    }
    keys.push(("m", if state.auto { "ask first" } else { "auto mode" }));
    keys.extend([("N", "new chat"), ("q", "close")]);
    widgets.push(text("keys", None, key_hints(&keys)));

    if let Some(pending) = state.pending.front() {
        waiting(&mut widgets, pending, state.pending.len());
    }
    widgets.push(widget("divider", None, WidgetKind::Divider));

    for (n, entry) in state.transcript.iter().enumerate().rev().take(MAX_ENTRIES) {
        let id = format!("entry-{n}");
        let spans = match entry {
            Entry::You(said) => vec![bold("You  ", Role::Accent), span(said, Role::Normal)],
            Entry::Claude(said) => vec![span(said, Role::Normal)],
            Entry::Tool(what) => vec![mono(&format!("• {what}"), Role::Muted)],
            Entry::Error(what) => vec![span(what, Role::Error)],
            Entry::Note(what) => vec![muted(what)],
        };
        widgets.push(text(&id, None, spans));
    }
    PanelContent::Widgets(widgets)
}

/// The first thing waiting for the user, in a card with its buttons.
fn waiting(widgets: &mut Vec<Widget>, pending: &Pending, count: usize) {
    widgets.push(widget("waiting", None, WidgetKind::Column(BoxStyle::Card)));
    let more = if count > 1 { format!(" ({} more after this)", count - 1) } else { String::new() };
    let (yes, no) = match pending {
        Pending::Edit(proposal) => {
            let title = format!("Claude proposes an edit to {}{more}", proposal.file);
            widgets.push(text("waiting-title", Some("waiting"), vec![bold(&title, Role::Heading)]));
            widgets.push(widget("diff", Some("waiting"), WidgetKind::Column(BoxStyle::Code)));
            let mut lines = Vec::new();
            lines.extend(diff_lines(&proposal.old, "- ", Role::Error));
            lines.extend(diff_lines(&proposal.new, "+ ", Role::Success));
            for (n, line) in lines.into_iter().enumerate() {
                widgets.push(text(&format!("diff-{n}"), Some("diff"), vec![line]));
            }
            ("accept", "reject")
        }
        Pending::Approval { tool, input, .. } => {
            let title = format!("Claude wants to use {tool}{more}");
            widgets.push(text("waiting-title", Some("waiting"), vec![bold(&title, Role::Heading)]));
            widgets.push(widget("asked", Some("waiting"), WidgetKind::Column(BoxStyle::Code)));
            widgets.push(text("asked-text", Some("asked"), vec![mono(&describe(input), Role::Normal)]));
            ("allow", "deny")
        }
    };
    let mut keys = vec![("y", yes), ("n", no)];
    if matches!(pending, Pending::Edit(_)) {
        keys.push(("e", "go to it"));
    }
    if count > 1 {
        keys.push(("Y", "accept all"));
    }
    widgets.push(text("answer", Some("waiting"), key_hints(&keys)));
    widgets.push(text(
        "answer-editor",
        Some("waiting"),
        vec![muted("From the editor: Space y, Space n, Space e, Space Y.")],
    ));
}

/// Keys and what they do: `y accept · n reject`.
fn key_hints(keys: &[(&str, &str)]) -> Vec<StyledSpan> {
    let mut spans = Vec::new();
    for (n, (key, does)) in keys.iter().enumerate() {
        if n > 0 {
            spans.push(span("  ·  ", Role::Muted));
        }
        spans.push(StyledSpan { bold: true, ..mono(key, Role::Accent) });
        spans.push(span(&format!(" {does}"), Role::Muted));
    }
    spans
}

/// Each line of `text`, marked `-` or `+`.
fn diff_lines(text: &str, mark: &str, role: Role) -> Vec<StyledSpan> {
    let lines: Vec<&str> = text.lines().collect();
    let mut spans: Vec<StyledSpan> = lines
        .iter()
        .take(MAX_DIFF_LINES)
        .map(|line| mono(&format!("{mark}{line}"), role))
        .collect();
    if lines.len() > MAX_DIFF_LINES {
        spans.push(mono(&format!("{mark}… {} more lines", lines.len() - MAX_DIFF_LINES), Role::Muted));
    }
    spans
}

/// What a tool would be run with: a shell command as it is, anything else as
/// JSON.
fn describe(input: &Value) -> String {
    if let Some(command) = input["command"].as_str() {
        return command.to_string();
    }
    let json = serde_json::to_string_pretty(input).unwrap_or_default();
    json.chars().take(1500).collect()
}

fn widget(id: &str, parent: Option<&str>, kind: WidgetKind) -> Widget {
    Widget {
        id: id.to_string(),
        parent: parent.map(str::to_string),
        kind,
    }
}

fn text(id: &str, parent: Option<&str>, spans: Vec<StyledSpan>) -> Widget {
    widget(id, parent, WidgetKind::Text(TextBlock { spans, size: TextSize::Normal }))
}

fn bold(text: &str, role: Role) -> StyledSpan {
    StyledSpan { bold: true, ..span(text, role) }
}

fn mono(text: &str, role: Role) -> StyledSpan {
    StyledSpan { monospace: true, ..span(text, role) }
}

fn muted(text: &str) -> StyledSpan {
    StyledSpan { italic: true, ..span(text, Role::Muted) }
}
