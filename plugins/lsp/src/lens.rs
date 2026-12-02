//! Code lenses, as in Lapce: commands a server attaches to lines ("▶ Run",
//! "▶ Run Test", "3 implementations"). Lines with lenses get a gutter sign
//! and their titles after the line; `lsp-code-lens` runs the cursor line's
//! lens (or picks one from a menu), and rust-analyzer's runnables run in the
//! terminal.
//!
//! Lenses are asked for with the inlay hints, after a pause in typing. Those
//! the server sends without a command are resolved (`codeLens/resolve`), and
//! the answers drawn together once they've stopped coming (the `lens` timer).

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use crate::arrow::plugin::decorations::{self, LineStyle, LineText};
use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::registry as reg;
use crate::arrow::plugin::types::{Menu, MenuItem, Role};
use crate::arrow::plugin::ui;
use crate::features;
use crate::server::Pending;
use crate::text;
use crate::{Lsp, current};

pub const LAYER: &str = "lsp-lens";
/// Resolve at most this many lenses per answer.
const MAX_RESOLVE: usize = 300;

#[derive(Default)]
pub struct State {
    by_uri: HashMap<String, Lenses>,
    /// Counts `codeLens` answers, so resolves for an older one are dropped.
    generation: u64,
    /// The menu's lenses, and their server.
    menu: Vec<Value>,
    menu_server: usize,
}

struct Lenses {
    server: usize,
    generation: u64,
    found: Vec<Value>,
}

/// The line a lens is on, from 0.
fn line_of(lens: &Value) -> u64 {
    lens["range"]["start"]["line"].as_u64().unwrap_or(0)
}

/// A resolved lens's title.
fn title(lens: &Value) -> Option<&str> {
    lens["command"]["title"].as_str().map(str::trim).filter(|t| !t.is_empty())
}

pub fn forget(lsp: &mut Lsp) {
    lsp.lens.by_uri.clear();
    decorations::clear_layer(LAYER);
}

/// Ask for the current buffer's lenses (or hide them, if they're off).
pub fn request(lsp: &mut Lsp) {
    if !lsp.code_lens {
        decorations::clear_layer(LAYER);
        return features::redraw_inlay_hints(lsp);
    }
    let Some((n, uri, _)) = current(lsp) else {
        return;
    };
    let server = &mut lsp.servers[n];
    if !server.ready || !server.has("codeLensProvider") {
        return;
    }
    server.request("textDocument/codeLens", json!({"textDocument": {"uri": uri}}), Pending::CodeLens(uri));
}

/// The lenses came: keep them, resolve those without a command, show them.
pub fn answered(lsp: &mut Lsp, n: usize, uri: String, result: Value) {
    let mut found = result.as_array().cloned().unwrap_or_default();
    found.sort_by_key(line_of);
    lsp.lens.generation += 1;
    let generation = lsp.lens.generation;
    if let Some(server) = lsp.servers.get_mut(n)
        && server.capabilities["codeLensProvider"]["resolveProvider"] == true
    {
        let unresolved = found.iter().enumerate().filter(|(_, lens)| !lens["command"].is_object()).take(MAX_RESOLVE);
        for (index, lens) in unresolved {
            let pending = Pending::CodeLensResolve { uri: uri.clone(), index, generation };
            server.request("codeLens/resolve", lens.clone(), pending);
        }
    }
    lsp.lens.by_uri.insert(uri, Lenses { server: n, generation, found });
    show(lsp);
    features::redraw_inlay_hints(lsp);
}

/// A lens was resolved: keep it, and draw once the answers stop coming.
pub fn resolved(lsp: &mut Lsp, uri: &str, index: usize, generation: u64, result: Value) {
    let Some(lenses) = lsp.lens.by_uri.get_mut(uri).filter(|l| l.generation == generation) else {
        return;
    };
    if let Some(lens) = lenses.found.get_mut(index)
        && result.is_object()
    {
        *lens = result;
        reg::set_timer("lens", 50);
    }
}

/// Lines (from 0) of a document that show lenses, which inlay hints leave
/// alone.
pub fn lines(lsp: &Lsp, uri: &str) -> Vec<u64> {
    if !lsp.code_lens {
        return Vec::new();
    }
    lsp.lens.by_uri.get(uri).map(|l| l.found.iter().map(line_of).collect()).unwrap_or_default()
}

