//! Claude Code in Arrow.
//!
//! `Space i` opens a panel beside the editor with a prompt box (Ctrl-Enter
//! sends) and the conversation under it, newest first. Claude Code runs in
//! the background (`claude -p`, speaking JSON lines), and this plugin is also
//! an MCP server for it, so Claude works with the editor rather than around
//! it:
//!
//! - `get_selection`, `get_open_buffers` and `get_buffer` show Claude what
//!   you see, unsaved changes included;
//! - `propose_edit` is how Claude changes files: the edit is made in the
//!   buffer. In auto mode (the default) it's saved straight away; asking
//!   first, it's highlighted and waits for you: accept it (`Space y`, or `y`
//!   in the panel) and the file is saved; reject it (`Space n`) and it's
//!   undone. Claude Code's own file-writing tools are turned off;
//! - `approve` answers Claude Code's permission prompts (running a shell
//!   command, say) with Allow and Deny in the panel. In auto mode Claude
//!   Code runs with `--permission-mode auto`, so it only asks about what its
//!   own checks don't judge safe.
//!
//! `t` in the panel (`:claude-mode`) switches between auto mode and asking
//! first. Claude Code restarts in the new mode with the next message (after
//! the current reply), carrying on the same conversation.
//!
//! A sandboxed plugin can't open the socket MCP needs, so `arrow mcp-bridge`
//! carries the messages (see `src/mcp_bridge.rs` in the host): this plugin
//! starts `arrow mcp-bridge serve`, reads the MCP config it writes, and starts
//! Claude Code with it. MCP requests then arrive as the bridge's output, and
//! answers go to its input.
//!
//! Everything is on the keyboard. From the editor:
//!
//! | keys | |
//! |---|---|
//! | `Space i` | open the panel and type a message |
//! | `Space I` | show or hide the panel |
//! | `Space y` / `Space n` | accept / reject what Claude is waiting on |
//! | `Space Y` | accept everything waiting |
//! | `Space o` | go to the proposed edit |
//!
//! In the prompt box, Enter starts a new line, `Ctrl-Enter` sends and `Esc`
//! leaves the box. The panel then has the keys: `f`, `a` or Enter to type
//! again, `y` `n` `Y` `o` as above, `c` (or `Ctrl-c`) to stop a reply, `r` to
//! send the last message again, `N` for a new conversation, `t` to switch
//! between auto mode and asking first; and Arrow's own
//! panel keys: `j`/`k` to scroll, `q` to close, `Esc` back to the editor.
//!
//! The status bar shows what Claude is doing. A stopped reply's conversation
//! carries on with the next message.
//!
//! Claude Code must be installed as `claude` on the PATH. Elsewhere, the
//! config plugin can point at it and allow it:
//!
//! ```ignore
//! config::allow_programs("claude", &[path.to_string()])?;
//! ed::run_command("claude-program", Some(path));
//! ```

mod mcp;
mod view;

use std::cell::RefCell;
use std::collections::VecDeque;

use serde_json::{Value, json};

wit_bindgen::generate!({
    world: "plugin",
    path: "../../wit",
});

use arrow::plugin::editor as ed;
use arrow::plugin::panels;
use arrow::plugin::process::{self, Command};
use arrow::plugin::registry as reg;
use arrow::plugin::status::{self, Segment, Side};
use arrow::plugin::types::{EventKind, OutputStream, PanelSpec, Placement, ProcessExit, ProcessOutput, Role, StyledSpan, UiAction, UiEvent};

/// The keymap while the panel has the keys.
const PANEL_MODE: &str = "claude";
/// The prompt box's widget id.
const PROMPT: &str = "prompt";
/// Most of Claude Code's error output kept, for when it stops.
const STDERR_KEPT: usize = 2000;

/// Added to Claude Code's system prompt.
const SYSTEM_PROMPT: &str = "\
You are running inside Arrow, a modal text editor, and the user reads your replies in a panel beside \
their code. The `arrow` MCP server is the editor: `get_selection` gives what the user has selected, \
`get_open_buffers` and `get_buffer` the files they have open (with unsaved changes, so prefer \
`get_buffer` to reading an open file from disk). `propose_edit` is the only way to change files.";

