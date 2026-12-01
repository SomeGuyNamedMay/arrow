//! Every color Arrow draws with, by name, so themes can set them.
//!
//! Each color is a slot with a name like `editor.background` or
//! `terminal.ansi-1`. Themes come from plugins (WIT `themes` interface, kept
//! in [`crate::plugins::Themes`]); the one in use is resolved into a
//! [`Palette`] and [`replace`]s this one. The views read the palette each
//! time they draw, so a change shows on the next frame.
//!
//! The defaults here are Rosé Pine Dawn (<https://rosepinetheme.com>), the
//! default theme.
//! They're what the window shows while plugins load, and what a theme gets
//! for any slot it leaves out.
//!
//! The palette is one per process, kept here rather than handed through every
//! view: everything drawn in the window uses the same colors, and the views
//! are called from many places.

use std::sync::RwLock;

use iced::Color;

/// Declares the palette: each field, its slot name and its default color.
macro_rules! palette {
    ($($field:ident: $slot:literal = ($r:literal, $g:literal, $b:literal),)*) => {
        /// The colors, read with [`palette`].
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Palette {
            $(pub $field: Color,)*
        }

        impl Palette {
            pub const DEFAULT: Self = Self {
                $($field: Color::from_rgb8($r, $g, $b),)*
            };

            /// Set the slot with this name. Unknown names are an error, so a
            /// typo in the config shows up.
            pub fn set(&mut self, slot: &str, color: Color) -> Result<(), String> {
                match slot {
                    $($slot => self.$field = color,)*
                    _ => return Err(format!("no color slot `{slot}`; see `themes.color-slots`")),
                }
                Ok(())
            }
        }

        /// Every slot's name, in the order declared.
        pub const SLOTS: &[&str] = &[$($slot,)*];
    };
}

