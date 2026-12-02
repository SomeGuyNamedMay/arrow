//! Each LSP feature, shown with a part Arrow already has.

use serde_json::{Value, json};

use crate::arrow::plugin::decorations::{self, Decoration, LineStyle, LineText, Reveal};
use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::panels;
use crate::arrow::plugin::registry as reg;
use crate::arrow::plugin::status as bar;
use crate::arrow::plugin::types::{
    InputSpec, ListAction, ListItem, ListItemKind, ListView, Menu, MenuItem, PanelContent, PanelSpec, Placement, Role,
    Selection, StyledSpan, TextBlock, TextSize, UiAction, UiEvent, Widget, WidgetKind,
};
use crate::arrow::plugin::ui;
use crate::server::Pending;
use crate::text::{self, Edit, Lines};
use crate::{Lsp, Queue, current, span};

const DIAGNOSTICS: &str = "lsp-diagnostics";
const INLAY: &str = "lsp-inlay";
const HIGHLIGHT: &str = "lsp-highlight";

/// What the one-line box is asking for.
#[derive(Clone, Copy, PartialEq)]
enum Asking {
    Rename,
    WorkspaceSymbol,
}

/// The plugin's panels and menus, and what their choices refer to.
#[derive(Default)]
pub struct Ui {
    list: Option<u32>,
    hover: Option<u32>,
    input: Option<(u32, Option<Asking>)>,
    /// The completion menu's items, the characters they replace, and the
    /// server.
    completion: Vec<Value>,
    completion_range: (usize, usize),
    completion_server: usize,
    actions: Vec<Value>,
    actions_server: usize,
    /// Symbols in the menu: where each is, as a character index.
    symbols: Vec<usize>,
    /// Edits for files that are being opened first.
    queue: Queue,
    /// The buffer to come back to after editing other files.
    back_to: Option<u32>,
    /// The last inlay hints: (server, URI, answer), to draw again when code
    /// lenses take or give back lines.
    inlay: Option<(usize, String, Value)>,
}

pub fn command(lsp: &mut Lsp, name: &str, arg: &str) {
    match name {
        "lsp-diagnostics" => diagnostics_list(lsp),
        "lsp-next-diagnostic" => step_diagnostic(lsp, true),
        "lsp-previous-diagnostic" => step_diagnostic(lsp, false),
        "lsp-complete-apply" => apply_completion(lsp, arg),
        "lsp-code-action-apply" => apply_action(lsp, arg),
        "lsp-symbol-goto" => {
            if let Some(&at) = arg.parse::<usize>().ok().and_then(|n| lsp.ui.symbols.get(n)) {
                ed::set_selection(Selection { anchor: at as u32, cursor: at as u32 });
            }
        }
        "lsp-workspace-symbols" => ask(lsp, Asking::WorkspaceSymbol, "Symbols in the project matching:", ""),
        "lsp-code-lens" => crate::lens::menu(lsp),
        "lsp-code-lens-run" => crate::lens::run(lsp, arg),
        _ => request(lsp, name),
    }
}

/// A request about the cursor's position (or the file).
fn request(lsp: &mut Lsp, name: &str) {
    let Some((n, uri, text)) = current(lsp) else {
        return ed::message("no language server for this file");
    };
    let server = &lsp.servers[n];
    if !server.ready {
        return ed::message(&format!("{} is still starting", server.config.command));
    }
    let lines = Lines::new(&text, server.utf16);
    let selection = ed::get_selection();
    let cursor = selection.cursor as usize;
    let document = json!({"uri": uri});
    let at = json!({"textDocument": document, "position": lines.position(cursor)});
    let (method, params, pending, capability) = match name {
        "lsp-definition" => ("textDocument/definition", at, Pending::Definition, "definitionProvider"),
        "lsp-references" => {
            let mut params = at;
            params["context"] = json!({"includeDeclaration": true});
            ("textDocument/references", params, Pending::References, "referencesProvider")
        }
        "lsp-hover" => ("textDocument/hover", at, Pending::Hover, "hoverProvider"),
        "lsp-complete" => {
            let start = text::word_start(&lines, cursor);
            lsp.ui.completion_range = (start, cursor);
            let pending = Pending::Completion { start, end: cursor };
            ("textDocument/completion", at, pending, "completionProvider")
        }
        "lsp-code-actions" => {
            let (start, end) = (selection.anchor.min(selection.cursor) as usize, selection.anchor.max(selection.cursor) as usize + 1);
            let (first, last) = (lines.line_of(start), lines.line_of(end.saturating_sub(1)));
            let here: Vec<Value> = lsp
                .diagnostics
                .get(&uri)
                .into_iter()
                .flatten()
                .filter(|d| {
                    let line = d["range"]["start"]["line"].as_u64().unwrap_or(0) as usize;
                    (first..=last).contains(&line)
                })
                .cloned()
                .collect();
            let range = json!({"start": lines.position(start), "end": lines.position(end)});
            let params = json!({"textDocument": document, "range": range, "context": {"diagnostics": here}});
            ("textDocument/codeAction", params, Pending::CodeActions, "codeActionProvider")
        }
        "lsp-symbols" => ("textDocument/documentSymbol", json!({"textDocument": document}), Pending::DocumentSymbols, "documentSymbolProvider"),
        "lsp-format" => {
            let options = json!({"tabSize": 4, "insertSpaces": true});
            ("textDocument/formatting", json!({"textDocument": document, "options": options}), Pending::Format, "documentFormattingProvider")
        }
        "lsp-rename" => {
            let word = text::word_at(&lines, cursor);
            if word.is_empty() {
                return ed::message("put the cursor on a name to rename it");
            }
            return ask(lsp, Asking::Rename, &format!("Rename `{word}` to:"), &word);
        }
        _ => return,
    };
    let server = &mut lsp.servers[n];
    if !server.has(capability) {
        return ed::message(&format!("{} can't do that", server.config.command));
    }
    server.request(method, params, pending);
}

