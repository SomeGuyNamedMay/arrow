//! Arrow, a Kakoune-style modal editor whose behaviour comes from plugins.
//!
//! - [`app`]: the iced window. It hands key presses to the session in async
//!   tasks and draws a snapshot while one runs.
//! - [`session`]: the editor and its plugins. Turns keys into commands and
//!   delivers the events plugins subscribed to.
//! - [`plugins`]: loads and calls WebAssembly plugins, and the API they use.
//! - [`syntax`]: tree-sitter highlighting with grammars the user adds.
//! - [`components`]: the widgets: text editor, menu and tree menu.
//! - [`terminal`]: the scratchpad terminal under the status bar.
//! - [`theme`]: every color, by name, for the config plugin to set.
//! - [`config`]: where the user's plugins, grammars and settings live.
//! - [`mcp_bridge`]: `arrow mcp-bridge`, which lets a plugin be an MCP server
//!   (for the Claude plugin).

mod app;
mod components;
mod config;
mod mcp_bridge;
mod plugins;
mod session;
mod syntax;
mod terminal;
mod theme;

use app::App;

fn main() -> iced::Result {
    // `arrow mcp-bridge …` is a helper plugins run, not the editor.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("mcp-bridge") {
        std::process::exit(mcp_bridge::run(&args[1..]));
    }
    iced::application(App::new, App::update, App::view)
        .title("Arrow")
        .theme(iced::Theme::Dark)
        .subscription(App::subscription)
        .window_size((900.0, 600.0))
        .centered()
        .run()
}