/// Draw the current buffer's lenses: a sign, and their titles after the
/// line. Lines with a diagnostic keep its sign and message instead.
pub fn show(lsp: &mut Lsp) {
    let uri = text::uri(&lsp.root, &ed::get_buffer_name());
    let Some(lenses) = lsp.lens.by_uri.get(&uri).filter(|_| lsp.code_lens) else {
        return decorations::clear_layer(LAYER);
    };
    let busy: Vec<u64> =
        lsp.diagnostics.get(&uri).into_iter().flatten().filter_map(|d| d["range"]["start"]["line"].as_u64()).collect();
    let mut by_line: BTreeMap<u64, Vec<&str>> = BTreeMap::new();
    for lens in &lenses.found {
        let line = line_of(lens);
        if busy.contains(&line) {
            continue;
        }
        let titles = by_line.entry(line).or_default();
        titles.extend(title(lens));
    }
    let starts = text::line_starts(&ed::slice(0, ed::len()));
    let styles: Vec<LineStyle> = by_line
        .into_iter()
        .filter_map(|(line, titles)| {
            Some(LineStyle {
                at: *starts.get(line as usize)? as u32,
                scale: 100,
                code_background: false,
                sign: Some(LineText { text: "▸".to_string(), role: Role::Accent }),
                after: (!titles.is_empty()).then(|| LineText { text: titles.join(" | "), role: Role::Muted }),
            })
        })
        .collect();
    decorations::set_layer(LAYER, &[], &styles);
}

/// `lsp-code-lens`: run the cursor line's lens, choose among its lenses, or,
/// on a line without any, choose among the file's.
pub fn menu(lsp: &mut Lsp) {
    let uri = text::uri(&lsp.root, &ed::get_buffer_name());
    let Some(lenses) = lsp.lens.by_uri.get(&uri) else {
        return ed::message("no code lenses in this file");
    };
    let cursor_line = u64::from(ed::line_index(ed::get_selection().cursor));
    let usable: Vec<&Value> = lenses.found.iter().filter(|lens| title(lens).is_some()).collect();
    let here: Vec<&Value> = usable.iter().copied().filter(|lens| line_of(lens) == cursor_line).collect();
    let chosen = if here.is_empty() { usable } else { here };
    if chosen.is_empty() {
        return ed::message("no code lenses in this file");
    }
    let one_here = chosen.len() == 1 && line_of(chosen[0]) == cursor_line;
    let items: Vec<MenuItem> = chosen
        .iter()
        .enumerate()
        .map(|(index, lens)| MenuItem {
            label: title(lens).unwrap_or_default().to_string(),
            value: index.to_string(),
            annotation: format!("line {}", line_of(lens) + 1),
            detail: String::new(),
        })
        .collect();
    lsp.lens.menu = chosen.into_iter().cloned().collect();
    lsp.lens.menu_server = lenses.server;
    if one_here {
        return run(lsp, "0");
    }
    ui::open_menu(&Menu { prompt: "code lens".to_string(), input: String::new(), items, on_select: "lsp-code-lens-run".to_string() });
}