/// An answer came: show it.
pub fn answered(lsp: &mut Lsp, n: usize, pending: Pending, result: Value) {
    match pending {
        Pending::Definition => {
            let places = locations(lsp, &result);
            match places.as_slice() {
                [] => ed::message("no definition found"),
                [(place, _)] => {
                    ed::run_command("open-file", Some(place));
                }
                _ => places_list(lsp, "Definitions", places),
            }
        }
        Pending::References => {
            let places = locations(lsp, &result);
            if places.is_empty() {
                return ed::message("no references found");
            }
            let title = format!("{} references", places.len());
            places_list(lsp, &title, places);
        }
        Pending::Hover => hover(lsp, &result),
        Pending::Completion { start, end } => completion(lsp, n, start, end, result),
        Pending::CodeActions => code_actions(lsp, n, result),
        Pending::DocumentSymbols => document_symbols(lsp, n, &result),
        Pending::WorkspaceSymbols => workspace_symbols(lsp, &result),
        Pending::Rename => {
            if result.is_null() {
                return ed::message("nothing to rename");
            }
            apply_workspace_edit(lsp, n, &result);
        }
        Pending::Format => {
            let edits = result.as_array().cloned().unwrap_or_default();
            if edits.is_empty() {
                return ed::message("already formatted");
            }
            apply_here(lsp, n, &edits);
            ed::message("formatted");
        }
        Pending::InlayHints(uri) => inlay_hints(lsp, n, &uri, &result),
        Pending::Highlights(uri) => highlights(lsp, n, &uri, &result),
        Pending::Signature => signature(&result),
        Pending::CodeLens(uri) => crate::lens::answered(lsp, n, uri, result),
        Pending::CodeLensResolve { uri, index, generation } => crate::lens::resolved(lsp, &uri, index, generation, result),
        Pending::Initialize | Pending::Ignore => {}
    }
}

// ----- Diagnostics: decorations, a list, next/previous -----

fn severity_role(diagnostic: &Value) -> Role {
    match diagnostic["severity"].as_u64().unwrap_or(1) {
        1 => Role::Error,
        2 => Role::Warning,
        _ => Role::Accent,
    }
}

/// Underline the current buffer's diagnostics, mark their lines in the
/// gutter, and show each line's first message after it.
pub fn show_diagnostics(lsp: &mut Lsp) {
    let name = ed::get_buffer_name();
    let uri = text::uri(&lsp.root, &name);
    let Some(found) = lsp.diagnostics.get(&uri).cloned() else {
        decorations::clear_layer(DIAGNOSTICS);
        // Lenses give way to diagnostics, line by line.
        return crate::lens::show(lsp);
    };
    let utf16 = lsp.servers.iter().find(|s| s.open.contains_key(&uri)).is_none_or(|s| s.utf16);
    let text = ed::slice(0, ed::len());
    let lines = Lines::new(&text, utf16);
    let mut underlines = Vec::new();
    let mut by_line: std::collections::BTreeMap<usize, &Value> = Default::default();
    for diagnostic in &found {
        let (start, mut end) = lines.range(&diagnostic["range"]);
        if end == start {
            end = (start + 1).min(lines.len());
        }
        if end > start {
            underlines.push(Decoration {
                start: start as u32,
                end: end as u32,
                role: None,
                bold: false,
                italic: false,
                underline: true,
                strikethrough: false,
                code_background: false,
                conceal: None,
                pad: false,
                reveal: Reveal::Never,
            });
        }
        // The most severe (lowest number) diagnostic speaks for its line.
        let line = lines.line_of(start);
        let severity = |d: &Value| d["severity"].as_u64().unwrap_or(1);
        if by_line.get(&line).is_none_or(|kept| severity(diagnostic) < severity(kept)) {
            by_line.insert(line, diagnostic);
        }
    }
    let styles: Vec<LineStyle> = by_line
        .iter()
        .map(|(&line, diagnostic)| {
            let role = severity_role(diagnostic);
            let message = diagnostic["message"].as_str().unwrap_or_default().lines().next().unwrap_or_default();
            LineStyle {
                at: lines.line_start(line) as u32,
                scale: 100,
                code_background: false,
                sign: Some(LineText { text: "●".to_string(), role }),
                after: Some(LineText { text: message.chars().take(120).collect(), role }),
            }
        })
        .collect();
    decorations::set_layer(DIAGNOSTICS, &underlines, &styles);
    crate::lens::show(lsp);
}

