//! Language servers in Arrow, built from Arrow's own parts: diagnostics are
//! decorations, completion and code actions are menus, references and the
//! diagnostics list are key-driven lists, hover is a panel, signature help is
//! a status bar segment, inlay hints are text after the line, code lenses
//! are gutter signs and text after the line, run from a menu.
//!
//! rust-analyzer is set up by default. The config plugin can change or add
//! servers with `lsp-configure` and some JSON (merged with what's there;
//! `null` removes one), and must allow each program:
//!
//! ```ignore
//! config::allow_programs("lsp", &["haskell-language-server-wrapper".to_string()])?;
//! ed::run_command("lsp-configure", Some(r#"{
//!   "haskell": {"command": "haskell-language-server-wrapper", "args": ["--lsp"], "extensions": ["hs"]},
//!   "rust": {"command": "rust-analyzer", "extensions": ["rs"],
//!            "settings": {"rust-analyzer": {"check": {"command": "clippy"}}}}
//! }"#));
//! ```
//!
//! A server starts when a file with one of its extensions is opened. The
//! current buffer is sent to it whole after each pause in typing (LSP's
//! "full" sync), and its features are in the command menu (`:`; they aren't
//! bound to keys):
//!
//! | command | |
//! |---|---|
//! | `lsp-definition` / `lsp-references` | definition / references |
//! | `lsp-hover` | hover: the documentation, in a panel |
//! | `lsp-code-actions` | code actions (fixes, refactors) |
//! | `lsp-rename` | rename |
//! | `lsp-format` | format the file |
//! | `lsp-symbols` / `lsp-workspace-symbols` | symbols in this file / the project |
//! | `lsp-diagnostics` | every diagnostic, in a list |
//! | `lsp-next-diagnostic` / `lsp-previous-diagnostic` | next / previous diagnostic |
//! | `lsp-inlay-hints` | inlay hints on or off |
//! | `lsp-code-lens` | run a code lens (Run, Run Test, implementations) |
//! | `lsp-code-lens-toggle` | code lenses shown or not |
//! | `lsp-restart` | restart the servers |
//!
//! and `Ctrl-n` in insert mode completes. Signature help shows in the status
//! bar while typing a call's arguments.

mod features;
mod lens;
#[path = "../../markdown/src/render.rs"]
mod render;
mod server;
mod text;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{Hash, Hasher};

use serde_json::{Value, json};

wit_bindgen::generate!({
    world: "plugin",
    path: "../../wit",
});

use arrow::plugin::editor as ed;
use arrow::plugin::registry as reg;
use arrow::plugin::status as bar;
use arrow::plugin::syntax;
use arrow::plugin::types::{EventKind, Role, StyledSpan};
use server::{Pending, Server, ServerConfig};

/// Wait this long after the last change before sending the text.
const SYNC_MS: u32 = 150;

pub(crate) struct Lsp {
    pub configs: BTreeMap<String, ServerConfig>,
    pub servers: Vec<Server>,
    /// The working directory, as a `file://` URI and as a path.
    pub root_uri: String,
    pub root: String,
    /// Diagnostics by document URI, as the server sent them.
    pub diagnostics: HashMap<String, Vec<Value>>,
    pub inlay_hints: bool,
    pub code_lens: bool,
    pub auto_complete: bool,
    /// The buffer last synced, to notice switches.
    buffer: Option<u32>,
    /// Buffers open last time we looked, by id: their URI.
    known: HashMap<u32, String>,
    pub ui: features::Ui,
    pub lens: lens::State,
}

thread_local! {
    static LSP: RefCell<Lsp> = RefCell::new(Lsp {
        configs: BTreeMap::from([("rust".to_string(), ServerConfig::rust())]),
        servers: Vec::new(),
        root_uri: String::new(),
        root: String::new(),
        diagnostics: HashMap::new(),
        inlay_hints: true,
        code_lens: true,
        auto_complete: false,
        buffer: None,
        known: HashMap::new(),
        ui: features::Ui::default(),
        lens: lens::State::default(),
    });
}

