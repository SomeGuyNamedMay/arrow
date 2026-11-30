//! Themes plugins offer (WIT `themes` interface), and which one is in use.
//!
//! Any plugin may offer themes; the config plugin picks one by name
//! (`config.use-theme`). Since a theme may come from a plugin that loads
//! after the config plugin, the choice is just a name until a theme by that
//! name turns up.
//!
//! A theme can start from another (`base`), so a user can change a few colors
//! of a theme without copying it. Resolving walks that chain from the bottom:
//! Arrow's defaults ([`Palette::DEFAULT`] and the syntax defaults), then each
//! base, then the theme itself.
//!
//! The plugin host calls [`Themes::apply`] after every plugin call. When
//! anything changed (a theme offered or replaced, another chosen), it resolves
//! the chosen theme, hands the palette to [`crate::theme`] and the capture
//! colors to the session's syntax highlighting, through [`Settings`].

use std::collections::BTreeMap;

use iced::Color;

use super::Settings;
use crate::theme::Palette;

/// The theme used when the config plugin doesn't choose one. The bundled
/// themes plugin offers it.
pub const DEFAULT_THEME: &str = "rose-pine-dawn";

/// The longest chain of bases followed, which also stops cycles.
const MAX_BASES: usize = 16;

/// One theme, as a plugin offered it.
#[derive(Debug, Clone)]
pub struct Theme {
    /// The plugin that offered it: the only one that may replace it.
    pub owner: usize,
    pub base: Option<String>,
    /// By slot name, all checked against [`crate::theme::SLOTS`].
    pub colors: Vec<(String, Color)>,
    /// By tree-sitter capture name.
    pub syntax: Vec<(String, Color)>,
}

pub struct Themes {
    themes: BTreeMap<String, Theme>,
    /// The name of the theme to draw with.
    chosen: String,
    /// Bumped by every change; compared with `applied`.
    revision: u64,
    applied: u64,
    /// The chosen theme's palette, as last applied.
    palette: Palette,
}

impl Default for Themes {
    fn default() -> Self {
        Self {
            themes: BTreeMap::new(),
            chosen: DEFAULT_THEME.to_string(),
            revision: 0,
            applied: 0,
            palette: Palette::DEFAULT,
        }
    }
}

impl Themes {
    /// Offer a theme, or replace one `owner` offered before.
    pub fn add(&mut self, name: String, theme: Theme) -> Result<(), String> {
        if name.is_empty() {
            return Err("a theme needs a name".to_string());
        }
        if theme.base.as_deref() == Some(name.as_str()) {
            return Err(format!("theme `{name}` can't start from itself"));
        }
        if let Some(existing) = self.themes.get(&name) {
            if existing.owner != theme.owner {
                return Err(format!("another plugin already offers a theme named `{name}`"));
            }
        }
        self.themes.insert(name, theme);
        self.revision += 1;
        Ok(())
    }

    /// Draw with the theme of this name, now or once it's offered.
    pub fn choose(&mut self, name: String) {
        self.chosen = name;
        self.revision += 1;
    }