pub fn clear_decorations() {
    for layer in [DIAGNOSTICS, INLAY, HIGHLIGHT, crate::lens::LAYER] {
        decorations::clear_layer(layer);
    }
}

/// Every diagnostic, by file, in a list: Enter goes there.
fn diagnostics_list(lsp: &mut Lsp) {
    let mut items = Vec::new();
    let mut files: Vec<(&String, &Vec<Value>)> = lsp.diagnostics.iter().filter(|(_, d)| !d.is_empty()).collect();
    files.sort_by_key(|(uri, _)| uri.as_str());
    for (uri, found) in files {
        let path = text::path(&lsp.root, uri);
        items.push(header(&format!("{path} ({})", found.len())));
        for diagnostic in found {
            let start = &diagnostic["range"]["start"];
            let (line, column) = (start["line"].as_u64().unwrap_or(0) + 1, start["character"].as_u64().unwrap_or(0) + 1);
            let message = diagnostic["message"].as_str().unwrap_or_default().lines().next().unwrap_or_default();
            items.push(ListItem {
                label: format!("{line}:{column}  {message}"),
                value: format!("{path}:{line}:{column}"),
                annotation: String::new(),
                role: severity_role(diagnostic),
                kind: ListItemKind::Item,
            });
        }
    }
    if items.is_empty() {
        return ed::message("no diagnostics");
    }
    show_list(lsp, "diagnostics", items);
}

fn step_diagnostic(lsp: &mut Lsp, forward: bool) {
    let uri = text::uri(&lsp.root, &ed::get_buffer_name());
    let utf16 = lsp.servers.iter().find(|s| s.open.contains_key(&uri)).is_none_or(|s| s.utf16);
    let text = ed::slice(0, ed::len());
    let lines = Lines::new(&text, utf16);
    let mut found: Vec<(usize, String)> = lsp
        .diagnostics
        .get(&uri)
        .into_iter()
        .flatten()
        .map(|d| (lines.index(&d["range"]["start"]), d["message"].as_str().unwrap_or_default().to_string()))
        .collect();
    found.sort_by_key(|(at, _)| *at);
    let cursor = ed::get_selection().cursor as usize;
    let next = if forward {
        found.iter().find(|(at, _)| *at > cursor).or(found.first())
    } else {
        found.iter().rev().find(|(at, _)| *at < cursor).or(found.last())
    };
    match next {
        Some((at, message)) => {
            ed::set_selection(Selection { anchor: *at as u32, cursor: *at as u32 });
            ed::message(message.lines().next().unwrap_or_default());
        }
        None => ed::message("no diagnostics in this file"),
    }
}

// ----- Places: definitions and references, in a list -----

/// Locations (`Location`, `LocationLink`, or lists of them) as
/// `path:line:column`, with the line's text when the file is the current one.
pub(crate) fn locations(lsp: &Lsp, result: &Value) -> Vec<(String, String)> {
    let all: Vec<&Value> = match result {
        Value::Array(list) => list.iter().collect(),
        Value::Null => Vec::new(),
        one => vec![one],
    };
    let current_uri = text::uri(&lsp.root, &ed::get_buffer_name());
    let text = ed::slice(0, ed::len());
    let lines = Lines::new(&text, true);
    all.iter()
        .map(|location| {
            let uri = location["uri"].as_str().or(location["targetUri"].as_str()).unwrap_or_default();
            let range = if location["targetSelectionRange"].is_object() { &location["targetSelectionRange"] } else { &location["range"] };
            let line = range["start"]["line"].as_u64().unwrap_or(0) as usize;
            let column = range["start"]["character"].as_u64().unwrap_or(0) + 1;
            let path = text::path(&lsp.root, uri);
            let preview = if uri == current_uri { lines.line_text(line).trim().to_string() } else { String::new() };
            (format!("{path}:{}:{column}", line + 1), preview)
        })
        .collect()
}