/// How edits go, added to [`SYSTEM_PROMPT`] for the mode Claude Code starts in.
const ASKED_EDITS: &str = "\
Each edit is made in the editor and highlighted, and waits for the user to accept it (the file is then \
saved) or reject it. Propose one edit at a time, each small enough to review.";
const AUTO_EDITS: &str = "\
The user has turned on auto mode: each edit is made in the editor and saved straight away, without \
waiting for them. Keep edits focused, and say what you changed.";

/// One entry of the conversation.
pub(crate) enum Entry {
    You(String),
    Claude(String),
    /// A tool Claude used, summed up.
    Tool(String),
    Error(String),
    Note(String),
}

/// Something waiting for the user.
pub(crate) enum Pending {
    /// Claude Code asks to use a tool.
    Approval { id: Value, tool: String, input: Value },
    /// An edit made in a buffer, highlighted.
    Edit(mcp::Proposal),
}

pub(crate) struct State {
    /// The Claude Code program to run.
    program: String,
    panel: Option<u32>,
    /// `arrow mcp-bridge serve`, and its output not yet split into lines.
    bridge: Option<u32>,
    bridge_out: Vec<u8>,
    /// The MCP config file the bridge wrote, once it has.
    config: Option<String>,
    /// Claude Code.
    claude: Option<u32>,
    claude_out: Vec<u8>,
    stderr: String,
    /// The conversation's id, to carry on after a restart.
    session: Option<String>,
    /// Claude is replying.
    busy: bool,
    /// The user stopped it: don't report the exit as a failure.
    stopping: bool,
    /// Prompts sent before Claude Code had started.
    waiting: Vec<String>,
    transcript: Vec<Entry>,
    pub(crate) pending: VecDeque<Pending>,
    /// An edit to a file that's being opened first.
    opening: Option<(Value, mcp::EditArgs)>,
    /// Edits accepted this session, for the status bar.
    accepted: u32,
    /// The last message sent, for `claude-retry`.
    last_prompt: Option<String>,
    /// Auto mode (the default): edits are made and saved without waiting
    /// for the user, and Claude Code runs in its own `auto` permission mode,
    /// deciding which tool uses are safe and asking (in the panel) about
    /// the rest. Off, every edit and tool use waits for y or n.
    pub(crate) auto: bool,
    /// The mode changed while Claude was replying: Claude Code restarts in
    /// the new one (resuming the conversation) once the reply is done.
    restart_after_reply: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        program: "claude".to_string(),
        panel: None,
        bridge: None,
        bridge_out: Vec::new(),
        config: None,
        claude: None,
        claude_out: Vec::new(),
        stderr: String::new(),
        session: None,
        busy: false,
        stopping: false,
        waiting: Vec::new(),
        transcript: Vec::new(),
        pending: VecDeque::new(),
        opening: None,
        accepted: 0,
        last_prompt: None,
        auto: true,
        restart_after_reply: false,
    });
}

/// The plugin's state, for the length of `f`. Host calls made meanwhile
/// never call back into the plugin, so this can't be borrowed twice.
fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

struct Claude;

impl Guest for Claude {
    fn init() {
        let commands = [
            ("claude", "Open the Claude panel and put the cursor in its prompt"),
            ("claude-toggle", "Show or hide the Claude panel"),
            ("claude-cancel", "Stop Claude's reply"),
            ("claude-new", "Start a new conversation with Claude"),
            ("claude-retry", "Send your last message to Claude again"),
            ("claude-accept", "Accept what Claude is waiting on: an edit, or using a tool"),
            ("claude-reject", "Reject what Claude is waiting on: an edit, or using a tool"),
            ("claude-accept-all", "Accept everything Claude is waiting on"),
            ("claude-goto", "Go to the edit Claude proposes, in the editor"),
            ("claude-mode", "Switch Claude between auto mode (edits saved without asking) and asking first"),
            ("claude-program", "Run this program as Claude Code (a path; for the config plugin)"),
        ];
        for (name, description) in commands {
            reg::register_command(name, description, false);
        }
        reg::define_mode(PANEL_MODE, None);
        // The panel's own keys leave Arrow's panel keys alone: j/k and the
        // arrows, PageUp/PageDown and g/G scroll, q closes, Esc goes back.
        let bindings = [
            ("normal", "<space>i", "claude"),
            ("normal", "<space>I", "claude-toggle"),
            ("normal", "<space>y", "claude-accept"),
            ("normal", "<space>n", "claude-reject"),
            ("normal", "<space>Y", "claude-accept-all"),
            ("normal", "<space>o", "claude-goto"),
            // Typing is a change of mode, so on the left hand, as in the editor.
            (PANEL_MODE, "f", "claude"),
            (PANEL_MODE, "a", "claude"),
            (PANEL_MODE, "<ret>", "claude"),
            (PANEL_MODE, "y", "claude-accept"),
            (PANEL_MODE, "n", "claude-reject"),
            (PANEL_MODE, "Y", "claude-accept-all"),
            (PANEL_MODE, "o", "claude-goto"),
            (PANEL_MODE, "c", "claude-cancel"),
            (PANEL_MODE, "<c-c>", "claude-cancel"),
            (PANEL_MODE, "r", "claude-retry"),
            (PANEL_MODE, "N", "claude-new"),
            (PANEL_MODE, "t", "claude-mode"),
        ];
        for (mode, keys, command) in bindings {
            if let Err(error) = reg::bind_key(mode, keys, command) {
                ed::message(&format!("claude: {error}"));
            }
        }
        // An edit to a file that wasn't open goes on once `open-file` has run.
        reg::subscribe(EventKind::CommandExecuted);
    }