fn with<R>(f: impl FnOnce(&mut Lsp) -> R) -> R {
    LSP.with_borrow_mut(f)
}

/// (command, description), for the command menu.
const COMMANDS: &[(&str, &str)] = &[
    ("lsp-definition", "Go to the definition of what's under the cursor"),
    ("lsp-references", "List the references to what's under the cursor"),
    ("lsp-hover", "Show the documentation of what's under the cursor"),
    ("lsp-code-actions", "Fixes and refactors for the cursor's line"),
    ("lsp-rename", "Rename what's under the cursor, everywhere"),
    ("lsp-format", "Format the file"),
    ("lsp-symbols", "Go to a symbol in this file"),
    ("lsp-workspace-symbols", "Go to a symbol in the project"),
    ("lsp-diagnostics", "List every diagnostic"),
    ("lsp-next-diagnostic", "Go to the next diagnostic in this file"),
    ("lsp-previous-diagnostic", "Go to the previous diagnostic in this file"),
    ("lsp-inlay-hints", "Show inlay hints (types, parameter names) or not"),
    ("lsp-code-lens", "Run a code lens (Run, Run Test, implementations) on the cursor's line"),
    ("lsp-code-lens-toggle", "Show code lenses or not"),
    ("lsp-restart", "Restart the language servers"),
];

struct Plugin;

impl Guest for Plugin {
    fn init() {
        for (command, description) in COMMANDS {
            reg::register_command(command, description, false);
        }
        let others = [
            ("lsp-complete", "Complete the word before the cursor"),
            ("lsp-complete-apply", "Insert a completion (from the completion menu)"),
            ("lsp-code-action-apply", "Apply a code action (from the code actions menu)"),
            ("lsp-symbol-goto", "Go to a symbol (from the symbols menu)"),
            ("lsp-code-lens-run", "Run a code lens (from the code lens menu)"),
            ("lsp-configure", "Change or add language servers, as JSON (for the config plugin)"),
        ];
        for (command, description) in others {
            reg::register_command(command, description, false);
        }
        let _ = reg::bind_key("insert", "<c-n>", "lsp-complete");
        for kind in [
            EventKind::Startup,
            EventKind::BufferChanged,
            EventKind::SelectionChanged,
            EventKind::ModeChanged,
            EventKind::CommandExecuted,
        ] {
            reg::subscribe(kind);
        }
    }

    fn run_command(name: String, arg: Option<String>) {
        with(|lsp| {
            let arg = arg.unwrap_or_default();
            match name.as_str() {
                "lsp-configure" => configure(lsp, &arg),
                "lsp-restart" => restart(lsp),
                "lsp-inlay-hints" => {
                    lsp.inlay_hints = !lsp.inlay_hints;
                    features::request_inlay_hints(lsp);
                    ed::message(if lsp.inlay_hints { "inlay hints on" } else { "inlay hints off" });
                }
                "lsp-code-lens-toggle" => {
                    lsp.code_lens = !lsp.code_lens;
                    lens::request(lsp);
                    ed::message(if lsp.code_lens { "code lenses on" } else { "code lenses off" });
                }
                _ => features::command(lsp, &name, &arg),
            }
            update_segment(lsp);
        });
    }