/// Places in a list, grouped by file: Enter opens one.
pub(crate) fn places_list(lsp: &mut Lsp, title: &str, places: Vec<(String, String)>) {
    let mut items = vec![header(title)];
    let mut last_file = String::new();
    for (place, preview) in places {
        let file = place.rsplitn(3, ':').nth(2).unwrap_or(&place).to_string();
        if file != last_file {
            items.push(ListItem {
                label: file.clone(),
                value: String::new(),
                annotation: String::new(),
                role: Role::Heading,
                kind: ListItemKind::Header,
            });
            last_file = file;
        }
        let line = place.rsplitn(3, ':').nth(1).unwrap_or_default().to_string();
        items.push(ListItem {
            label: format!("{line:>5}  {preview}"),
            value: place,
            annotation: String::new(),
            role: Role::Normal,
            kind: ListItemKind::Item,
        });
    }
    show_list(lsp, "places", items);
}

fn show_list(lsp: &mut Lsp, title: &str, items: Vec<ListItem>) {
    let actions = vec![ListAction {
        key: "<ret>".to_string(),
        command: "open-file".to_string(),
        description: "go there".to_string(),
    }];
    let content = PanelContent::List(ListView { items, actions });
    if let Some(panel) = lsp.ui.list
        && panels::set_panel_content(panel, &content)
    {
        panels::focus_panel(Some(panel));
        return;
    }
    let spec = PanelSpec { title: title.to_string(), placement: Placement::Bottom, size: 30, mode: None };
    let panel = panels::open_panel(&spec, &content);
    panels::focus_panel(Some(panel));
    lsp.ui.list = Some(panel);
}

fn header(title: &str) -> ListItem {
    ListItem { label: title.to_string(), value: String::new(), annotation: String::new(), role: Role::Heading, kind: ListItemKind::Header }
}

// ----- Hover: the documentation, rendered in a panel -----

fn hover(lsp: &mut Lsp, result: &Value) {
    let contents = &result["contents"];
    let markdown = match contents {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().map(marked).collect::<Vec<_>>().join("\n\n"),
        Value::Null => return ed::message("nothing to show here"),
        one => marked(one),
    };
    if markdown.trim().is_empty() {
        return ed::message("nothing to show here");
    }
    let content = PanelContent::Widgets(crate::render::render(&markdown));
    if let Some(panel) = lsp.ui.hover
        && panels::set_panel_content(panel, &content)
    {
        return;
    }
    let spec = PanelSpec { title: "documentation".to_string(), placement: Placement::Right, size: 40, mode: None };
    lsp.ui.hover = Some(panels::open_panel(&spec, &content));
}

/// A `MarkedString` or `MarkupContent` as Markdown.
fn marked(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        _ if value["kind"].is_string() => value["value"].as_str().unwrap_or_default().to_string(),
        _ => format!("```{}\n{}\n```", value["language"].as_str().unwrap_or_default(), value["value"].as_str().unwrap_or_default()),
    }
}

// ----- Completion: the menu -----

/// LSP's completion item kinds, as words.
fn kind(kind: u64) -> &'static str {
    match kind {
        2 => "method",
        3 => "fn",
        4 => "constructor",
        5 => "field",
        6 => "variable",
        7 => "class",
        8 => "interface",
        9 => "module",
        10 => "property",
        12 => "value",
        13 => "enum",
        14 => "keyword",
        15 => "snippet",
        20 => "variant",
        21 => "const",
        22 => "struct",
        23 => "event",
        25 => "type param",
        _ => "",
    }
}

fn completion(lsp: &mut Lsp, n: usize, start: usize, end: usize, result: Value) {
    let mut items = match result {
        Value::Array(items) => items,
        other => other["items"].as_array().cloned().unwrap_or_default(),
    };
    if items.is_empty() {
        return ed::message("no completions");
    }
    items.sort_by(|a, b| {
        let key = |item: &Value| item["sortText"].as_str().or(item["label"].as_str()).unwrap_or_default().to_string();
        key(a).cmp(&key(b))
    });
    items.truncate(500);
    let text = ed::slice(0, ed::len());
    let typed: String = text.chars().skip(start).take(end - start).collect();
    let menu_items = items
        .iter()
        .enumerate()
        .map(|(index, item)| MenuItem {
            label: item["label"].as_str().unwrap_or_default().to_string(),
            value: index.to_string(),
            annotation: kind(item["kind"].as_u64().unwrap_or(0)).to_string(),
            detail: item["detail"].as_str().unwrap_or_default().to_string(),
        })
        .collect();
    lsp.ui.completion = items;
    lsp.ui.completion_range = (start, end);
    lsp.ui.completion_server = n;
    // What's typed so far filters the menu; typing on filters it more.
    ui::open_menu(&Menu { prompt: "complete".to_string(), input: typed, items: menu_items, on_select: "lsp-complete-apply".to_string() });
}