    /// The names of the themes offered so far.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.themes.keys().map(String::as_str)
    }

    /// Forget a disabled plugin's themes.
    pub fn remove_all_of(&mut self, owner: usize) {
        let before = self.themes.len();
        self.themes.retain(|_, theme| theme.owner != owner);
        if self.themes.len() != before {
            self.revision += 1;
        }
    }

    /// Why the chosen theme can't be used, if it can't: it, or a theme it
    /// starts from, hasn't been offered. Asked once every plugin has loaded.
    pub fn problem(&self) -> Option<String> {
        let mut name = self.chosen.as_str();
        for _ in 0..MAX_BASES {
            let Some(theme) = self.themes.get(name) else {
                return Some(if name == self.chosen {
                    format!("no plugin offers the theme `{name}`")
                } else {
                    format!("theme `{}` starts from `{name}`, which no plugin offers", self.chosen)
                });
            };
            match &theme.base {
                Some(base) => name = base,
                None => return None,
            }
        }
        Some(format!("theme `{}` has too many bases, or a cycle", self.chosen))
    }

    /// The palette of the theme in use, as last applied.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn palette(&self) -> Palette {
        self.palette
    }

    /// If anything changed since last time, resolve the chosen theme and
    /// start drawing with it: the palette goes to [`crate::theme`], the
    /// capture colors to `settings` (the session rebuilds its syntax).
    pub fn apply(&mut self, settings: &mut Settings) {
        if self.revision == self.applied {
            return;
        }
        self.applied = self.revision;
        let (palette, syntax) = self.resolve();
        self.palette = palette;
        crate::theme::replace(palette);
        if settings.syntax_colors != syntax {
            settings.syntax_colors = syntax;
            settings.syntax_revision += 1;
        }
    }

    /// The chosen theme's palette and capture colors. Missing themes (and
    /// anything past [`MAX_BASES`]) are skipped, leaving the defaults.
    fn resolve(&self) -> (Palette, Vec<(String, Color)>) {
        // From the chosen theme down through its bases...
        let mut chain = Vec::new();
        let mut name = Some(self.chosen.as_str());
        while let Some(theme) = name.and_then(|n| self.themes.get(n)) {
            if chain.len() == MAX_BASES {
                break;
            }
            chain.push(theme);
            name = theme.base.as_deref();
        }
        // ...then applied from the bottom up, so each overrides its base.
        let mut palette = Palette::DEFAULT;
        let mut syntax: Vec<(String, Color)> = Vec::new();
        for theme in chain.iter().rev() {
            for (slot, color) in &theme.colors {
                // Slots were checked when the theme was offered.
                let _ = palette.set(slot, *color);
            }
            for (capture, color) in &theme.syntax {
                syntax.retain(|(c, _)| c != capture);
                syntax.push((capture.clone(), *color));
            }
        }
        (palette, syntax)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(owner: usize, base: Option<&str>, dot: Color) -> Theme {
        Theme {
            owner,
            base: base.map(str::to_string),
            colors: vec![("editor.dot".to_string(), dot)],
            syntax: vec![("keyword".to_string(), dot)],
        }
    }

    #[test]
    fn the_chosen_theme_is_applied_over_its_bases() {
        let red = Color::from_rgb8(255, 0, 0);
        let blue = Color::from_rgb8(0, 0, 255);
        let mut themes = Themes::default();
        let mut settings = Settings::default();

        // Chosen before it's offered: the defaults until it is.
        themes.choose("mine".into());
        themes.apply(&mut settings);
        assert_eq!(themes.palette(), Palette::DEFAULT);
        assert!(themes.problem().unwrap().contains("`mine`"));

        let mut mine = theme(1, Some("base"), blue);
        mine.colors.clear();
        themes.add("mine".into(), mine).unwrap();
        assert!(themes.problem().unwrap().contains("starts from `base`"));
        themes.add("base".into(), theme(2, None, red)).unwrap();
        assert_eq!(themes.problem(), None);
        themes.apply(&mut settings);
        assert_eq!(themes.palette().editor_dot, red, "from the base");
        assert_eq!(settings.syntax_colors, vec![("keyword".to_string(), blue)], "the theme's own wins");

        // Only the owner may replace a theme.
        assert!(themes.add("base".into(), theme(1, None, blue)).is_err());
        themes.add("base".into(), theme(2, None, blue)).unwrap();
        themes.apply(&mut settings);
        assert_eq!(themes.palette().editor_dot, blue);

        // A disabled plugin's themes go, and the defaults come back.
        themes.remove_all_of(2);
        themes.apply(&mut settings);
        assert_eq!(themes.palette().editor_dot, Palette::DEFAULT.editor_dot);
    }

    #[test]
    fn cycles_are_reported_not_followed_forever() {
        let mut themes = Themes::default();
        themes.add("a".into(), theme(1, Some("b"), Color::BLACK)).unwrap();
        themes.add("b".into(), theme(1, Some("a"), Color::WHITE)).unwrap();
        themes.choose("a".into());
        assert!(themes.problem().unwrap().contains("cycle"));
        themes.apply(&mut Settings::default());
    }
}