    fn on_event(event: Event) {
        with(|lsp| {
            match event {
                Event::Startup => {
                    lsp.root = ed::working_dir();
                    lsp.root_uri = text::uri(&lsp.root, "").trim_end_matches('/').to_string();
                    sync(lsp);
                }
                Event::BufferChanged => {
                    reg::set_timer("sync", SYNC_MS);
                    features::typed(lsp);
                }
                Event::SelectionChanged(_) => reg::set_timer("highlight", 300),
                Event::ModeChanged(mode) => {
                    if mode != "insert" {
                        features::clear_signature();
                    }
                }
                Event::CommandExecuted(name) => {
                    if name == "write" {
                        saved(lsp);
                    }
                    if name == "open-file" {
                        features::opened(lsp);
                    }
                    if lsp.buffer != Some(ed::get_buffer_id()) {
                        sync(lsp);
                    }
                    closed(lsp);
                }
                Event::Timer(name) => match name.as_str() {
                    "sync" => {
                        sync(lsp);
                        reg::set_timer("inlay", 400);
                    }
                    "inlay" => {
                        features::request_inlay_hints(lsp);
                        lens::request(lsp);
                    }
                    "lens" => lens::show(lsp),
                    "highlight" => features::request_highlights(lsp),
                    "signature" => features::request_signature(lsp),
                    "complete" => features::command(lsp, "lsp-complete", ""),
                    _ => {}
                },
                Event::ProcessOutput(output) => {
                    let Some(n) = lsp.servers.iter().position(|s| s.process == output.id) else {
                        return;
                    };
                    // Servers log to stderr; only stdout is the conversation.
                    if output.stream == arrow::plugin::types::OutputStream::Stdout {
                        for message in lsp.servers[n].read(&output.data) {
                            handle(lsp, n, message);
                        }
                    }
                }
                Event::ProcessExited(exit) => {
                    if let Some(n) = lsp.servers.iter().position(|s| s.process == exit.id) {
                        let server = lsp.servers.remove(n);
                        ed::message(&format!("{} stopped; it starts again when needed", server.config.command));
                        lsp.buffer = None;
                    }
                }
                Event::Ui(ui) => features::ui_event(lsp, ui),
                // For events added to the API later.
                #[allow(unreachable_patterns)]
                _ => {}
            }
            update_segment(lsp);
        });
    }
}

export!(Plugin);

/// Merge the config plugin's JSON into the servers' configuration.
fn configure(lsp: &mut Lsp, json: &str) {
    let Ok(Value::Object(servers)) = serde_json::from_str::<Value>(json) else {
        return ed::message("lsp-configure: give a JSON object of servers, by name");
    };
    for (name, value) in servers {
        match name.as_str() {
            // Options rather than servers.
            "inlay_hints" => lsp.inlay_hints = value.as_bool().unwrap_or(true),
            "code_lens" => lsp.code_lens = value.as_bool().unwrap_or(true),
            "auto_complete" => lsp.auto_complete = value.as_bool().unwrap_or(false),
            _ if value.is_null() => {
                lsp.configs.remove(&name);
            }
            _ => match ServerConfig::parse(&name, &value) {
                Some(config) => {
                    lsp.configs.insert(name, config);
                }
                None => ed::message(&format!("lsp-configure: `{name}` needs a \"command\"")),
            },
        }
    }
}

fn restart(lsp: &mut Lsp) {
    for server in lsp.servers.drain(..) {
        arrow::plugin::process::kill(server.process);
    }
    lsp.diagnostics.clear();
    lens::forget(lsp);
    lsp.buffer = None;
    features::clear_decorations();
    sync(lsp);
    ed::message("restarting the language servers");
}

/// The configuration for a buffer name, by its extension.
fn config_for(lsp: &Lsp, name: &str) -> Option<(String, ServerConfig)> {
    let extension = name.rsplit_once('.')?.1;
    lsp.configs
        .iter()
        .find(|(_, config)| config.extensions.iter().any(|e| e.eq_ignore_ascii_case(extension)))
        .map(|(name, config)| (name.clone(), config.clone()))
}