palette! {
    // The text being edited.
    editor_background: "editor.background" = (250, 244, 237),
    editor_text: "editor.text" = (87, 82, 121),
    editor_gutter: "editor.gutter" = (152, 147, 165),
    editor_dot: "editor.dot" = (215, 130, 126),
    editor_dot_text: "editor.dot-text" = (250, 244, 237),
    editor_insert_dot: "editor.insert-dot" = (86, 148, 159),
    editor_code_background: "editor.code-background" = (242, 233, 225),
    // Menus, like the command menu.
    menu_background: "menu.background" = (255, 250, 243),
    menu_text: "menu.text" = (87, 82, 121),
    menu_dim: "menu.dim" = (152, 147, 165),
    menu_prompt: "menu.prompt" = (86, 148, 159),
    menu_match: "menu.match" = (180, 99, 122),
    menu_selected_row: "menu.selected-row" = (223, 218, 217),
    menu_cursor: "menu.cursor" = (215, 130, 126),
    // Tree menus, like the file manager.
    tree_background: "tree.background" = (255, 250, 243),
    tree_text: "tree.text" = (87, 82, 121),
    tree_dim: "tree.dim" = (152, 147, 165),
    tree_branch: "tree.branch" = (86, 148, 159),
    tree_header: "tree.header" = (40, 105, 131),
    tree_selected_row: "tree.selected-row" = (223, 218, 217),
    tree_parent_row: "tree.parent-row" = (244, 237, 232),
    // Plugins' panels, and the roles their text uses.
    panel_background: "panel.background" = (255, 250, 243),
    panel_header: "panel.header" = (242, 233, 225),
    panel_header_focused: "panel.header-focused" = (223, 218, 217),
    panel_text: "panel.text" = (87, 82, 121),
    panel_muted: "panel.muted" = (121, 117, 147),
    panel_accent: "panel.accent" = (86, 148, 159),
    panel_heading: "panel.heading" = (144, 122, 169),
    panel_code: "panel.code" = (40, 105, 131),
    panel_code_background: "panel.code-background" = (242, 233, 225),
    panel_link: "panel.link" = (86, 148, 159),
    panel_error: "panel.error" = (180, 99, 122),
    panel_warning: "panel.warning" = (234, 157, 52),
    panel_success: "panel.success" = (40, 105, 131),
    // The line between the editor and a panel.
    divider: "divider" = (223, 218, 217),
    // The status bar.
    status_background: "status.background" = (255, 250, 243),
    status_near_edge: "status.near-edge" = (206, 202, 205),
    status_further_in: "status.further-in" = (223, 218, 217),
    status_text: "status.text" = (87, 82, 121),
    status_message: "status.message" = (121, 117, 147),
    status_badge_text: "status.badge-text" = (250, 244, 237),
    status_normal: "status.normal" = (215, 130, 126),
    status_insert: "status.insert" = (86, 148, 159),
    // The terminal, and the 16 colors programs in it use.
    terminal_background: "terminal.background" = (255, 250, 243),
    terminal_foreground: "terminal.foreground" = (87, 82, 121),
    terminal_header: "terminal.header" = (242, 233, 225),
    terminal_header_text: "terminal.header-text" = (121, 117, 147),
    terminal_ansi_0: "terminal.ansi-0" = (242, 233, 225),
    terminal_ansi_1: "terminal.ansi-1" = (180, 99, 122),
    terminal_ansi_2: "terminal.ansi-2" = (40, 105, 131),
    terminal_ansi_3: "terminal.ansi-3" = (234, 157, 52),
    terminal_ansi_4: "terminal.ansi-4" = (86, 148, 159),
    terminal_ansi_5: "terminal.ansi-5" = (144, 122, 169),
    terminal_ansi_6: "terminal.ansi-6" = (215, 130, 126),
    terminal_ansi_7: "terminal.ansi-7" = (87, 82, 121),
    terminal_ansi_8: "terminal.ansi-8" = (152, 147, 165),
    terminal_ansi_9: "terminal.ansi-9" = (180, 99, 122),
    terminal_ansi_10: "terminal.ansi-10" = (40, 105, 131),
    terminal_ansi_11: "terminal.ansi-11" = (234, 157, 52),
    terminal_ansi_12: "terminal.ansi-12" = (86, 148, 159),
    terminal_ansi_13: "terminal.ansi-13" = (144, 122, 169),
    terminal_ansi_14: "terminal.ansi-14" = (215, 130, 126),
    terminal_ansi_15: "terminal.ansi-15" = (87, 82, 121),
}

impl Palette {
    /// The terminal's 16 basic colors, in ANSI order.
    pub fn ansi(&self) -> [Color; 16] {
        [
            self.terminal_ansi_0,
            self.terminal_ansi_1,
            self.terminal_ansi_2,
            self.terminal_ansi_3,
            self.terminal_ansi_4,
            self.terminal_ansi_5,
            self.terminal_ansi_6,
            self.terminal_ansi_7,
            self.terminal_ansi_8,
            self.terminal_ansi_9,
            self.terminal_ansi_10,
            self.terminal_ansi_11,
            self.terminal_ansi_12,
            self.terminal_ansi_13,
            self.terminal_ansi_14,
            self.terminal_ansi_15,
        ]
    }
}

static PALETTE: RwLock<Palette> = RwLock::new(Palette::DEFAULT);

/// The colors to draw with now.
pub fn palette() -> Palette {
    *PALETTE.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Draw with this palette from now on.
pub fn replace(palette: Palette) {
    *PALETTE.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = palette;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_set_by_name() {
        let mut palette = Palette::DEFAULT;
        let red = Color::from_rgb8(255, 0, 0);
        palette.set("terminal.ansi-1", red).unwrap();
        assert_eq!(palette.ansi()[1], red);
        assert!(palette.set("editor.bakground", red).is_err(), "typos are reported");
        assert!(SLOTS.contains(&"status.insert"));
        assert_eq!(SLOTS.len(), 63);
    }
}
