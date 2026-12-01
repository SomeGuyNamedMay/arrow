//! Committing: a panel with what's staged and a box for the message
//! (Ctrl-Enter commits). In the panel, `a` switches to amending the last
//! commit (its message comes into the box), and `d` asks Claude Code to
//! draft a message from the staged diff (`claude -p`).

use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::panels;
use crate::arrow::plugin::registry as reg;
use crate::arrow::plugin::types::{
    PanelContent, PanelSpec, Placement, Role, StyledSpan, TextAreaSpec, TextBlock, TextSize, UiAction, UiEvent, Widget,
    WidgetKind,
};
use crate::jobs::{self, Output, Then};
use crate::{Git, span};

const MODE: &str = "git-commit";
const MESSAGE: &str = "message";

#[derive(Default)]
pub struct Commit {
    panel: Option<u32>,
    pub amend: bool,
    /// What the message box starts with; changing it replaces the box's text.
    value: String,
    pub drafting: bool,
    /// The last error, shown in the panel.
    note: Option<String>,
    /// Ctrl-Enter was pressed with nothing staged, and the panel offered to
    /// stage everything: the next Ctrl-Enter does, then commits.
    offer_stage_all: bool,
}

pub fn define_mode() {
    reg::define_mode(MODE, None);
    for (keys, command) in [("a", "git-commit-amend"), ("d", "git-commit-draft"), ("i", "git-commit-focus"), ("<ret>", "git-commit-focus")] {
        let _ = reg::bind_key(MODE, keys, command);
    }
}

pub fn open(g: &mut Git) {
    if g.commit.panel.is_none() {
        let spec = PanelSpec {
            title: "commit".to_string(),
            placement: Placement::Bottom,
            size: 45,
            mode: Some(MODE.to_string()),
        };
        g.commit.panel = Some(panels::open_panel(&spec, &content(g)));
    }
    redraw(g);
    focus(g);
}

pub fn focus(g: &mut Git) {
    if let Some(panel) = g.commit.panel {
        panels::focus_input(panel, MESSAGE);
    }
}

fn redraw(g: &mut Git) {
    if let Some(panel) = g.commit.panel
        && !panels::set_panel_content(panel, &content(g))
    {
        g.commit.panel = None;
    }
}

/// The paths staged, as of the last status.
fn staged(g: &Git) -> Vec<&str> {
    g.status.entries.iter().filter(|e| e.section == 'S').map(|e| e.path.as_str()).collect()
}

fn content(g: &Git) -> PanelContent {
    let staged = staged(g);
    let title = if g.commit.amend { "Amend the last commit" } else { "Commit" };
    let summary = match staged.len() {
        0 if g.commit.amend => "Nothing new staged: only the message changes.".to_string(),
        0 => "Nothing is staged yet: Ctrl-Enter offers to stage everything (or s in the status panel, \
              :git-stage-hunk for one change)."
            .to_string(),
        n => format!("{n} file{} staged: {}", if n == 1 { "" } else { "s" }, staged.join(", ")),
    };
    let mut widgets = vec![
        text("title", vec![StyledSpan { bold: true, ..span(title, Role::Heading) }]),
        text("staged", vec![span(&summary, Role::Muted)]),
        Widget {
            id: MESSAGE.to_string(),
            parent: None,
            kind: WidgetKind::TextArea(TextAreaSpec {
                placeholder: "The commit message: a summary line, a blank line, then details".to_string(),
                value: g.commit.value.clone(),
                rows: 8,
            }),
        },
    ];
    if g.commit.drafting {
        widgets.push(text("drafting", vec![span("Claude is drafting a message…", Role::Accent)]));
    }
    if g.commit.offer_stage_all {
        let offer = "Nothing is staged. Ctrl-Enter again stages every change, new files included \
                     (git add -A), and commits it all.";
        widgets.push(text("offer", vec![StyledSpan { bold: true, ..span(offer, Role::Accent) }]));
    }
    if let Some(note) = &g.commit.note {
        widgets.push(text("note", vec![span(note, Role::Error)]));
    }
    let keys = [
        ("Ctrl-Enter", "commit"),
        ("Esc", "leave the box"),
        ("a", if g.commit.amend { "new commit instead" } else { "amend" }),
        ("d", "draft with Claude"),
        ("i", "type"),
        ("q", "close"),
    ];
    let mut hints = Vec::new();
    for (n, (key, does)) in keys.iter().enumerate() {
        if n > 0 {
            hints.push(span("  ·  ", Role::Muted));
        }
        hints.push(StyledSpan { bold: true, monospace: true, ..span(key, Role::Accent) });
        hints.push(span(&format!(" {does}"), Role::Muted));
    }
    widgets.push(text("keys", hints));
    PanelContent::Widgets(widgets)
}

