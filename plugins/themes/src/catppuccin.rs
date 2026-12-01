//! The four Catppuccin flavours (<https://catppuccin.com/palette>):
//! "catppuccin-latte", "catppuccin-frappe", "catppuccin-macchiato" and
//! "catppuccin-mocha".
//!
//! Each flavour is the same 26 named colors. One table says which named color
//! goes in each of Arrow's slots, and another which goes with each
//! tree-sitter capture (after Catppuccin's style guide), so every flavour is
//! built the same way.

use crate::rgb;
use crate::arrow::plugin::themes::Theme;
use crate::arrow::plugin::types::Rgb;

/// Every flavour, as a theme.
pub fn themes() -> Vec<Theme> {
    FLAVOURS.iter().map(|(name, flavour)| theme(name, flavour)).collect()
}

/// Catppuccin's named colors, in the palette's order.
#[derive(Clone, Copy)]
enum C {
    Rosewater,
    #[allow(dead_code)] // in the palette, but no slot uses it
    Flamingo,
    Pink,
    Mauve,
    Red,
    Maroon,
    Peach,
    Yellow,
    Green,
    Teal,
    Sky,
    Sapphire,
    Blue,
    Lavender,
    Text,
    Subtext1,
    Subtext0,
    Overlay2,
    Overlay1,
    Overlay0,
    Surface2,
    Surface1,
    Surface0,
    Base,
    Mantle,
    Crust,
}

/// One flavour: its 26 colors, in [`C`]'s order, and whether it's light.
struct Flavour {
    colors: [u32; 26],
    light: bool,
}

impl Flavour {
    fn get(&self, c: C) -> u32 {
        self.colors[c as usize]
    }
}

const FLAVOURS: [(&str, Flavour); 4] = [
    ("catppuccin-latte", Flavour {
        light: true,
        colors: [
            0xdc8a78, 0xdd7878, 0xea76cb, 0x8839ef, 0xd20f39, 0xe64553, 0xfe640b, 0xdf8e1d, 0x40a02b,
            0x179299, 0x04a5e5, 0x209fb5, 0x1e66f5, 0x7287fd, 0x4c4f69, 0x5c5f77, 0x6c6f85, 0x7c7f93,
            0x8c8fa1, 0x9ca0b0, 0xacb0be, 0xbcc0cc, 0xccd0da, 0xeff1f5, 0xe6e9ef, 0xdce0e8,
        ],
    }),
    ("catppuccin-frappe", Flavour {
        light: false,
        colors: [
            0xf2d5cf, 0xeebebe, 0xf4b8e4, 0xca9ee6, 0xe78284, 0xea999c, 0xef9f76, 0xe5c890, 0xa6d189,
            0x81c8be, 0x99d1db, 0x85c1dc, 0x8caaee, 0xbabbf1, 0xc6d0f5, 0xb5bfe2, 0xa5adce, 0x949cbb,
            0x838ba7, 0x737994, 0x626880, 0x51576d, 0x414559, 0x303446, 0x292c3c, 0x232634,
        ],
    }),
    ("catppuccin-macchiato", Flavour {
        light: false,
        colors: [
            0xf4dbd6, 0xf0c6c6, 0xf5bde6, 0xc6a0f6, 0xed8796, 0xee99a0, 0xf5a97f, 0xeed49f, 0xa6da95,
            0x8bd5ca, 0x91d7e3, 0x7dc4e4, 0x8aadf4, 0xb7bdf8, 0xcad3f5, 0xb8c0e0, 0xa5adcb, 0x939ab7,
            0x8087a2, 0x6e738d, 0x5b6078, 0x494d64, 0x363a4f, 0x24273a, 0x1e2030, 0x181926,
        ],
    }),
    ("catppuccin-mocha", Flavour {
        light: false,
        colors: [
            0xf5e0dc, 0xf2cdcd, 0xf5c2e7, 0xcba6f7, 0xf38ba8, 0xeba0ac, 0xfab387, 0xf9e2af, 0xa6e3a1,
            0x94e2d5, 0x89dceb, 0x74c7ec, 0x89b4fa, 0xb4befe, 0xcdd6f4, 0xbac2de, 0xa6adc8, 0x9399b2,
            0x7f849c, 0x6c7086, 0x585b70, 0x45475a, 0x313244, 0x1e1e2e, 0x181825, 0x11111b,
        ],
    }),
];

