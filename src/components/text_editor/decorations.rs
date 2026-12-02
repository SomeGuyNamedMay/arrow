//! Decorations: how parts of a buffer are drawn, set by plugins (WIT
//! `decorations` interface) and kept with the buffer's text.
//!
//! Each plugin keeps its decorations in named layers. The host only stores
//! them, moves them along when the text changes, and draws them; what they
//! are is the plugins' business. On an edit, decorations after it shift with
//! the text and the ones it touched are dropped (a plugin usually recomputes
//! them from the `buffer-changed` event that follows), so what's drawn never
//! points at the wrong text.
//!
//! Layers are shared behind an [`Arc`], so cloning the editor for the
//! window's `Frame` doesn't copy them.

use std::collections::HashMap;
use std::sync::Arc;

use ropey::Rope;

use crate::plugins::ui_types::Role;

/// How decorated text looks. Fields a decoration leaves unset keep what's
/// under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// Its color, from the theme. None: the syntax color.
    pub role: Option<Role>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub code_background: bool,
}

impl Look {
    /// `other` drawn over this: its color wins, and styles add up.
    pub fn over(self, other: Look) -> Look {
        Look {
            role: other.role.or(self.role),
            bold: self.bold || other.bold,
            italic: self.italic || other.italic,
            underline: self.underline || other.underline,
            strikethrough: self.strikethrough || other.strikethrough,
            code_background: self.code_background || other.code_background,
        }
    }
}

/// When concealed text shows as it really is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reveal {
    Never,
    /// While a dot is on one of its lines.
    CursorLine,
    /// While a dot touches it.
    Dot,
}

/// Text drawn differently, or instead of what's there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoration {
    /// Characters `start..end`, end exclusive.
    pub start: usize,
    pub end: usize,
    pub look: Look,
    /// Drawn instead of the text: "" hides it.
    pub conceal: Option<String>,
    /// Pad the replacement to the width of what it replaces.
    pub pad: bool,
    pub reveal: Reveal,
}

/// A little text in a theme color: a gutter sign, or text after a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineText {
    pub text: String,
    pub role: Role,
}

/// A whole line drawn bigger or shaded, marked in the gutter, or followed by
/// text that isn't in the buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineStyle {
    /// A character on the line; the style moves with it.
    pub at: usize,
    /// Percent of the normal size, 10 to 300.
    pub scale: u16,
    pub code_background: bool,
    /// Before the line number, cut to two characters.
    pub sign: Option<LineText>,
    pub after: Option<LineText>,
}

/// What a line's styles add up to.
#[derive(Clone, Debug, PartialEq)]
pub struct LineLook {
    /// 1.0 is normal.
    pub scale: f32,
    pub code_background: bool,
    /// The last sign and text-after set for the line win.
    pub sign: Option<LineText>,
    pub after: Option<LineText>,
}

impl Default for LineLook {
    fn default() -> Self {
        Self {
            scale: 1.0,
            code_background: false,
            sign: None,
            after: None,
        }
    }
}

#[derive(Clone, Debug)]
struct Layer {
    /// The plugin that set it.
    owner: usize,
    name: String,
    decorations: Vec<Decoration>,
    lines: Vec<LineStyle>,
}

/// A buffer's decorations, by layer, in the order layers were first set.
#[derive(Clone, Debug, Default)]
pub struct Decorations {
    layers: Arc<Vec<Layer>>,
}

impl Decorations {
    /// Replace layer `name` of plugin `owner`. Ranges past `len` (the text's
    /// length) or empty are dropped; scales are kept to 10–300%.
    pub fn set(&mut self, owner: usize, name: &str, mut decorations: Vec<Decoration>, mut lines: Vec<LineStyle>, len: usize) {
        decorations.retain(|d| d.start < d.end && d.end <= len);
        lines.retain(|l| l.at < len.max(1));
        for line in &mut lines {
            // As small as the code lens view's slivers (the view's
            // `MIN_SCALE`), as big as a large heading.
            line.scale = line.scale.clamp(10, 300);
            if let Some(sign) = &mut line.sign {
                sign.text = sign.text.chars().take(2).collect();
            }
        }
        let layers = Arc::make_mut(&mut self.layers);
        match layers.iter_mut().find(|l| l.owner == owner && l.name == name) {
            Some(layer) => {
                layer.decorations = decorations;
                layer.lines = lines;
            }
            None => layers.push(Layer {
                owner,
                name: name.to_string(),
                decorations,
                lines,
            }),
        }
    }

    pub fn clear(&mut self, owner: usize, name: &str) {
        if self.layers.iter().any(|l| l.owner == owner && l.name == name) {
            Arc::make_mut(&mut self.layers).retain(|l| !(l.owner == owner && l.name == name));
        }
    }

    /// Forget every layer of a plugin (it was disabled).
    pub fn remove_all_of(&mut self, owner: usize) {
        if self.layers.iter().any(|l| l.owner == owner) {
            Arc::make_mut(&mut self.layers).retain(|l| l.owner != owner);
        }
    }

    /// Forget every decoration, keeping nothing (the whole text was replaced).
    pub fn clear_all(&mut self) {
        if !self.layers.is_empty() {
            self.layers = Arc::default();
        }
    }

