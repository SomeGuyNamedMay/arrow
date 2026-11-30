//! Arrow's bundled themes, offered through the `themes` interface:
//!
//! - Rosé Pine ([`rose_pine`]): "rose-pine", "rose-pine-moon" and
//!   "rose-pine-dawn", Arrow's default;
//! - Catppuccin ([`catppuccin`]): "catppuccin-latte", "catppuccin-frappe",
//!   "catppuccin-macchiato" and "catppuccin-mocha".
//!
//! The config plugin picks one with `config.use-theme`. Each family is a
//! table of its named colors per variant, plus tables saying which named color
//! goes in each of Arrow's slots and with each tree-sitter capture. This is
//! also the example to follow for a theme plugin of your own.

mod catppuccin;
mod rose_pine;

wit_bindgen::generate!({
    world: "plugin",
    path: "../../wit",
});

use arrow::plugin::editor as ed;
use arrow::plugin::themes;
use arrow::plugin::types::Rgb;

struct Themes;

impl Guest for Themes {
    fn init() {
        for theme in rose_pine::themes().into_iter().chain(catppuccin::themes()) {
            if let Err(error) = themes::add_theme(&theme) {
                ed::message(&format!("themes: {error}"));
            }
        }
    }

    fn run_command(_name: String, _arg: Option<String>) {}

    fn on_event(_event: Event) {}
}

export!(Themes);

/// A color written as 0xRRGGBB.
fn rgb(hex: u32) -> Rgb {
    Rgb {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
    }
}