    fn run_command(name: String, arg: Option<String>) {
        with(|state| {
            match name.as_str() {
                "claude" => open(state),
                "claude-toggle" => toggle(state),
                "claude-cancel" => cancel(state),
                "claude-new" => new_conversation(state),
                "claude-retry" => retry(state),
                "claude-accept" => resolve(state, true),
                "claude-reject" => resolve(state, false),
                "claude-accept-all" => {
                    if state.pending.is_empty() {
                        ed::message("claude: nothing is waiting for you");
                    }
                    while !state.pending.is_empty() {
                        resolve(state, true);
                    }
                }
                "claude-goto" => goto(state),
                "claude-mode" => switch_mode(state),
                "claude-program" => match arg {
                    Some(program) if !program.is_empty() => state.program = program,
                    _ => ed::message("claude-program: give the path to Claude Code"),
                },
                _ => {}
            }
            redraw(state);
        });
    }

    fn on_event(event: Event) {
        with(|state| {
            match event {
                Event::ProcessOutput(output) => process_output(state, output),
                Event::ProcessExited(exit) => process_exited(state, exit),
                Event::Ui(ui) if Some(ui.panel) == state.panel => ui_event(state, ui),
                Event::CommandExecuted(name) if name == "open-file" => mcp::opened(state),
                _ => return,
            }
            redraw(state);
        });
    }
}

export!(Claude);

/// Open the panel (starting Claude Code if it isn't running) and put the
/// cursor in the prompt.
fn open(state: &mut State) {
    if state.panel.is_none() {
        let spec = PanelSpec {
            title: "claude".to_string(),
            placement: Placement::Right,
            size: 40,
            mode: Some(PANEL_MODE.to_string()),
        };
        state.panel = Some(panels::open_panel(&spec, &view::content(state)));
    }
    start(state);
    if let Some(panel) = state.panel {
        panels::focus_input(panel, PROMPT);
    }
}

/// Hide the panel if it's open (the conversation goes on), or open it.
fn toggle(state: &mut State) {
    match state.panel.take() {
        Some(panel) => panels::close_panel(panel),
        None => open(state),
    }
}

/// Show the edit waiting for the user in the editor, selected, and give the
/// editor the keys.
fn goto(state: &mut State) {
    let Some(Pending::Edit(proposal)) = state.pending.iter().find(|p| matches!(p, Pending::Edit(_))) else {
        ed::message("claude: no edit is waiting");
        return;
    };
    if mcp::show(proposal) {
        panels::focus_panel(None);
    }
}

/// Switch between auto mode and asking first. Edits follow the new mode at
/// once. Claude Code's permission mode is fixed when it starts, so it's
/// stopped (now, or after the reply it's working on) and the next message
/// starts it again in the new mode, carrying on the same conversation.
fn switch_mode(state: &mut State) {
    state.auto = !state.auto;
    let note = if state.auto {
        "Auto mode: edits are made and saved without asking, and Claude Code decides which tools are safe to use."
    } else {
        "Asking first: every edit and tool use waits for y or n."
    };
    state.transcript.push(Entry::Note(note.to_string()));
    ed::message(&format!("claude: {}", if state.auto { "auto mode" } else { "asking first" }));
    if state.busy {
        state.restart_after_reply = true;
    } else {
        stop_for_restart(state);
    }
}