/// The current buffer, as a server sees it: (server, URI, text). Starts the
/// server and sends the text first, so positions in a request match.
pub(crate) fn current(lsp: &mut Lsp) -> Option<(usize, String, String)> {
    let name = ed::get_buffer_name();
    if name.starts_with('*') && name.ends_with('*') {
        return None;
    }
    let (server_name, config) = config_for(lsp, &name)?;
    let n = match lsp.servers.iter().position(|s| s.name == server_name) {
        Some(n) => n,
        None => match Server::start(&server_name, &config, &lsp.root_uri) {
            Ok(server) => {
                lsp.servers.push(server);
                lsp.servers.len() - 1
            }
            Err(error) => {
                ed::message(&format!("can't start {}: {error}", config.command));
                // Don't try again on every key.
                lsp.configs.remove(&server_name);
                return None;
            }
        },
    };
    let uri = text::uri(&lsp.root, &name);
    let text = ed::slice(0, ed::len());
    let hash = {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        hasher.finish()
    };
    let server = &mut lsp.servers[n];
    match server.open.get(&uri).copied() {
        None => {
            let language = syntax::language().unwrap_or_else(|| server.config.language_id.clone());
            let document = json!({"uri": uri, "languageId": language, "version": 1, "text": text});
            server.notify("textDocument/didOpen", json!({"textDocument": document}));
            server.open.insert(uri.clone(), (1, hash));
        }
        Some((version, sent)) if sent != hash => {
            let params = json!({
                "textDocument": {"uri": uri, "version": version + 1},
                "contentChanges": [{"text": text}],
            });
            server.notify("textDocument/didChange", params);
            server.open.insert(uri.clone(), (version + 1, hash));
        }
        Some(_) => {}
    }
    lsp.known.insert(ed::get_buffer_id(), uri.clone());
    Some((n, uri, text))
}

/// Send the current buffer, and show its diagnostics.
fn sync(lsp: &mut Lsp) {
    let switched = lsp.buffer != Some(ed::get_buffer_id());
    lsp.buffer = Some(ed::get_buffer_id());
    if current(lsp).is_some() && switched {
        features::show_diagnostics(lsp);
        reg::set_timer("inlay", 300);
    }
}

fn saved(lsp: &mut Lsp) {
    let uri = text::uri(&lsp.root, &ed::get_buffer_name());
    for server in lsp.servers.iter_mut().filter(|s| s.open.contains_key(&uri)) {
        server.notify("textDocument/didSave", json!({"textDocument": {"uri": uri}}));
    }
}

/// Tell servers about buffers that have been closed.
fn closed(lsp: &mut Lsp) {
    let open: Vec<u32> = ed::list_buffers().iter().map(|b| b.id).collect();
    let gone: Vec<u32> = lsp.known.keys().filter(|id| !open.contains(id)).copied().collect();
    for id in gone {
        let Some(uri) = lsp.known.remove(&id) else {
            continue;
        };
        for server in lsp.servers.iter_mut().filter(|s| s.open.contains_key(&uri)) {
            server.open.remove(&uri);
            server.notify("textDocument/didClose", json!({"textDocument": {"uri": uri}}));
        }
    }
}