fn text(id: &str, spans: Vec<StyledSpan>) -> Widget {
    Widget {
        id: id.to_string(),
        parent: None,
        kind: WidgetKind::Text(TextBlock { spans, size: TextSize::Normal }),
    }
}

pub fn ui_event(g: &mut Git, ui: UiEvent) {
    if Some(ui.panel) != g.commit.panel {
        return;
    }
    match (ui.widget.as_str(), ui.action) {
        (MESSAGE, UiAction::Submitted(message)) => commit(g, message),
        (_, UiAction::Closed) => {
            g.commit.panel = None;
            g.commit.offer_stage_all = false;
        }
        _ => {}
    }
}

fn commit(g: &mut Git, message: String) {
    if message.trim().is_empty() {
        g.commit.note = Some("Write a message first.".to_string());
        // Put the (empty) box back as it was.
        g.commit.value = String::new();
        return redraw(g);
    }
    // Kept until the commit succeeds, so a failure doesn't lose it.
    g.commit.value = message.clone();
    // Committing with nothing staged would only fail ("no changes added to
    // commit"). Offer to stage everything instead: the first Ctrl-Enter asks,
    // the second stages and then commits. Amending needs nothing staged.
    if !g.commit.amend && staged(g).is_empty() {
        if g.commit.offer_stage_all {
            g.commit.offer_stage_all = false;
            g.commit.note = None;
            redraw(g);
            return jobs::git(g, &["add", "-A"], None, Then::StagedAllToCommit(message));
        }
        g.commit.offer_stage_all = true;
        g.commit.note = None;
        return redraw(g);
    }
    run_commit(g, &message);
}

/// `git commit` with this message, of whatever is staged.
fn run_commit(g: &mut Git, message: &str) {
    let mut args = vec!["commit", "--file", "-"];
    if g.commit.amend {
        args.push("--amend");
    }
    jobs::git(g, &args, Some(message), Then::Commit);
}

/// Everything was staged at the user's say-so: commit it, or say why not.
pub fn staged_all(g: &mut Git, message: String, result: &Output) {
    // The panel's list of staged files, and the gutter signs, catch up.
    g.signs.forget_index();
    crate::status::refresh(g);
    if !result.ok() {
        g.commit.note = Some(format!("Couldn't stage everything: {}", result.error()));
        return redraw(g);
    }
    run_commit(g, &message);
}

pub fn committed(g: &mut Git, result: &Output) {
    if !result.ok() {
        g.commit.note = Some(result.error());
        return redraw(g);
    }
    let summary = result.stdout.lines().next().unwrap_or("committed").to_string();
    ed::message(&summary);
    close(g);
    g.commit = Commit::default();
    crate::status::refresh(g);
}

fn close(g: &mut Git) {
    if let Some(panel) = g.commit.panel.take() {
        panels::close_panel(panel);
    }
}

pub fn toggle_amend(g: &mut Git) {
    g.commit.amend = !g.commit.amend;
    g.commit.offer_stage_all = false;
    if g.commit.amend && g.commit.value.trim().is_empty() {
        jobs::git(g, &["log", "-1", "--format=%B"], None, Then::LastMessage);
    }
    redraw(g);
}

pub fn last_message(g: &mut Git, result: &Output) {
    if result.ok() {
        g.commit.value = result.stdout.trim_end().to_string();
        redraw(g);
    }
}

/// Ask Claude Code for a message: first the staged diff, then `claude -p`.
pub fn draft(g: &mut Git) {
    if g.commit.drafting {
        return;
    }
    let args: &[&str] = if g.commit.amend { &["diff", "--cached", "HEAD~1"] } else { &["diff", "--cached"] };
    g.commit.drafting = true;
    jobs::git(g, args, None, Then::DraftDiff);
    redraw(g);
}

pub fn draft_with(g: &mut Git, diff: &Output) {
    if !diff.ok() || diff.stdout.trim().is_empty() {
        g.commit.drafting = false;
        g.commit.note = Some("Nothing staged to describe.".to_string());
        return redraw(g);
    }
    let prompt = "Write a git commit message for the staged diff on standard input. \
        Reply with only the message: a summary line under 72 characters in the imperative mood, \
        then, if the change needs explaining, a blank line and a short body wrapped at 72 characters.";
    jobs::run(g, "claude", &["-p", prompt], Some(&diff.stdout), Then::Draft);
}

pub fn drafted(g: &mut Git, result: &Output) {
    g.commit.drafting = false;
    if result.ok() && !result.stdout.trim().is_empty() {
        g.commit.value = result.stdout.trim().to_string();
        g.commit.note = None;
    } else {
        g.commit.note = Some(format!("Claude Code couldn't draft one: {}", result.error()));
    }
    redraw(g);
}