/// Stop Claude Code quietly so the next message starts it again with the
/// current settings. The conversation is resumed, so nothing is lost.
fn stop_for_restart(state: &mut State) {
    state.restart_after_reply = false;
    if let Some(claude) = state.claude {
        state.stopping = true;
        process::kill(claude);
    }
}

/// Send the last message again: after stopping a reply, say.
fn retry(state: &mut State) {
    match state.last_prompt.clone() {
        Some(prompt) if !state.busy => send(state, prompt),
        Some(_) => ed::message("claude: still working; c stops it"),
        None => ed::message("claude: nothing sent yet"),
    }
}

/// Start whatever isn't running: first the bridge, then (once it has said
/// where its config is) Claude Code.
fn start(state: &mut State) {
    if state.bridge.is_none() {
        let bridge = Command {
            program: "arrow".to_string(),
            args: vec!["mcp-bridge".to_string(), "serve".to_string()],
            cwd: None,
            env: Vec::new(),
        };
        match process::spawn(&bridge) {
            Ok(id) => state.bridge = Some(id),
            Err(error) => state.transcript.push(Entry::Error(format!("can't start Arrow's MCP bridge: {error}"))),
        }
        return;
    }
    if state.claude.is_none() && state.config.is_some() {
        start_claude(state);
    }
}

fn start_claude(state: &mut State) {
    let Some(config) = state.config.clone() else {
        return;
    };
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--mcp-config",
        &config,
        "--permission-prompt-tool",
        "mcp__arrow__approve",
        // Files change through `propose_edit`, where the user sees them.
        "--disallowedTools",
        "Edit",
        "Write",
        "MultiEdit",
        "NotebookEdit",
        // Reading needs no asking.
        "--allowedTools",
        "mcp__arrow__get_selection",
        "mcp__arrow__get_open_buffers",
        "mcp__arrow__get_buffer",
        "mcp__arrow__propose_edit",
        "Read",
        "Grep",
        "Glob",
        "LS",
    ]
    .iter()
    .map(|arg| arg.to_string())
    .collect();
    if state.auto {
        // Claude Code's own auto mode: it decides which tool uses are safe
        // to run without asking. What it still wants checked comes to
        // `approve`, and so to the panel, as before.
        args.extend(["--permission-mode".to_string(), "auto".to_string()]);
    }
    let edits = if state.auto { AUTO_EDITS } else { ASKED_EDITS };
    args.extend(["--append-system-prompt".to_string(), format!("{SYSTEM_PROMPT} {edits}")]);
    if let Some(session) = &state.session {
        args.extend(["--resume".to_string(), session.clone()]);
    }
    let command = Command {
        program: state.program.clone(),
        args,
        cwd: None,
        // An edit waits for the user, who may take a while.
        env: vec![("MCP_TOOL_TIMEOUT".to_string(), "86400000".to_string())],
    };
    match process::spawn(&command) {
        Ok(id) => {
            state.claude = Some(id);
            state.stderr.clear();
            for prompt in std::mem::take(&mut state.waiting) {
                write_prompt(state, &prompt);
            }
        }
        Err(error) => {
            state.waiting.clear();
            state.transcript.push(Entry::Error(format!(
                "can't start Claude Code (`{}`): {error}. Install it so `claude` is on the PATH, or point \
                 `:claude-program` at it and allow that path in your config plugin.",
                state.program
            )));
        }
    }
}

/// Send what the user typed, with a line saying where they are.
fn send(state: &mut State, text: String) {
    state.last_prompt = Some(text.clone());
    state.transcript.push(Entry::You(text.clone()));
    let prompt = format!("{}{text}", context());
    if state.claude.is_some() {
        write_prompt(state, &prompt);
    } else {
        state.waiting.push(prompt);
        start(state);
    }
}

fn write_prompt(state: &mut State, prompt: &str) {
    let Some(claude) = state.claude else {
        return;
    };
    let message = json!({
        "type": "user",
        "message": {"role": "user", "content": [{"type": "text", "text": prompt}]},
    });
    match process::write(claude, format!("{message}\n").as_bytes()) {
        Ok(()) => state.busy = true,
        Err(error) => state.transcript.push(Entry::Error(format!("can't reach Claude Code: {error}"))),
    }
}