fn apply_completion(lsp: &mut Lsp, index: &str) {
    let Some(item) = index.parse::<usize>().ok().and_then(|n| lsp.ui.completion.get(n)).cloned() else {
        return;
    };
    let utf16 = lsp.servers.get(lsp.ui.completion_server).is_none_or(|s| s.utf16);
    let text = ed::slice(0, ed::len());
    let lines = Lines::new(&text, utf16);
    let snippet = item["insertTextFormat"].as_u64() == Some(2);
    let plain = |text: &str| if snippet { text::strip_snippet(text) } else { text.to_string() };
    let (start, end) = lsp.ui.completion_range;
    let main = if item["textEdit"].is_object() {
        let mut edit = text::edits(&lines, std::slice::from_ref(&item["textEdit"])).remove(0);
        edit.text = plain(&edit.text);
        edit
    } else {
        let insert = item["insertText"].as_str().or(item["label"].as_str()).unwrap_or_default();
        Edit { start, end, text: plain(insert) }
    };
    let mut all = text::edits(&lines, item["additionalTextEdits"].as_array().map(Vec::as_slice).unwrap_or_default());
    let cursor_after = main.start + main.text.chars().count();
    let others = text::last_first(all.clone());
    all.push(main);
    let ordered = text::last_first(all);
    for edit in &ordered {
        ed::edit(edit.start as u32, edit.end as u32, &edit.text);
    }
    let at = text::moved(cursor_after, &others) as u32;
    ed::set_selection(Selection { anchor: at, cursor: at });
}

/// Typing in insert mode: signature help after `(` or `,`, and (if turned
/// on) completion after `.` or `::`.
pub fn typed(lsp: &mut Lsp) {
    if ed::get_mode() != "insert" {
        return;
    }
    let cursor = ed::get_selection().cursor;
    if cursor == 0 {
        return;
    }
    let before = ed::slice(cursor.saturating_sub(2), cursor);
    let last = before.chars().last().unwrap_or(' ');
    if matches!(last, '(' | ',') || SIGNATURE_SHOWN.get() {
        reg::set_timer("signature", 120);
    }
    if lsp.auto_complete && (last == '.' || before == "::") {
        reg::set_timer("complete", 250);
    }
}

// ----- Code actions: the menu -----

fn code_actions(lsp: &mut Lsp, n: usize, result: Value) {
    let actions = result.as_array().cloned().unwrap_or_default();
    if actions.is_empty() {
        return ed::message("no code actions here");
    }
    let items = actions
        .iter()
        .enumerate()
        .map(|(index, action)| MenuItem {
            label: action["title"].as_str().unwrap_or_default().to_string(),
            value: index.to_string(),
            annotation: action["kind"].as_str().unwrap_or_default().split('.').next().unwrap_or_default().to_string(),
            detail: String::new(),
        })
        .collect();
    lsp.ui.actions = actions;
    lsp.ui.actions_server = n;
    ui::open_menu(&Menu { prompt: "action".to_string(), input: String::new(), items, on_select: "lsp-code-action-apply".to_string() });
}

fn apply_action(lsp: &mut Lsp, index: &str) {
    let Some(action) = index.parse::<usize>().ok().and_then(|n| lsp.ui.actions.get(n)).cloned() else {
        return;
    };
    let n = lsp.ui.actions_server;
    if action["edit"].is_object() {
        apply_workspace_edit(lsp, n, &action["edit"]);
    }
    // A bare `Command`, or an action's command.
    let command = if action["command"].is_string() { action.clone() } else { action["command"].clone() };
    if let (Some(name), Some(server)) = (command["command"].as_str(), lsp.servers.get_mut(n)) {
        let params = json!({"command": name, "arguments": command["arguments"]});
        server.request("workspace/executeCommand", params, Pending::Ignore);
    }
}

// ----- Symbols: the menu -----

fn document_symbols(lsp: &mut Lsp, n: usize, result: &Value) {
    let utf16 = lsp.servers.get(n).is_none_or(|s| s.utf16);
    let text = ed::slice(0, ed::len());
    let lines = Lines::new(&text, utf16);
    let mut found = Vec::new();
    flatten(result.as_array().map(Vec::as_slice).unwrap_or_default(), "", &mut found);
    if found.is_empty() {
        return ed::message("no symbols");
    }
    lsp.ui.symbols = found.iter().map(|(_, _, _, position)| lines.index(position)).collect();
    let items = found
        .into_iter()
        .enumerate()
        .map(|(index, (name, kind_name, container, _))| MenuItem {
            label: name,
            value: index.to_string(),
            annotation: kind_name,
            detail: container,
        })
        .collect();
    ui::open_menu(&Menu { prompt: "symbol".to_string(), input: String::new(), items, on_select: "lsp-symbol-goto".to_string() });
}

