//! An example config plugin: everything you can configure in Arrow, in one
//! place. Copy this crate, change what you like, then build it and install it
//! as `config.wasm` in your config directory (`%APPDATA%\arrow` on Windows,
//! `~/.config/arrow` elsewhere):
//!
//! ```text
//! cargo build --release --target wasm32-wasip2 -p config-example
//! copy target\wasm32-wasip2\release\config_example.wasm %APPDATA%\arrow\config.wasm
//! ```
//!
//! Arrow loads it after its bundled plugins and before your others. It's an
//! ordinary plugin that also has the `config` interface, so besides settings
//! it can bind keys, add commands and react to events like any other.

wit_bindgen::generate!({
    world: "plugin",
    path: "../../wit",
});

use arrow::plugin::config::{self, Language, TerminalSettings};
use arrow::plugin::editor as ed;
use arrow::plugin::registry as reg;
use arrow::plugin::themes::{self, Theme};
use arrow::plugin::types::Rgb;

struct Config;

impl Guest for Config {
    fn init() {
        if let Err(error) = configure() {
            ed::message(&format!("config: {error}"));
        }
    }

    fn run_command(_name: String, _arg: Option<String>) {}

    fn on_event(_event: Event) {}
}

export!(Config);

fn configure() -> Result<(), String> {
    theme()?;
    languages()?;
    terminal()?;
    status_bar()?;
    permissions()?;
    keys()
}

/// The theme to draw with. Any plugin can offer themes; the bundled ones are
/// "rose-pine", "rose-pine-moon", "rose-pine-dawn" (the default),
/// "catppuccin-latte", "catppuccin-frappe", "catppuccin-macchiato" and
/// "catppuccin-mocha".
fn theme() -> Result<(), String> {
    // A theme of our own, too: Dawn with a few colors changed. Anything it
    // leaves out comes from its base. `themes::color_slots()` lists every
    // slot.
    let colors = [
        // Dots (cursors and selections) in Rosé Pine's iris, not rose.
        ("editor.dot", 0x907aa9),
        // The status bar's normal-mode badge in pine, not rose.
        ("status.normal", 0x286983),
    ];
    // Colors for tree-sitter capture names; "function.method" falls back to
    // "function", and so on. Here, darker comments (Dawn's subtle).
    let syntax = [("comment", 0x797593)];
    let pairs = |list: &[(&str, u32)]| list.iter().map(|(name, hex)| (name.to_string(), rgb(*hex))).collect();
    themes::add_theme(&Theme {
        name: "my-dawn".to_string(),
        base: Some("rose-pine-dawn".to_string()),
        colors: pairs(&colors),
        syntax: pairs(&syntax),
    })?;
    // Plain Dawn; `config::use_theme("my-dawn")` would use the one above.
    config::use_theme("rose-pine-dawn")
}

/// Languages to highlight. Each needs its grammar in `grammars/<name>.wasm`
/// and a query in `queries/<name>/highlights.scm` in the config directory
/// (build a grammar with `tree-sitter build --wasm`).
fn languages() -> Result<(), String> {
    config::add_language(&Language {
        name: "rust".to_string(),
        extensions: vec!["rs".to_string()],
        grammar: None,
        highlights: None,
    })
}

/// The terminal (Ctrl-t): its shell, and the panel's height in lines.
fn terminal() -> Result<(), String> {
    config::set_terminal(&TerminalSettings {
        // None: powershell.exe on Windows, $SHELL elsewhere.
        shell: None,
        args: Vec::new(),
        rows: 14,
    })
}

/// The status bar, by segment id: "mode", "file", "position", "selections",
/// "message", or a plugin's "<plugin>.<id>" (like "git.branch").
fn status_bar() -> Result<(), String> {
    let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
    config::set_status_layout(&ids(&["mode", "git.branch", "file"]), &ids(&["selections", "position"]), &[])
}

/// Programs your plugins may run. Here, a plugin installed as `proof.wasm`
/// may run `coqtop` from the PATH.
fn permissions() -> Result<(), String> {
    config::allow_programs("proof", &["coqtop".to_string()])
}

/// Key bindings: any plugin's commands, in any mode, in Kakoune notation.
/// These replace bindings the bundled plugins made for the same keys.
fn keys() -> Result<(), String> {
    reg::bind_key("normal", "<c-p>", "command-menu")
}

fn rgb(hex: u32) -> Rgb {
    Rgb {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
    }
}