/// Where the user is: the file, and the lines selected if more than a
/// character is.
fn context() -> String {
    let name = ed::get_buffer_name();
    let selection = ed::get_selection();
    let (start, end) = (selection.anchor.min(selection.cursor), selection.anchor.max(selection.cursor));
    if end > start {
        let (first, last) = (ed::line_index(start) + 1, ed::line_index(end) + 1);
        format!("[Arrow: the user is in `{name}` with lines {first}-{last} selected; get_selection gives the text.]\n\n")
    } else {
        format!("[Arrow: the user is in `{name}`.]\n\n")
    }
}

fn cancel(state: &mut State) {
    if let Some(claude) = state.claude {
        if state.busy {
            state.stopping = true;
            process::kill(claude);
            state.transcript.push(Entry::Note("Stopped.".to_string()));
        }
    }
    state.busy = false;
}

fn new_conversation(state: &mut State) {
    if let Some(claude) = state.claude.take() {
        state.stopping = true;
        process::kill(claude);
    }
    for pending in std::mem::take(&mut state.pending) {
        if let Pending::Edit(proposal) = pending {
            mcp::finish_edit(state, proposal, false);
        }
    }
    state.session = None;
    state.busy = false;
    state.transcript.clear();
    state.claude_out.clear();
}

/// Accept or reject the first thing waiting for the user.
fn resolve(state: &mut State, accept: bool) {
    match state.pending.pop_front() {
        Some(Pending::Approval { id, input, .. }) => mcp::answer_approval(state, &id, input, accept),
        Some(Pending::Edit(proposal)) => mcp::finish_edit(state, proposal, accept),
        None => ed::message("claude: nothing is waiting for you"),
    }
}

fn ui_event(state: &mut State, ui: UiEvent) {
    match (ui.widget.as_str(), ui.action) {
        (PROMPT, UiAction::Submitted(text)) if !text.trim().is_empty() => send(state, text.trim().to_string()),
        (_, UiAction::Closed) => state.panel = None,
        _ => {}
    }
}

/// Whole lines from `buffer` once `data` is added; the rest stays for later.
/// Output arrives in chunks of any size, split anywhere.
fn lines(buffer: &mut Vec<u8>, data: &[u8]) -> Vec<String> {
    buffer.extend_from_slice(data);
    let Some(last) = buffer.iter().rposition(|&b| b == b'\n') else {
        return Vec::new();
    };
    let rest = buffer.split_off(last + 1);
    let done = std::mem::replace(buffer, rest);
    String::from_utf8_lossy(&done)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect()
}

fn process_output(state: &mut State, output: ProcessOutput) {
    if Some(output.id) == state.bridge && output.stream == OutputStream::Stdout {
        for line in lines(&mut state.bridge_out, &output.data) {
            if state.config.is_none() {
                // The bridge's first line: where it wrote Claude Code's config.
                let ready: Value = serde_json::from_str(&line).unwrap_or_default();
                if let Some(config) = ready["config"].as_str() {
                    state.config = Some(config.to_string());
                    start_claude(state);
                }
            } else {
                mcp::handle(state, &line);
            }
        }
    } else if Some(output.id) == state.claude {
        match output.stream {
            OutputStream::Stdout => {
                for line in lines(&mut state.claude_out, &output.data) {
                    claude_said(state, &line);
                }
            }
            OutputStream::Stderr => {
                state.stderr.push_str(&String::from_utf8_lossy(&output.data));
                if state.stderr.len() > STDERR_KEPT {
                    let cut = state.stderr.len() - STDERR_KEPT;
                    let cut = (cut..state.stderr.len()).find(|&i| state.stderr.is_char_boundary(i)).unwrap_or(0);
                    state.stderr.drain(..cut);
                }
            }
        }
    }
}