/// Nested `DocumentSymbol`s (or flat `SymbolInformation`) as (name, kind,
/// container, start position).
fn flatten(symbols: &[Value], container: &str, out: &mut Vec<(String, String, String, Value)>) {
    for symbol in symbols {
        let name = symbol["name"].as_str().unwrap_or_default().to_string();
        let position = if symbol["selectionRange"].is_object() {
            symbol["selectionRange"]["start"].clone()
        } else {
            symbol["location"]["range"]["start"].clone()
        };
        let parent = symbol["containerName"].as_str().unwrap_or(container).to_string();
        out.push((name.clone(), symbol_kind(symbol["kind"].as_u64().unwrap_or(0)).to_string(), parent, position));
        if let Some(children) = symbol["children"].as_array() {
            let inside = if container.is_empty() { name } else { format!("{container}::{name}") };
            flatten(children, &inside, out);
        }
    }
}

fn symbol_kind(kind: u64) -> &'static str {
    match kind {
        2 => "module",
        5 => "class",
        6 => "method",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "fn",
        13 => "variable",
        14 => "const",
        22 => "variant",
        23 => "struct",
        26 => "type param",
        _ => "",
    }
}

fn workspace_symbols(lsp: &mut Lsp, result: &Value) {
    let found = result.as_array().cloned().unwrap_or_default();
    if found.is_empty() {
        return ed::message("no symbols found");
    }
    let items = found
        .iter()
        .take(500)
        .map(|symbol| {
            let place = locations(lsp, &symbol["location"]).pop().map(|(place, _)| place).unwrap_or_default();
            MenuItem {
                label: symbol["name"].as_str().unwrap_or_default().to_string(),
                value: place.clone(),
                annotation: symbol_kind(symbol["kind"].as_u64().unwrap_or(0)).to_string(),
                detail: place,
            }
        })
        .collect();
    ui::open_menu(&Menu { prompt: "symbol".to_string(), input: String::new(), items, on_select: "open-file".to_string() });
}

// ----- Rename and workspace symbols ask in a one-line box -----

fn ask(lsp: &mut Lsp, asking: Asking, prompt: &str, value: &str) {
    let content = PanelContent::Widgets(vec![
        Widget {
            id: "prompt".to_string(),
            parent: None,
            kind: WidgetKind::Text(TextBlock { spans: vec![span(&format!("{prompt} (Enter, or Esc and q to cancel)"), Role::Muted)], size: TextSize::Normal }),
        },
        Widget {
            id: "answer".to_string(),
            parent: None,
            kind: WidgetKind::Input(InputSpec { placeholder: String::new(), value: value.to_string() }),
        },
    ]);
    let panel = match lsp.ui.input {
        Some((panel, _)) if panels::set_panel_content(panel, &content) => panel,
        _ => {
            let spec = PanelSpec { title: "language server".to_string(), placement: Placement::Bottom, size: 15, mode: None };
            panels::open_panel(&spec, &content)
        }
    };
    lsp.ui.input = Some((panel, Some(asking)));
    panels::focus_input(panel, "answer");
}

pub fn ui_event(lsp: &mut Lsp, ui: UiEvent) {
    let closed = matches!(ui.action, UiAction::Closed);
    if let Some((panel, asking)) = lsp.ui.input
        && panel == ui.panel
    {
        if closed {
            lsp.ui.input = None;
            return;
        }
        let UiAction::Submitted(answer) = ui.action else {
            return;
        };
        let answer = answer.trim().to_string();
        panels::close_panel(panel);
        lsp.ui.input = None;
        if answer.is_empty() {
            return;
        }
        match asking {
            Some(Asking::Rename) => rename(lsp, &answer),
            Some(Asking::WorkspaceSymbol) => {
                let Some((n, _, _)) = current(lsp).or_else(|| (!lsp.servers.is_empty()).then(|| (0, String::new(), String::new()))) else {
                    return ed::message("no language server is running");
                };
                lsp.servers[n].request("workspace/symbol", json!({"query": answer}), Pending::WorkspaceSymbols);
            }
            None => {}
        }
        return;
    }
    if closed {
        if lsp.ui.list == Some(ui.panel) {
            lsp.ui.list = None;
        }
        if lsp.ui.hover == Some(ui.panel) {
            lsp.ui.hover = None;
        }
    }
}

fn rename(lsp: &mut Lsp, new_name: &str) {
    let Some((n, uri, text)) = current(lsp) else {
        return;
    };
    let lines = Lines::new(&text, lsp.servers[n].utf16);
    let cursor = ed::get_selection().cursor as usize;
    let params = json!({"textDocument": {"uri": uri}, "position": lines.position(cursor), "newName": new_name});
    lsp.servers[n].request("textDocument/rename", params, Pending::Rename);
}

// ----- Applying edits, here and in other files -----

/// Apply `TextEdit`s to the current buffer.
fn apply_here(lsp: &Lsp, n: usize, edits: &[Value]) {
    let utf16 = lsp.servers.get(n).is_none_or(|s| s.utf16);
    let text = ed::slice(0, ed::len());
    let lines = Lines::new(&text, utf16);
    for edit in text::last_first(text::edits(&lines, edits)) {
        ed::edit(edit.start as u32, edit.end as u32, &edit.text);
    }
}

