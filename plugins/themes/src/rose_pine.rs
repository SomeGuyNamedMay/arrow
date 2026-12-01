//! The three Rosé Pine variants (<https://rosepinetheme.com/palette>):
//! "rose-pine", "rose-pine-moon" and "rose-pine-dawn" (light, and Arrow's
//! default).
//!
//! Each variant is the same 15 named colors. One table says which goes in
//! each of Arrow's slots, and another which goes with each tree-sitter
//! capture, following Rosé Pine's own editor themes: keywords in pine,
//! functions in rose, strings and numbers in gold, types in foam.

use crate::arrow::plugin::themes::Theme;
use crate::arrow::plugin::types::Rgb;
use crate::rgb;

/// Every variant, as a theme.
pub fn themes() -> Vec<Theme> {
    VARIANTS.iter().map(|(name, colors)| theme(name, colors)).collect()
}

/// Rosé Pine's named colors, in the palette's order.
#[derive(Clone, Copy)]
enum C {
    Base,
    Surface,
    Overlay,
    Muted,
    Subtle,
    Text,
    Love,
    Gold,
    Rose,
    Pine,
    Foam,
    Iris,
    HighlightLow,
    HighlightMed,
    HighlightHigh,
}

/// Each variant's 15 colors, in [`C`]'s order.
const VARIANTS: [(&str, [u32; 15]); 3] = [
    ("rose-pine", [
        0x191724, 0x1f1d2e, 0x26233a, 0x6e6a86, 0x908caa, 0xe0def4, 0xeb6f92, 0xf6c177,
        0xebbcba, 0x31748f, 0x9ccfd8, 0xc4a7e7, 0x21202e, 0x403d52, 0x524f67,
    ]),
    ("rose-pine-moon", [
        0x232136, 0x2a273f, 0x393552, 0x6e6a86, 0x908caa, 0xe0def4, 0xeb6f92, 0xf6c177,
        0xea9a97, 0x3e8fb0, 0x9ccfd8, 0xc4a7e7, 0x2a283e, 0x44415a, 0x56526e,
    ]),
    ("rose-pine-dawn", [
        0xfaf4ed, 0xfffaf3, 0xf2e9e1, 0x9893a5, 0x797593, 0x575279, 0xb4637a, 0xea9d34,
        0xd7827e, 0x286983, 0x56949f, 0x907aa9, 0xf4ede8, 0xdfdad9, 0xcecacd,
    ]),
];

/// Which color goes in each of Arrow's slots.
const SLOTS: &[(&str, C)] = &[
    ("editor.background", C::Base),
    ("editor.text", C::Text),
    ("editor.gutter", C::Muted),
    ("editor.dot", C::Rose),
    ("editor.dot-text", C::Base),
    ("editor.insert-dot", C::Foam),
    ("editor.code-background", C::Overlay),
    ("menu.background", C::Surface),
    ("menu.text", C::Text),
    ("menu.dim", C::Muted),
    ("menu.prompt", C::Foam),
    ("menu.match", C::Love),
    ("menu.selected-row", C::HighlightMed),
    ("menu.cursor", C::Rose),
    ("tree.background", C::Surface),
    ("tree.text", C::Text),
    ("tree.dim", C::Muted),
    ("tree.branch", C::Foam),
    ("tree.header", C::Pine),
    ("tree.selected-row", C::HighlightMed),
    ("tree.parent-row", C::HighlightLow),
    ("panel.background", C::Surface),
    ("panel.header", C::Overlay),
    ("panel.header-focused", C::HighlightMed),
    ("panel.text", C::Text),
    ("panel.muted", C::Subtle),
    ("panel.accent", C::Foam),
    ("panel.heading", C::Iris),
    ("panel.code", C::Pine),
    ("panel.code-background", C::Overlay),
    ("panel.link", C::Foam),
    ("panel.error", C::Love),
    ("panel.warning", C::Gold),
    ("panel.success", C::Pine),
    ("divider", C::HighlightMed),
    ("status.background", C::Surface),
    ("status.near-edge", C::HighlightHigh),
    ("status.further-in", C::HighlightMed),
    ("status.text", C::Text),
    ("status.message", C::Subtle),
    ("status.badge-text", C::Base),
    ("status.normal", C::Rose),
    ("status.insert", C::Foam),
    ("terminal.background", C::Surface),
    ("terminal.foreground", C::Text),
    ("terminal.header", C::Overlay),
    ("terminal.header-text", C::Subtle),
    // Rosé Pine's terminal ports, for dark and light variants alike.
    ("terminal.ansi-0", C::Overlay),
    ("terminal.ansi-1", C::Love),
    ("terminal.ansi-2", C::Pine),
    ("terminal.ansi-3", C::Gold),
    ("terminal.ansi-4", C::Foam),
    ("terminal.ansi-5", C::Iris),
    ("terminal.ansi-6", C::Rose),
    ("terminal.ansi-7", C::Text),
    ("terminal.ansi-8", C::Muted),
    ("terminal.ansi-9", C::Love),
    ("terminal.ansi-10", C::Pine),
    ("terminal.ansi-11", C::Gold),
    ("terminal.ansi-12", C::Foam),
    ("terminal.ansi-13", C::Iris),
    ("terminal.ansi-14", C::Rose),
    ("terminal.ansi-15", C::Text),
];

/// Which color goes with each tree-sitter capture.
const SYNTAX: &[(&str, C)] = &[
    ("attribute", C::Iris),
    ("comment", C::Muted),
    ("constant", C::Gold),
    ("constant.builtin", C::Rose),
    ("constructor", C::Foam),
    ("escape", C::Pine),
    ("function", C::Rose),
    ("function.macro", C::Iris),
    ("keyword", C::Pine),
    ("label", C::Foam),
    ("number", C::Gold),
    ("operator", C::Subtle),
    ("property", C::Foam),
    ("punctuation", C::Subtle),
    ("string", C::Gold),
    ("type", C::Foam),
    ("type.builtin", C::Foam),
    ("variable.builtin", C::Love),
    ("variable.parameter", C::Iris),
];

fn theme(name: &str, variant: &[u32; 15]) -> Theme {
    let colors = |table: &[(&str, C)]| -> Vec<(String, Rgb)> {
        table.iter().map(|(name, c)| (name.to_string(), rgb(variant[*c as usize]))).collect()
    };
    Theme {
        name: name.to_string(),
        base: None,
        colors: colors(SLOTS),
        syntax: colors(SYNTAX),
    }
}
