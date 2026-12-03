//! The MCP server Claude Code talks to: Arrow's editor as tools.
//!
//! Requests arrive one JSON-RPC message per line through the bridge, and
//! answers go back the same way. Most tools answer at once. `propose_edit`
//! and `approve` wait for the user: their requests are kept as
//! [`Pending`](crate::Pending) and answered when the user decides, which is
//! fine for MCP, since requests carry ids.

use serde_json::{Value, json};

use crate::arrow::plugin::decorations::{self, Decoration, LineStyle, Reveal};
use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::types::{Role, Selection};
use crate::{Pending, State};

/// The decorations layer that highlights a proposed edit.
const LAYER: &str = "claude";
/// Most text one answer carries.
const MAX_TEXT: usize = 400_000;

/// What `propose_edit` was asked for.
pub struct EditArgs {
    file: String,
    old: String,
    new: String,
}

/// An edit made in a buffer, waiting for the user.
pub struct Proposal {
    pub id: Value,
    pub file: String,
    buffer: u32,
    /// Where the new text starts, in characters.
    start: u32,
    pub old: String,
    pub new: String,
}

/// One message from Claude Code.
pub fn handle(state: &mut State, line: &str) {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return;
    };
    let (Some(method), Some(id)) = (message["method"].as_str(), message.get("id").cloned()) else {
        // A notification (or an answer, which this server never asks for).
        return;
    };
    let params = &message["params"];
    match method {
        "initialize" => {
            let version = params["protocolVersion"].as_str().unwrap_or("2025-06-18");
            reply(state, &id, json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "arrow", "version": env!("CARGO_PKG_VERSION")},
            }));
        }
        "ping" => reply(state, &id, json!({})),
        "tools/list" => reply(state, &id, json!({"tools": tools()})),
        "tools/call" => call(state, id, params["name"].as_str().unwrap_or_default(), &params["arguments"]),
        _ => send(state, json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32601, "message": format!("no method `{method}`")},
        })),
    }
}

fn tools() -> Value {
    let none = json!({"type": "object", "properties": {}});
    json!([
        {
            "name": "get_selection",
            "description": "What the user has selected in Arrow: the file, and each selection's lines and text.",
            "inputSchema": none,
        },
        {
            "name": "get_open_buffers",
            "description": "The files open in Arrow, which is current, and which have unsaved changes.",
            "inputSchema": none,
        },
        {
            "name": "get_buffer",
            "description": "The text of a file open in Arrow, with any unsaved changes. Prefer this to reading an open file from disk.",
            "inputSchema": {
                "type": "object",
                "properties": {"name": {"type": "string", "description": "The file's path, as get_open_buffers lists it"}},
                "required": ["name"],
            },
        },
        {
            "name": "propose_edit",
            "description": "Change a file: replace `old_string`, which must appear exactly once, with `new_string`. \
                The edit is made in Arrow (opening the file if needed) and highlighted, and waits for the user. \
                The answer says whether they accepted it (it's then saved) or rejected it (it's undone).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": {"type": "string", "description": "Path relative to the working directory"},
                    "old_string": {"type": "string", "description": "The exact text to replace (empty only for an empty file)"},
                    "new_string": {"type": "string", "description": "What to put there"},
                },
                "required": ["file", "old_string", "new_string"],
            },
        },
        {
            "name": "approve",
            "description": "Asks the user in Arrow whether Claude Code may use a tool.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tool_name": {"type": "string"},
                    "input": {"type": "object"},
                    "tool_use_id": {"type": "string"},
                },
                "required": ["tool_name", "input"],
            },
        },
    ])
}

fn call(state: &mut State, id: Value, name: &str, args: &Value) {
    let text_arg = |key: &str| args[key].as_str().unwrap_or_default().to_string();
    match name {
        "get_selection" => answer(state, &id, &selection(), false),
        "get_open_buffers" => answer(state, &id, &open_buffers(), false),
        "get_buffer" => {
            let (text, missing) = buffer_text(&text_arg("name"));
            answer(state, &id, &text, missing);
        }
        "propose_edit" => {
            let edit = EditArgs {
                file: text_arg("file"),
                old: text_arg("old_string"),
                new: text_arg("new_string"),
            };
            propose(state, id, edit);
        }
        "approve" => {
            let tool = text_arg("tool_name");
            state.pending.push_back(Pending::Approval {
                id,
                tool,
                input: args["input"].clone(),
            });
            ed::message("Claude asks to use a tool: Space y allows it, Space n denies it");
        }
        _ => answer(state, &id, &format!("no tool `{name}`"), true),
    }
}