/// One JSON line of Claude Code's output.
fn claude_said(state: &mut State, line: &str) {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return;
    };
    match message["type"].as_str() {
        Some("system") if message["subtype"] == "init" => {
            if let Some(session) = message["session_id"].as_str() {
                state.session = Some(session.to_string());
            }
            let servers = message["mcp_servers"].as_array().cloned().unwrap_or_default();
            for server in servers.iter().filter(|s| s["name"] == "arrow") {
                if server["status"] != "connected" {
                    let status = server["status"].as_str().unwrap_or("unknown");
                    state.transcript.push(Entry::Error(format!(
                        "Claude Code couldn't reach Arrow's MCP server ({status}), so it can't see or edit your buffers."
                    )));
                }
            }
        }
        Some("assistant") => {
            for part in message["message"]["content"].as_array().into_iter().flatten() {
                match part["type"].as_str() {
                    Some("text") => {
                        if let Some(text) = part["text"].as_str().filter(|t| !t.trim().is_empty()) {
                            state.transcript.push(Entry::Claude(text.trim().to_string()));
                        }
                    }
                    Some("tool_use") => {
                        let name = part["name"].as_str().unwrap_or("tool");
                        state.transcript.push(Entry::Tool(summary(name, &part["input"])));
                    }
                    _ => {}
                }
            }
        }
        Some("user") => {
            // Tool results: only failures are worth showing.
            for part in message["message"]["content"].as_array().into_iter().flatten() {
                if part["type"] == "tool_result" && part["is_error"] == true {
                    let text = match &part["content"] {
                        Value::String(text) => text.clone(),
                        content => content[0]["text"].as_str().unwrap_or_default().to_string(),
                    };
                    let first = text.lines().next().unwrap_or("failed").to_string();
                    state.transcript.push(Entry::Note(format!("↳ {first}")));
                }
            }
        }
        Some("result") => {
            state.busy = false;
            if message["is_error"] == true {
                let why = message["result"].as_str().or(message["subtype"].as_str()).unwrap_or("error");
                state.transcript.push(Entry::Error(why.to_string()));
            }
            // The mode was switched during the reply: restart in it now.
            if state.restart_after_reply {
                stop_for_restart(state);
            }
        }
        _ => {}
    }
}

/// A tool use in a few words: `Bash: cargo test`, `Read: src/main.rs`.
fn summary(name: &str, input: &Value) -> String {
    let name = name.strip_prefix("mcp__arrow__").unwrap_or(name);
    let detail = ["command", "file_path", "file", "path", "pattern", "query", "name", "url"]
        .iter()
        .find_map(|key| input[*key].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let json = input.to_string();
            if json == "{}" || json == "null" { String::new() } else { json }
        });
    let detail: String = detail.chars().take(120).collect();
    if detail.is_empty() { name.to_string() } else { format!("{name}: {detail}") }
}

fn process_exited(state: &mut State, exit: ProcessExit) {
    if Some(exit.id) == state.claude {
        state.claude = None;
        state.claude_out.clear();
        state.busy = false;
        if !std::mem::take(&mut state.stopping) && exit.code != Some(0) {
            let code = exit.code.map_or("killed".to_string(), |code| format!("exit code {code}"));
            let stderr = state.stderr.trim();
            let detail = if stderr.is_empty() { String::new() } else { format!(": {stderr}") };
            state.transcript.push(Entry::Error(format!("Claude Code stopped ({code}){detail}")));
        }
        // Its requests went with it; edits stay for the user to decide.
        state.pending.retain(|p| matches!(p, Pending::Edit(_)));
        state.opening = None;
    } else if Some(exit.id) == state.bridge {
        state.bridge = None;
        state.bridge_out.clear();
        state.config = None;
        state.transcript.push(Entry::Error("Arrow's MCP bridge stopped; it restarts with the next prompt.".to_string()));
    }
}

/// Show the state of things: the panel, and the status bar.
fn redraw(state: &mut State) {
    if let Some(panel) = state.panel
        && !panels::set_panel_content(panel, &view::content(state))
    {
        state.panel = None;
    }
    let (text, role) = if !state.pending.is_empty() {
        ("claude: waiting for you".to_string(), Role::Warning)
    } else if state.busy {
        ("claude: working…".to_string(), Role::Accent)
    } else if state.claude.is_some() {
        let name = if state.auto { "claude (auto)" } else { "claude" };
        match state.accepted {
            0 => (name.to_string(), Role::Muted),
            1 => (format!("{name}: 1 edit"), Role::Muted),
            n => (format!("{name}: {n} edits"), Role::Muted),
        }
    } else {
        status::remove_segment("claude");
        return;
    };
    status::set_segment(&Segment {
        id: "claude".to_string(),
        text: vec![span(&text, role)],
        side: Side::Right,
        // Inside the selections (60), so it goes first when space is short.
        priority: 50,
        buffer: None,
        on_click: Some("claude".to_string()),
    });
}

pub(crate) fn span(text: &str, role: Role) -> StyledSpan {
    StyledSpan {
        text: text.to_string(),
        role,
        bold: false,
        italic: false,
        monospace: false,
        strikethrough: false,
        link: None,
    }
}