/// A `WorkspaceEdit`: edits for any number of files. Open buffers are edited
/// in place (switching to each for a moment); other files are opened first,
/// one at a time, through the files plugin.
pub fn apply_workspace_edit(lsp: &mut Lsp, n: usize, edit: &Value) {
    let mut by_file: Vec<(String, Vec<Value>)> = Vec::new();
    if let Some(changes) = edit["changes"].as_object() {
        for (uri, edits) in changes {
            by_file.push((uri.clone(), edits.as_array().cloned().unwrap_or_default()));
        }
    }
    for change in edit["documentChanges"].as_array().into_iter().flatten() {
        if let Some(uri) = change["textDocument"]["uri"].as_str() {
            by_file.push((uri.to_string(), change["edits"].as_array().cloned().unwrap_or_default()));
        }
    }
    let back = ed::get_buffer_id();
    let mut changed = 0;
    for (uri, edits) in by_file {
        let path = text::path(&lsp.root, &uri);
        match ed::list_buffers().iter().find(|b| b.name.replace('\\', "/") == path) {
            Some(buffer) => {
                if buffer.id != ed::get_buffer_id() {
                    ed::switch_buffer(buffer.id);
                }
                apply_here(lsp, n, &edits);
                changed += 1;
            }
            None if path.contains(':') || path.starts_with('/') => {
                ed::message(&format!("can't edit {path}: it's outside the project"));
            }
            None => lsp.ui.queue.push_back((path, edits, n)),
        }
    }
    if ed::get_buffer_id() != back {
        ed::switch_buffer(back);
    }
    if !lsp.ui.queue.is_empty() {
        lsp.ui.back_to = Some(back);
        open_next(lsp);
    } else if changed > 1 {
        ed::message(&format!("changed {changed} files (not saved yet)"));
    }
}

fn open_next(lsp: &Lsp) {
    if let Some((path, _, _)) = lsp.ui.queue.front() {
        ed::run_command("open-file", Some(path));
    }
}

/// `open-file` has run: apply the edits waiting for that file, then open
/// the next, then go back to where the user was.
pub fn opened(lsp: &mut Lsp) {
    let Some((path, edits, n)) = lsp.ui.queue.front().cloned() else {
        return;
    };
    lsp.ui.queue.pop_front();
    if ed::get_buffer_name().replace('\\', "/") == path {
        apply_here(lsp, n, &edits);
    } else {
        ed::message(&format!("couldn't open {path} to edit it"));
    }
    if lsp.ui.queue.is_empty() {
        if let Some(back) = lsp.ui.back_to.take() {
            ed::switch_buffer(back);
        }
        ed::message("edited the files (not saved yet)");
    } else {
        open_next(lsp);
    }
}

// ----- Inlay hints: text after the line -----

pub fn request_inlay_hints(lsp: &mut Lsp) {
    if !lsp.inlay_hints {
        return decorations::clear_layer(INLAY);
    }
    let Some((n, uri, text)) = current(lsp) else {
        return;
    };
    let server = &mut lsp.servers[n];
    if !server.ready || !server.has("inlayHintProvider") {
        return;
    }
    let lines = Lines::new(&text, server.utf16);
    let range = json!({"start": lines.position(0), "end": lines.position(lines.len())});
    server.request("textDocument/inlayHint", json!({"textDocument": {"uri": uri}, "range": range}), Pending::InlayHints(uri));
}

/// Draw the last inlay hints again.
pub fn redraw_inlay_hints(lsp: &mut Lsp) {
    if let Some((n, uri, result)) = lsp.ui.inlay.clone() {
        inlay_hints(lsp, n, &uri, &result);
    }
}

fn inlay_hints(lsp: &mut Lsp, n: usize, uri: &str, result: &Value) {
    lsp.ui.inlay = Some((n, uri.to_string(), result.clone()));
    if !lsp.inlay_hints || text::uri(&lsp.root, &ed::get_buffer_name()) != uri {
        return;
    }
    let text = ed::slice(0, ed::len());
    let lines = Lines::new(&text, lsp.servers.get(n).is_none_or(|s| s.utf16));
    // Lines with a diagnostic keep their message after them instead.
    let busy: Vec<u64> = lsp
        .diagnostics
        .get(uri)
        .into_iter()
        .flatten()
        .filter_map(|d| d["range"]["start"]["line"].as_u64())
        .collect();
    // So do lines with code lenses.
    let lensed = crate::lens::lines(lsp, uri);
    let mut by_line: std::collections::BTreeMap<u64, Vec<String>> = Default::default();
    for hint in result.as_array().into_iter().flatten() {
        let line = hint["position"]["line"].as_u64().unwrap_or(0);
        if busy.contains(&line) || lensed.contains(&line) {
            continue;
        }
        let label = match &hint["label"] {
            Value::String(label) => label.clone(),
            parts => parts.as_array().into_iter().flatten().filter_map(|p| p["value"].as_str()).collect(),
        };
        by_line.entry(line).or_default().push(label.trim().to_string());
    }
    let styles: Vec<LineStyle> = by_line
        .into_iter()
        .map(|(line, labels)| LineStyle {
            at: lines.line_start(line as usize) as u32,
            scale: 100,
            code_background: false,
            sign: None,
            after: Some(LineText { text: labels.join("  "), role: Role::Muted }),
        })
        .collect();
    decorations::set_layer(INLAY, &[], &styles);
}