/// A message from server `n`.
fn handle(lsp: &mut Lsp, n: usize, message: Value) {
    let method = message["method"].as_str().map(str::to_string);
    let id = message.get("id").cloned();
    match (method, id) {
        // A request from the server.
        (Some(method), Some(id)) => {
            let server = &mut lsp.servers[n];
            match method.as_str() {
                "workspace/configuration" => {
                    let answer = server.configuration(&message["params"]);
                    server.reply(id, answer);
                }
                "workspace/applyEdit" => {
                    lsp.servers[n].reply(id, json!({"applied": true}));
                    features::apply_workspace_edit(lsp, n, &message["params"]["edit"]);
                }
                "window/workDoneProgress/create" | "client/registerCapability" | "client/unregisterCapability"
                | "window/showMessageRequest" | "workspace/semanticTokens/refresh" | "workspace/inlayHint/refresh"
                | "workspace/diagnostic/refresh" => server.reply(id, Value::Null),
                "workspace/codeLens/refresh" => {
                    server.reply(id, Value::Null);
                    reg::set_timer("inlay", 100);
                }
                _ => server.reply_error(id, "not supported by Arrow"),
            }
        }
        // A notification.
        (Some(method), None) => match method.as_str() {
            "textDocument/publishDiagnostics" => {
                let params = &message["params"];
                let uri = params["uri"].as_str().unwrap_or_default().to_string();
                let found = params["diagnostics"].as_array().cloned().unwrap_or_default();
                lsp.diagnostics.insert(uri, found);
                features::show_diagnostics(lsp);
            }
            "$/progress" => progress(&mut lsp.servers[n], &message["params"]),
            "window/showMessage" => {
                if let Some(text) = message["params"]["message"].as_str() {
                    ed::message(&format!("{}: {text}", lsp.servers[n].config.command));
                }
            }
            _ => {}
        },
        // An answer.
        (None, Some(id)) => {
            let Some(id) = id.as_i64() else {
                return;
            };
            let Some(pending) = lsp.servers[n].pending.remove(&id) else {
                return;
            };
            if let Some(error) = message.get("error") {
                // Cancelled requests are routine; others are worth a word.
                if error["code"] != -32800 && error["code"] != -32801 {
                    ed::message(&format!("{}: {}", lsp.servers[n].config.command, error["message"].as_str().unwrap_or("error")));
                }
                return;
            }
            let result = message.get("result").cloned().unwrap_or(Value::Null);
            if let Pending::Initialize = pending {
                lsp.servers[n].initialized(&result);
            } else {
                features::answered(lsp, n, pending, result);
            }
        }
        (None, None) => {}
    }
}

/// `$/progress`: "indexing 40%", until it ends.
fn progress(server: &mut Server, params: &Value) {
    let token = params["token"].to_string();
    let value = &params["value"];
    match value["kind"].as_str() {
        Some("end") => {
            server.progress.remove(&token);
        }
        _ => {
            let entry = server.progress.entry(token).or_default();
            if let Some(title) = value["title"].as_str() {
                *entry = title.to_string();
            }
            let mut text = entry.split(" · ").next().unwrap_or_default().to_string();
            if let Some(message) = value["message"].as_str() {
                text.push_str(&format!(" · {message}"));
            }
            if let Some(percent) = value["percentage"].as_u64() {
                text.push_str(&format!(" {percent}%"));
            }
            *entry = text;
        }
    }
}

/// The status bar: what the servers are doing, or the current file's
/// errors and warnings.
fn update_segment(lsp: &Lsp) {
    let busy = lsp.servers.iter().find_map(|s| s.progress.values().next().map(|p| format!("{}: {p}", s.config.command)));
    let (text, role) = match busy {
        Some(busy) => (busy.chars().take(60).collect(), Role::Muted),
        None => {
            let uri = text::uri(&lsp.root, &ed::get_buffer_name());
            let found = lsp.diagnostics.get(&uri).map(Vec::as_slice).unwrap_or_default();
            let count = |severity: u64| found.iter().filter(|d| d["severity"].as_u64().unwrap_or(1) == severity).count();
            let (errors, warnings) = (count(1), count(2));
            if lsp.servers.is_empty() {
                return bar::remove_segment("lsp");
            }
            match (errors, warnings) {
                (0, 0) => ("✓".to_string(), Role::Success),
                (0, w) => (format!("W{w}"), Role::Warning),
                (e, 0) => (format!("E{e}"), Role::Error),
                (e, w) => (format!("E{e} W{w}"), Role::Error),
            }
        }
    };
    bar::set_segment(&bar::Segment {
        id: "lsp".to_string(),
        text: vec![span(&text, role)],
        side: bar::Side::Right,
        priority: 55,
        buffer: None,
        on_click: Some("lsp-diagnostics".to_string()),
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

/// Pending workspace edits for files that had to be opened first.
pub(crate) type Queue = VecDeque<(String, Vec<Value>, usize)>;