/// The current buffer's name, and each dot's lines and text.
fn selection() -> String {
    let mut out = format!("File: {}\n", ed::get_buffer_name());
    let dots = ed::get_dots();
    for (n, dot) in dots.iter().rev().take(20).enumerate() {
        let (start, end) = (dot.anchor.min(dot.cursor), dot.anchor.max(dot.cursor));
        let (first, last) = (ed::line_index(start) + 1, ed::line_index(end) + 1);
        let text: String = ed::slice(start, end + 1).chars().take(20_000).collect();
        let which = if n == 0 { "primary selection".to_string() } else { format!("selection {}", n + 1) };
        out.push_str(&format!("\n{which}, lines {first}-{last}:\n```\n{text}\n```\n"));
    }
    out
}

fn open_buffers() -> String {
    let mut out = String::new();
    for buffer in ed::list_buffers() {
        let mut notes = Vec::new();
        if buffer.current {
            notes.push("current");
        }
        if buffer.modified {
            notes.push("unsaved changes");
        }
        let notes = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) };
        out.push_str(&format!("{}{notes}\n", buffer.name));
    }
    out
}

/// A buffer by name: paths compare with either slash, and without `./`.
fn find_buffer(name: &str) -> Option<u32> {
    let clean = |path: &str| path.replace('\\', "/").trim_start_matches("./").to_string();
    let wanted = clean(name);
    ed::list_buffers().into_iter().find(|b| clean(&b.name) == wanted).map(|b| b.id)
}

/// A buffer's text, read by switching to it for a moment. (`true` if it
/// isn't open.)
fn buffer_text(name: &str) -> (String, bool) {
    let Some(id) = find_buffer(name) else {
        return (format!("`{name}` isn't open in Arrow: read it from disk instead."), true);
    };
    let back = ed::get_buffer_id();
    if id != back {
        ed::switch_buffer(id);
    }
    let text: String = ed::slice(0, ed::len()).chars().take(MAX_TEXT).collect();
    if id != back {
        ed::switch_buffer(back);
    }
    (text, false)
}

/// Make the edit in its buffer, opening the file first if it isn't open.
fn propose(state: &mut State, id: Value, edit: EditArgs) {
    if let Some(buffer) = find_buffer(&edit.file) {
        apply(state, id, edit, buffer);
        return;
    }
    if state.opening.is_some() {
        answer(state, &id, "Arrow is still opening another file; try again.", true);
    } else if ed::run_command("open-file", Some(&edit.file)) {
        state.opening = Some((id, edit));
    } else {
        answer(state, &id, "Arrow can't open files (its files plugin isn't loaded).", true);
    }
}

/// `open-file` has run: carry on with the edit waiting for it.
pub fn opened(state: &mut State) {
    let Some((id, edit)) = state.opening.take() else {
        return;
    };
    match find_buffer(&edit.file) {
        Some(buffer) => apply(state, id, edit, buffer),
        None => {
            let message = format!("Arrow couldn't open `{}`: check the path (relative to the working directory).", edit.file);
            answer(state, &id, &message, true);
        }
    }
}

fn apply(state: &mut State, id: Value, edit: EditArgs, buffer: u32) {
    if ed::get_buffer_id() != buffer {
        ed::switch_buffer(buffer);
    }
    let text = ed::slice(0, ed::len());
    let byte = if edit.old.is_empty() {
        // Only an empty file (or one with just its final newline) has no
        // text to name.
        if !text.trim().is_empty() {
            return answer(state, &id, "old_string is empty: give the exact text to replace.", true);
        }
        0
    } else {
        match text.match_indices(&edit.old).count() {
            1 => text.find(&edit.old).unwrap_or_default(),
            0 => {
                let message = format!("old_string wasn't found in `{}`; it must match exactly, whitespace included.", edit.file);
                return answer(state, &id, &message, true);
            }
            n => {
                let message = format!("old_string appears {n} times in `{}`; include more around it so it's unique.", edit.file);
                return answer(state, &id, &message, true);
            }
        }
    };
    let start = text[..byte].chars().count() as u32;
    let old_len = edit.old.chars().count() as u32;
    let new_len = edit.new.chars().count() as u32;
    ed::edit(start, start + old_len, &edit.new);
    ed::set_selection(Selection { anchor: start, cursor: start });
    let proposal = Proposal {
        id,
        file: edit.file,
        buffer,
        start,
        old: edit.old,
        new: edit.new,
    };
    // Auto mode: no waiting. The edit is kept and saved now, as if accepted;
    // `u` in the file still undoes it (then save again).
    if state.auto {
        let file = proposal.file.clone();
        finish_edit(state, proposal, true);
        state.transcript.push(crate::Entry::Note(format!("↳ edited and saved {file}")));
        ed::message(&format!("Claude edited {file} (auto mode; u undoes it)"));
        return;
    }
    highlight(start, new_len);
    ed::message("Claude proposes an edit: Space y accepts, Space n rejects, Space o shows it");
    state.pending.push_back(Pending::Edit(proposal));
}