// ----- The symbol under the cursor, highlighted where else it's used -----

pub fn request_highlights(lsp: &mut Lsp) {
    let Some((n, uri, text)) = current(lsp) else {
        return;
    };
    let server = &mut lsp.servers[n];
    if !server.ready || !server.has("documentHighlightProvider") {
        return;
    }
    let lines = Lines::new(&text, server.utf16);
    let cursor = ed::get_selection().cursor as usize;
    let params = json!({"textDocument": {"uri": uri}, "position": lines.position(cursor)});
    server.request("textDocument/documentHighlight", params, Pending::Highlights(uri));
}

fn highlights(lsp: &mut Lsp, n: usize, uri: &str, result: &Value) {
    if text::uri(&lsp.root, &ed::get_buffer_name()) != uri {
        return;
    }
    let found = result.as_array().cloned().unwrap_or_default();
    // Only worth showing when the name is used more than once.
    if found.len() < 2 {
        return decorations::clear_layer(HIGHLIGHT);
    }
    let text = ed::slice(0, ed::len());
    let lines = Lines::new(&text, lsp.servers.get(n).is_none_or(|s| s.utf16));
    let marks: Vec<Decoration> = found
        .iter()
        .map(|h| lines.range(&h["range"]))
        .filter(|(start, end)| end > start)
        .map(|(start, end)| Decoration {
            start: start as u32,
            end: end as u32,
            role: None,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            code_background: true,
            conceal: None,
            pad: false,
            reveal: Reveal::Never,
        })
        .collect();
    decorations::set_layer(HIGHLIGHT, &marks, &[]);
}

// ----- Signature help: the status bar -----

thread_local! {
    static SIGNATURE_SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn request_signature(lsp: &mut Lsp) {
    let Some((n, uri, text)) = current(lsp) else {
        return;
    };
    let server = &mut lsp.servers[n];
    if !server.ready || !server.has("signatureHelpProvider") {
        return;
    }
    let lines = Lines::new(&text, server.utf16);
    let cursor = ed::get_selection().cursor as usize;
    let params = json!({"textDocument": {"uri": uri}, "position": lines.position(cursor)});
    server.request("textDocument/signatureHelp", params, Pending::Signature);
}

/// `fn open(path: &str, mode: Mode)`, with the parameter being typed bold.
fn signature(result: &Value) {
    let signatures = result["signatures"].as_array().cloned().unwrap_or_default();
    let active = result["activeSignature"].as_u64().unwrap_or(0) as usize;
    let Some(signature) = signatures.get(active).or(signatures.first()) else {
        return clear_signature();
    };
    let label = signature["label"].as_str().unwrap_or_default().to_string();
    let parameter = signature["activeParameter"].as_u64().or(result["activeParameter"].as_u64()).unwrap_or(0) as usize;
    // A parameter's label is its text, or [start, end) in UTF-16 units.
    let bold = match &signature["parameters"][parameter]["label"] {
        Value::String(name) => label.find(name.as_str()).map(|start| (start, start + name.len())),
        Value::Array(range) => {
            let units = |n: usize| range.get(n).and_then(Value::as_u64).unwrap_or(0) as usize;
            let to_byte = |unit: usize| {
                let mut count = 0;
                label.char_indices().find(|(_, c)| {
                    let reached = count >= unit;
                    count += c.len_utf16();
                    reached
                }).map_or(label.len(), |(i, _)| i)
            };
            Some((to_byte(units(0)), to_byte(units(1))))
        }
        _ => None,
    };
    let text = match bold {
        Some((start, end)) if start < end && end <= label.len() => vec![
            span(&label[..start], Role::Muted),
            StyledSpan { bold: true, ..span(&label[start..end], Role::Accent) },
            span(&label[end..], Role::Muted),
        ],
        _ => vec![span(&label, Role::Muted)],
    };
    SIGNATURE_SHOWN.set(true);
    bar::set_segment(&bar::Segment {
        id: "signature".to_string(),
        text,
        side: bar::Side::Left,
        priority: 40,
        buffer: None,
        on_click: None,
    });
}

pub fn clear_signature() {
    if SIGNATURE_SHOWN.replace(false) {
        bar::remove_segment("signature");
    }
}