/// Which color goes in each of Arrow's slots (but the terminal's black and
/// white, which depend on whether the flavour is light: see [`theme`]).
const SLOTS: &[(&str, C)] = &[
    ("editor.background", C::Base),
    ("editor.text", C::Text),
    ("editor.gutter", C::Overlay0),
    ("editor.dot", C::Rosewater),
    ("editor.dot-text", C::Base),
    ("editor.insert-dot", C::Sky),
    ("editor.code-background", C::Mantle),
    ("menu.background", C::Mantle),
    ("menu.text", C::Text),
    ("menu.dim", C::Overlay1),
    ("menu.prompt", C::Blue),
    ("menu.match", C::Peach),
    ("menu.selected-row", C::Surface0),
    ("menu.cursor", C::Rosewater),
    ("tree.background", C::Mantle),
    ("tree.text", C::Text),
    ("tree.dim", C::Overlay1),
    ("tree.branch", C::Blue),
    ("tree.header", C::Green),
    ("tree.selected-row", C::Surface1),
    ("tree.parent-row", C::Surface0),
    ("panel.background", C::Mantle),
    ("panel.header", C::Surface0),
    ("panel.header-focused", C::Surface1),
    ("panel.text", C::Text),
    ("panel.muted", C::Overlay1),
    ("panel.accent", C::Blue),
    ("panel.heading", C::Mauve),
    ("panel.code", C::Green),
    ("panel.code-background", C::Surface0),
    ("panel.link", C::Sapphire),
    ("panel.error", C::Red),
    ("panel.warning", C::Yellow),
    ("panel.success", C::Green),
    ("divider", C::Surface1),
    ("status.background", C::Mantle),
    ("status.near-edge", C::Surface1),
    ("status.further-in", C::Surface0),
    ("status.text", C::Text),
    ("status.message", C::Subtext0),
    ("status.badge-text", C::Crust),
    ("status.normal", C::Blue),
    ("status.insert", C::Green),
    ("terminal.background", C::Crust),
    ("terminal.foreground", C::Text),
    ("terminal.header", C::Surface0),
    ("terminal.header-text", C::Subtext0),
    ("terminal.ansi-1", C::Red),
    ("terminal.ansi-2", C::Green),
    ("terminal.ansi-3", C::Yellow),
    ("terminal.ansi-4", C::Blue),
    ("terminal.ansi-5", C::Pink),
    ("terminal.ansi-6", C::Teal),
    ("terminal.ansi-9", C::Red),
    ("terminal.ansi-10", C::Green),
    ("terminal.ansi-11", C::Yellow),
    ("terminal.ansi-12", C::Blue),
    ("terminal.ansi-13", C::Pink),
    ("terminal.ansi-14", C::Teal),
];

/// Which color goes with each tree-sitter capture.
const SYNTAX: &[(&str, C)] = &[
    ("attribute", C::Yellow),
    ("comment", C::Overlay2),
    ("constant", C::Peach),
    ("constant.builtin", C::Peach),
    ("constructor", C::Sapphire),
    ("escape", C::Pink),
    ("function", C::Blue),
    ("function.macro", C::Teal),
    ("keyword", C::Mauve),
    ("label", C::Sapphire),
    ("number", C::Peach),
    ("operator", C::Sky),
    ("property", C::Lavender),
    ("punctuation", C::Overlay2),
    ("string", C::Green),
    ("type", C::Yellow),
    ("type.builtin", C::Yellow),
    ("variable.builtin", C::Red),
    ("variable.parameter", C::Maroon),
];

fn theme(name: &str, flavour: &Flavour) -> Theme {
    // Catppuccin's terminal ports: on a dark background, black is surface1
    // and white subtext1; on a light one, the other way round.
    let terminal = if flavour.light {
        [("terminal.ansi-0", C::Subtext1), ("terminal.ansi-7", C::Surface2), ("terminal.ansi-8", C::Subtext0), ("terminal.ansi-15", C::Surface1)]
    } else {
        [("terminal.ansi-0", C::Surface1), ("terminal.ansi-7", C::Subtext1), ("terminal.ansi-8", C::Surface2), ("terminal.ansi-15", C::Subtext0)]
    };
    let colors = |table: &[(&str, C)]| -> Vec<(String, Rgb)> {
        table.iter().map(|(name, c)| (name.to_string(), rgb(flavour.get(*c)))).collect()
    };
    let mut slots = colors(SLOTS);
    slots.extend(colors(&terminal));
    Theme {
        name: name.to_string(),
        base: None,
        colors: slots,
        syntax: colors(SYNTAX),
    }
}