/// `lsp-code-lens-run`: carry out the menu's lens number `index`.
pub fn run(lsp: &mut Lsp, index: &str) {
    let Some(lens) = index.parse::<usize>().ok().and_then(|n| lsp.lens.menu.get(n)).cloned() else {
        return;
    };
    let command = &lens["command"];
    let name = command["command"].as_str().unwrap_or_default();
    let args = command["arguments"].as_array().cloned().unwrap_or_default();
    match name {
        // rust-analyzer's "▶ Run" and "▶ Run Test": in the terminal, as in
        // Lapce.
        "rust-analyzer.runSingle" => {
            let windows = lsp.root.contains('\\');
            match args.first().and_then(|runnable| runnable_line(runnable, &lsp.root, windows)) {
                Some(line) => {
                    ed::run_command("terminal", Some(&line));
                }
                None => ed::message("Arrow can't run this kind of runnable"),
            }
        }
        // (uri, position, locations): "3 implementations", "5 references".
        "rust-analyzer.showReferences" | "editor.action.showReferences" => {
            let places = features::locations(lsp, args.get(2).unwrap_or(&Value::Null));
            if places.is_empty() {
                return ed::message("none found");
            }
            features::places_list(lsp, title(&lens).unwrap_or("references"), places);
        }
        "rust-analyzer.gotoLocation" => {
            if let Some((place, _)) = args.first().and_then(|at| features::locations(lsp, at).pop()) {
                ed::run_command("open-file", Some(&place));
            }
        }
        "" => ed::message("this lens has no command"),
        // Anything else the server says it can carry out itself.
        _ => {
            let Some(server) = lsp.servers.get_mut(lsp.lens.menu_server) else {
                return;
            };
            let offered = server.capabilities["executeCommandProvider"]["commands"]
                .as_array()
                .is_some_and(|commands| commands.iter().any(|c| c == name));
            if !offered {
                return ed::message(&format!("Arrow can't run `{name}`"));
            }
            let params = json!({"command": name, "arguments": command["arguments"]});
            server.request("workspace/executeCommand", params, Pending::Ignore);
        }
    }
}

/// A rust-analyzer `Runnable` as a shell command line: `cargo test --package
/// arrow -- tests::it --exact`, with a `cd` first if it runs somewhere other
/// than the project's root.
pub fn runnable_line(runnable: &Value, root: &str, windows: bool) -> Option<String> {
    let strings = |value: &Value| -> Vec<String> {
        value.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect()
    };
    let args = &runnable["args"];
    let (program, mut words, cwd) = match runnable["kind"].as_str()? {
        "cargo" => {
            let program = args["overrideCargo"].as_str().filter(|p| !p.is_empty()).unwrap_or("cargo").to_string();
            let mut words = strings(&args["cargoArgs"]);
            // Older rust-analyzers.
            words.extend(strings(&args["cargoExtraArgs"]));
            let executable = strings(&args["executableArgs"]);
            if !executable.is_empty() {
                words.push("--".to_string());
                words.extend(executable);
            }
            (program, words, args["cwd"].as_str().or(args["workspaceRoot"].as_str()))
        }
        "shell" => (args["program"].as_str()?.to_string(), strings(&args["args"]), args["cwd"].as_str()),
        _ => return None,
    };
    words.insert(0, program);
    let line = words.iter().map(|word| quote(word, windows)).collect::<Vec<_>>().join(" ");
    let normal = |dir: &str| dir.replace('\\', "/").trim_end_matches('/').to_lowercase();
    match cwd.filter(|cwd| normal(cwd) != normal(root)) {
        Some(cwd) => Some(format!("cd {}; {line}", quote(cwd, windows))),
        None => Some(line),
    }
}

/// A word as the shell should see it: single quotes unless it's plain.
/// PowerShell doubles a quote inside them; POSIX shells close and reopen.
fn quote(word: &str, windows: bool) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:=@+,\\".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_string();
    }
    let inner = if windows { word.replace('\'', "''") } else { word.replace('\'', r"'\''") };
    format!("'{inner}'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_runnable_becomes_a_cargo_command() {
        let runnable = json!({
            "label": "test tests::it",
            "kind": "cargo",
            "args": {
                "workspaceRoot": "C:\\work\\arrow",
                "cwd": "C:\\work\\arrow\\",
                "cargoArgs": ["test", "--package", "arrow", "--lib"],
                "executableArgs": ["session::tests::it", "--exact", "--show-output"],
            },
        });
        assert_eq!(
            runnable_line(&runnable, "C:\\work\\arrow", true).unwrap(),
            "cargo test --package arrow --lib -- session::tests::it --exact --show-output"
        );
    }

    #[test]
    fn elsewhere_it_changes_directory_and_quotes_what_needs_it() {
        let runnable = json!({
            "kind": "cargo",
            "args": {"cwd": "/work/my crate", "cargoArgs": ["run", "--bin", "it's"], "executableArgs": []},
        });
        assert_eq!(runnable_line(&runnable, "/work", false).unwrap(), r"cd '/work/my crate'; cargo run --bin 'it'\''s'");
        assert_eq!(quote("it's", true), "'it''s'");
        assert!(runnable_line(&json!({"kind": "other"}), "/work", false).is_none());
    }
}