/// Switch to a proposed edit's buffer and select its new text. False if the
/// buffer has been closed.
pub fn show(proposal: &Proposal) -> bool {
    if ed::get_buffer_id() != proposal.buffer && !ed::switch_buffer(proposal.buffer) {
        ed::message("claude: that file has been closed");
        return false;
    }
    let len = proposal.new.chars().count() as u32;
    let end = proposal.start + len.saturating_sub(1);
    ed::set_selection(Selection { anchor: proposal.start, cursor: end });
    true
}

/// Mark the new text (or, for a deletion, the line it was on).
fn highlight(start: u32, len: u32) {
    let decorations = if len > 0 {
        vec![Decoration {
            start,
            end: start + len,
            role: Some(Role::Success),
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            code_background: true,
            conceal: None,
            pad: false,
            reveal: Reveal::Never,
        }]
    } else {
        Vec::new()
    };
    let lines = [LineStyle {
        at: start,
        scale: 100,
        code_background: len == 0,
        sign: None,
        after: None,
    }];
    decorations::set_layer(LAYER, &decorations, &lines);
}

/// The user decided about an edit: keep it and save, or put the old text back.
pub fn finish_edit(state: &mut State, proposal: Proposal, accept: bool) {
    if ed::get_buffer_id() != proposal.buffer && !ed::switch_buffer(proposal.buffer) {
        return answer(state, &proposal.id, "The file was closed before the user decided; nothing changed.", true);
    }
    decorations::clear_layer(LAYER);
    let new_len = proposal.new.chars().count() as u32;
    if accept {
        // `write` is queued, and saves whichever buffer is current when it
        // runs. Several edits accepted in one go (auto mode, or accept-all)
        // can be in different files, so switch back to this one first; the
        // queue runs in order, so each write gets its own file.
        ed::run_command("switch-buffer", Some(&proposal.buffer.to_string()));
        ed::run_command("write", None);
        state.accepted += 1;
        answer(state, &proposal.id, "The user accepted the edit; it's in the file, saved.", false);
    } else if ed::slice(proposal.start, proposal.start + new_len) == proposal.new {
        ed::edit(proposal.start, proposal.start + new_len, &proposal.old);
        answer(state, &proposal.id, "The user rejected this edit, and it was undone. Ask them what they'd like instead.", true);
    } else {
        let message = "The user rejected this edit, but the text had changed meanwhile, so it couldn't be undone automatically.";
        answer(state, &proposal.id, message, true);
    }
}

/// The user decided whether Claude Code may use a tool.
pub fn answer_approval(state: &mut State, id: &Value, input: Value, allow: bool) {
    let decision = if allow {
        json!({"behavior": "allow", "updatedInput": input})
    } else {
        json!({"behavior": "deny", "message": "The user denied this in Arrow."})
    };
    answer(state, id, &decision.to_string(), false);
}

/// A tool's answer.
fn answer(state: &mut State, id: &Value, text: &str, is_error: bool) {
    let result = json!({"content": [{"type": "text", "text": text}], "isError": is_error});
    reply(state, id, result);
}

fn reply(state: &mut State, id: &Value, result: Value) {
    send(state, json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

fn send(state: &mut State, message: Value) {
    if let Some(bridge) = state.bridge {
        let _ = crate::arrow::plugin::process::write(bridge, format!("{message}\n").as_bytes());
    }
}