    /// The text's `start..end` was replaced by `inserted` characters: move
    /// what comes after along, and drop what the change touched.
    pub fn shift(&mut self, start: usize, end: usize, inserted: usize) {
        if self.layers.is_empty() {
            return;
        }
        let moved = |pos: usize| pos - (end - start) + inserted;
        for layer in Arc::make_mut(&mut self.layers) {
            layer.decorations.retain_mut(|d| {
                if d.end <= start {
                    true
                } else if d.start >= end {
                    d.start = moved(d.start);
                    d.end = moved(d.end);
                    true
                } else {
                    // The change was inside it, or overlapped it.
                    false
                }
            });
            layer.lines.retain_mut(|line| {
                if line.at < start {
                    true
                } else if line.at >= end {
                    line.at = moved(line.at);
                    true
                } else {
                    false
                }
            });
        }
    }

    /// Every decoration touching characters `start..end`, in drawing order
    /// (later ones win).
    pub fn touching(&self, start: usize, end: usize) -> impl Iterator<Item = &Decoration> {
        self.layers
            .iter()
            .flat_map(|layer| &layer.decorations)
            .filter(move |d| d.start < end && d.end > start)
    }

    /// Each styled line's look, by line number.
    pub fn line_looks(&self, rope: &Rope) -> HashMap<usize, LineLook> {
        let mut looks: HashMap<usize, LineLook> = HashMap::new();
        for line in self.layers.iter().flat_map(|layer| &layer.lines) {
            if line.at >= rope.len_chars().max(1) {
                continue;
            }
            let number = rope.char_to_line(line.at.min(rope.len_chars()));
            let first = !looks.contains_key(&number);
            let look = looks.entry(number).or_default();
            // The biggest scale on a line wins, whatever order the layers
            // are in: the first style sets it, later ones only raise it. (A
            // style at 100% beats a smaller one, as the code lens view's
            // full-size cursor line needs.)
            let scale = f32::from(line.scale) / 100.0;
            if first || scale > look.scale {
                look.scale = scale;
            }
            look.code_background |= line.code_background;
            if line.sign.is_some() {
                look.sign = line.sign.clone();
            }
            if line.after.is_some() {
                look.after = line.after.clone();
            }
        }
        looks
    }

    /// Whether any line has a gutter sign, so the gutter makes room.
    pub fn has_signs(&self) -> bool {
        self.layers.iter().flat_map(|layer| &layer.lines).any(|line| line.sign.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoration(start: usize, end: usize) -> Decoration {
        Decoration {
            start,
            end,
            look: Look::default(),
            conceal: None,
            pad: false,
            reveal: Reveal::Never,
        }
    }

    fn ranges(decorations: &Decorations) -> Vec<(usize, usize)> {
        decorations.touching(0, usize::MAX).map(|d| (d.start, d.end)).collect()
    }

    #[test]
    fn edits_move_what_follows_and_drop_what_they_touch() {
        let mut decorations = Decorations::default();
        let all = vec![decoration(0, 2), decoration(4, 6), decoration(10, 12)];
        decorations.set(1, "a", all, Vec::new(), 20);

        // Typing two characters at 3, between the first two.
        decorations.shift(3, 3, 2);
        assert_eq!(ranges(&decorations), [(0, 2), (6, 8), (12, 14)]);
        // Deleting 7..13 overlaps the last two.
        decorations.shift(7, 13, 0);
        assert_eq!(ranges(&decorations), [(0, 2)]);
        // Typing right after one leaves it alone; typing inside drops it.
        decorations.shift(2, 2, 1);
        assert_eq!(ranges(&decorations), [(0, 2)]);
        decorations.shift(1, 1, 1);
        assert!(ranges(&decorations).is_empty());
    }

    #[test]
    fn layers_are_per_plugin_and_replaced_whole() {
        let mut decorations = Decorations::default();
        decorations.set(1, "a", vec![decoration(0, 1)], Vec::new(), 10);
        decorations.set(2, "a", vec![decoration(1, 2)], Vec::new(), 10);
        decorations.set(1, "a", vec![decoration(3, 4), decoration(8, 20)], Vec::new(), 10);
        assert_eq!(ranges(&decorations), [(3, 4), (1, 2)], "replaced, and past the end dropped");
        decorations.remove_all_of(1);
        assert_eq!(ranges(&decorations), [(1, 2)]);
    }

    #[test]
    fn line_styles_follow_their_line() {
        let rope = Rope::from_str("# a\nb\nc\n");
        let mut decorations = Decorations::default();
        let style = |at, scale| LineStyle {
            at,
            scale,
            code_background: false,
            sign: None,
            after: None,
        };
        decorations.set(1, "a", Vec::new(), vec![style(0, 150), style(6, 400), style(4, 100), style(4, 5)], rope.len_chars());
        let looks = decorations.line_looks(&rope);
        assert_eq!(looks[&0].scale, 1.5);
        assert_eq!(looks[&2].scale, 3.0, "kept to 300%");
        assert_eq!(looks[&1].scale, 1.0, "100% set first still beats a smaller one (kept to 10%)");
        // A new line typed above moves them down.
        decorations.shift(0, 0, 2);
        let rope = Rope::from_str("x\n# a\nb\nc\n");
        assert_eq!(decorations.line_looks(&rope)[&1].scale, 1.5);
    }
}
