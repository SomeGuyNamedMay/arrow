//! Kakoune-style modal text editor component for iced.
//!
//! [`editor`] holds the buffer, selection, mode and undo history; this module
//! draws them. Editing commands and key bindings come from plugins, and so
//! do [`decorations`]: styles, concealed text and bigger lines, drawn here
//! over the syntax colors.

mod decorations;
mod editor;

use crate::theme;
use std::cell::Cell;

use std::f32::consts::FRAC_PI_2;

use iced::font::{Style as FontStyle, Weight};
use iced::gradient::{self, Gradient};
use iced::widget::text::{LineHeight, Span, Wrapping};
use iced::widget::{Column, container, responsive, rich_text, row, span, text};
use iced::{Color, Element, Fill, Font, Radians, Size};

pub use decorations::{Decoration, LineStyle, LineText, Look, Reveal};
use decorations::LineLook;
pub use editor::{Editor, Selection};

use crate::plugins::ui_types::Role;
use crate::syntax::{Highlighter, SyntaxTree};

const FONT_SIZE: f32 = 15.0;
/// The height of a line at normal size. Decorations can make a line bigger
/// (a Markdown heading, say), which scales its height too.
const LINE_HEIGHT: f32 = 20.0;
const PADDING: f32 = 10.0;
/// The smallest a line can be scaled to, which bounds how many fit. Small
/// enough for the code lens view, which shrinks all but a file's outline
/// to slivers (the decorations' 10% floor).
const MIN_SCALE: f32 = 0.1;

/// Width of an insert-mode bar, as a fraction of one character.
const BAR_WIDTH: f32 = 0.2;

/// A modal, selection-first text editor modelled on Kakoune. Cheap to clone.
#[derive(Clone)]
pub struct TextEditor {
    editor: Editor,
    /// First visible line. Adjusted while drawing to keep the cursor in view.
    top_line: Cell<usize>,
    /// Colors the text, if the buffer has a language. Kept in step with the
    /// text by the session's syntax tree.
    highlighter: Option<Highlighter>,
    /// The buffer's latest syntax tree, for plugins' queries (WIT `syntax`).
    syntax_tree: Option<SyntaxTree>,
}

/// How a run of characters is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Plain,
    /// Covered by a dot (normal mode).
    Dot,
    /// Just after a dot's insertion point (insert mode): a bar is drawn on its
    /// left edge, between it and the character before.
    Bar,
}

/// Everything that decides how one character is drawn, so runs of equal
/// ones can share a span.
type Appearance = (Style, Option<Color>, Look);

impl Default for TextEditor {
    fn default() -> Self {
        Self::new("")
    }
}

impl TextEditor {
    pub fn new(text: &str) -> Self {
        Self {
            editor: Editor::new(text),
            top_line: Cell::new(0),
            highlighter: None,
            syntax_tree: None,
        }
    }

    pub fn set_highlighter(&mut self, highlighter: Option<Highlighter>) {
        self.highlighter = highlighter;
    }

    #[cfg(test)]
    pub fn highlighter(&self) -> Option<&Highlighter> {
        self.highlighter.as_ref()
    }

    pub fn set_syntax_tree(&mut self, tree: Option<SyntaxTree>) {
        self.syntax_tree = tree;
    }

    pub fn syntax_tree(&self) -> Option<&SyntaxTree> {
        self.syntax_tree.as_ref()
    }

    pub fn editor(&self) -> &Editor {
        &self.editor
    }

    pub fn editor_mut(&mut self) -> &mut Editor {
        &mut self.editor
    }

    pub fn view<'a, Message: 'a>(&'a self) -> Element<'a, Message> {
        // Lines aren't wrapped, so a long one is wider than the editor. Clip
        // it to the editor's own area, or it would be drawn over whatever is
        // beside the editor (a plugin's panel, say).
        let buffer = container(responsive(move |size| self.view_lines(size)))
            .padding(PADDING)
            .width(Fill)
            .height(Fill)
            .clip(true)
            .style(|_| container::Style {
                background: Some(theme::palette().editor_background.into()),
                text_color: Some(theme::palette().editor_text),
                ..Default::default()
            });

        buffer.into()
    }

    /// Draw only the lines that fit, scrolled so the cursor is visible.
    fn view_lines<'a, Message: 'a>(&'a self, size: Size) -> Element<'a, Message> {
        let editor = &self.editor;
        let line_count = editor.line_count();
        let (cursor_line, _) = editor.cursor_position();
        // Performance: the palette sits behind a lock and is about a hundred
        // colors, so copy it once per draw instead of once per span.
        let palette = theme::palette();
        // Lines plugins made bigger or shaded; most are neither.
        let line_looks = editor.decorations().line_looks(editor.rope());
        // Performance: borrowed, not cloned. A look can hold strings (a sign,
        // text after the line), and the scrolling below asks for heights of
        // up to a screenful of lines.
        let plain = LineLook::default();
        let look_of = |n: usize| line_looks.get(&n).unwrap_or(&plain);
        let height_of = |n: usize| LINE_HEIGHT * look_of(n).scale;

        // Scroll just enough to show the cursor's line.
        let mut top = self.top_line.get().min(line_count - 1);
        if cursor_line < top {
            top = cursor_line;
        } else {
            // More lines than fit at the smallest size are never needed, so
            // a jump far down doesn't add up every line in between.
            let most = (size.height / (LINE_HEIGHT * MIN_SCALE)).ceil() as usize + 1;
            top = top.max(cursor_line.saturating_sub(most));
            let mut used: f32 = (top..=cursor_line).map(height_of).sum();
            while used > size.height && top < cursor_line {
                used -= height_of(top);
                top += 1;
            }
        }
        self.top_line.set(top);

        // As many whole lines as fit, and at least one.
        let mut bottom = top;
        let mut used = 0.0;
        while bottom < line_count {
            let height = height_of(bottom);
            if bottom > top && used + height > size.height {
                break;
            }
            used += height;
            bottom += 1;
        }

        let gutter_width = line_count.to_string().len();
        // Room for plugins' signs (git's +, ~ and -, say) while there are any.
        let sign_width = if editor.decorations().has_signs() { 2 } else { 0 };
        // Colors for the visible lines only, newlines included.
        let first = editor.line_start(top);
        let shown = first..(editor.line_end(bottom - 1) + 1).min(editor.len());
        // Performance: only the decorations on screen. Each line below looks
        // through these instead of every decoration in the buffer, which can
        // be thousands (diagnostics, git hunks, Markdown conceals).
        let visible: Vec<&Decoration> = editor.decorations().touching(shown.start, shown.end + 1).collect();
        let colors = match &self.highlighter {
            Some(highlighter) => highlighter.colors(editor.rope(), shown),
            None => Vec::new(),
        };
        let lines = (top..bottom).map(|n| {
            let look = look_of(n);
            // A line shrunk below normal (the code lens view's slivers) has
            // no room for a readable number or sign: blanks keep the
            // gutter's width, so its text still lines up with the rest.
            let shrunk = look.scale < 1.0;
            let sign: Element<'a, Message> = if sign_width > 0 {
                let (mark, color) = match &look.sign {
                    Some(sign) if !shrunk => (sign.text.as_str(), role_color(&palette, sign.role)),
                    _ => ("", palette.editor_gutter),
                };
                text(format!("{mark:<sign_width$}"))
                    .font(Font::MONOSPACE)
                    .size(FONT_SIZE)
                    .line_height(LineHeight::Absolute((LINE_HEIGHT * look.scale).into()))
                    .color(color)
                    .into()
            } else {
                row![].into()
            };
            let line_height = LineHeight::Absolute((LINE_HEIGHT * look.scale).into());
            // The line's newline, or one past the end if the text doesn't end with one.
            let (start, end) = (editor.line_start(n), editor.line_end(n));
            let label = if shrunk { String::new() } else { (n + 1).to_string() };
            let number = text(format!("{label:>gutter_width$} "))
                .font(Font::MONOSPACE)
                .size(FONT_SIZE)
                .line_height(line_height)
                .color(if n == cursor_line { palette.editor_text } else { palette.editor_gutter });
            let color = |i: usize| colors.get(i - first).copied().flatten();
            let mut spans = self.line_spans(start, end, &visible, &palette, color);
            // Text after the line, dimmed and set apart from the line's own.
            if let Some(after) = &look.after {
                spans.push(
                    span(format!("   {}", after.text))
                        .color(role_color(&palette, after.role))
                        .font(Font {
                            style: FontStyle::Italic,
                            ..Font::MONOSPACE
                        }),
                );
            }
            let content = rich_text(spans)
                .font(Font::MONOSPACE)
                .size(FONT_SIZE * look.scale)
                .line_height(line_height)
                .wrapping(Wrapping::None);
            // Exactly its height: a glyph from a fallback font (a concealed
            // `→`, say) has taller metrics, and would otherwise make its line
            // taller than the rest and throw off the scrolling's sums.
            let line = container(row![sign, number, content])
                .width(Fill)
                .height(LINE_HEIGHT * look.scale)
                .clip(true);
            if look.code_background {
                line.style(move |_| container::Style {
                    background: Some(palette.editor_code_background.into()),
                    ..Default::default()
                })
                .into()
            } else {
                line.into()
            }
        });

        Column::with_children(lines).into()
    }

    /// Spans for one line (`start..=end`, where `end` is its newline): every
    /// character a dot covers drawn the same way, the rest in its syntax
    /// color (`color`, by character index), with decorations over both, and
    /// concealed text drawn as its replacement. `visible` holds at least the
    /// decorations touching the line, in drawing order.
    fn line_spans(
        &self,
        start: usize,
        end: usize,
        visible: &[&Decoration],
        palette: &theme::Palette,
        color: impl Fn(usize) -> Option<Color>,
    ) -> Vec<Span<'static, (), Font>> {
        let editor = &self.editor;
        // The line itself, with its newline if it has one.
        let chars: Vec<char> = editor
            .rope()
            .slice(start..(end + 1).min(editor.len()))
            .chars()
            .collect();
        // Only the dots that touch this line matter.
        let dots: Vec<_> = editor
            .dots()
            .iter()
            .filter(|dot| dot.start() <= end && dot.end() >= start)
            .copied()
            .collect();
        // Typing modes draw each dot at its insertion point only.
        let inserting = editor.inserting();

        let style_of = |i: usize| {
            if inserting {
                // Text is typed before the cursor's character, so the bar goes
                // on that character's left edge.
                if dots.iter().any(|dot| dot.cursor == i) {
                    Style::Bar
                } else {
                    Style::Plain
                }
            } else if dots.iter().any(|dot| dot.contains(i)) {
                Style::Dot
            } else {
                Style::Plain
            }
        };

        // Decorations on this line, and how each character looks under them.
        let decorations: Vec<&Decoration> = visible
            .iter()
            .copied()
            .filter(|d| d.start < end + 1 && d.end > start)
            .collect();
        let look_at = |i: usize| {
            decorations
                .iter()
                .filter(|d| d.start <= i && i < d.end)
                .fold(Look::default(), |look, d| look.over(d.look))
        };
        let concealed = self.concealed(&decorations, start, end, !dots.is_empty());

        let mut spans = Vec::new();
        let mut run = String::new();
        let mut run_look: Appearance = (style_of(start), color(start), look_at(start));
        let mut i = start;
        while i <= end {
            if let Some((from, to, replacement)) = concealed.iter().find(|(from, to, _)| (*from..*to).contains(&i)) {
                if !run.is_empty() {
                    spans.push(styled_span(palette, std::mem::take(&mut run), run_look));
                }
                // Drawn once, where the concealed text starts.
                if *from == i && !replacement.is_empty() {
                    let style = if inserting {
                        if dots.iter().any(|dot| (*from..*to).contains(&dot.cursor)) {
                            Style::Bar
                        } else {
                            Style::Plain
                        }
                    } else if dots.iter().any(|dot| dot.start() < *to && dot.end() >= *from) {
                        Style::Dot
                    } else {
                        Style::Plain
                    };
                    spans.push(styled_span(palette, replacement.clone(), (style, color(*from), look_at(*from))));
                }
                i = *to;
                continue;
            }
            let look = (style_of(i), color(i), look_at(i));
            // A bar is drawn across its span's left edge, so each bar character
            // gets a span of its own.
            if (look != run_look || look.0 == Style::Bar) && !run.is_empty() {
                spans.push(styled_span(palette, std::mem::take(&mut run), run_look));
            }
            run_look = look;
            // Show the newline (or the end of the text) as a space so it can carry
            // a dot.
            run.push(match chars.get(i - start) {
                Some('\n' | '\t') | None => ' ',
                Some(&c) => c,
            });
            i += 1;
        }
        if !run.is_empty() {
            spans.push(styled_span(palette, run, run_look));
        }
        spans
    }

    /// The parts of line `start..=end` drawn as something else: (from, to,
    /// what to draw). Only within the line, never its newline. A concealed
    /// part shows as it is while its `reveal` rule holds.
    fn concealed(
        &self,
        decorations: &[&Decoration],
        start: usize,
        end: usize,
        dot_on_line: bool,
    ) -> Vec<(usize, usize, String)> {
        let editor = &self.editor;
        let rope = editor.rope();
        let line_of = |i: usize| rope.char_to_line(i.min(rope.len_chars()));
        decorations
            .iter()
            .filter_map(|d| {
                let replacement = d.conceal.as_ref()?;
                let revealed = match d.reveal {
                    Reveal::Never => false,
                    Reveal::CursorLine if d.start >= start && d.end <= end + 1 => dot_on_line,
                    // Spread over several lines: any of them.
                    Reveal::CursorLine => {
                        let lines = line_of(d.start)..=line_of(d.end.saturating_sub(1));
                        editor
                            .dots()
                            .iter()
                            .any(|dot| line_of(dot.start()) <= *lines.end() && line_of(dot.end()) >= *lines.start())
                    }
                    Reveal::Dot => editor.dots().iter().any(|dot| dot.start() < d.end && dot.end() >= d.start),
                };
                let (from, to) = (d.start.max(start), d.end.min(end));
                if revealed || from >= to {
                    return None;
                }
                // A part carried over from the line before is just hidden.
                let mut text = if d.start >= start { replacement.clone() } else { String::new() };
                let width = text.chars().count();
                if d.pad && width < to - from {
                    text.extend(std::iter::repeat_n(' ', to - from - width));
                }
                Some((from, to, text))
            })
            .collect()
    }
}

/// The color for a decoration's role: the editor's text color for normal
/// text, and the colors panels use for the rest, so plugins' text looks the
/// same in both. Takes the palette the caller already copied (see
/// `view_lines`) rather than locking and copying it again.
fn role_color(palette: &theme::Palette, role: Role) -> Color {
    match role {
        Role::Normal => palette.editor_text,
        Role::Muted => palette.panel_muted,
        Role::Accent => palette.panel_accent,
        Role::Heading => palette.panel_heading,
        Role::Code => palette.panel_code,
        Role::Link => palette.panel_link,
        Role::Error => palette.panel_error,
        Role::Warning => palette.panel_warning,
        Role::Success => palette.panel_success,
    }
}

/// A span in a style: its decoration's look over its syntax color. Text under
/// a dot is always drawn in the dot's text color, so it stays readable.
fn styled_span(palette: &theme::Palette, content: String, (style, color, look): Appearance) -> Span<'static, (), Font> {
    let font = Font {
        weight: if look.bold { Weight::Bold } else { Weight::Normal },
        style: if look.italic { FontStyle::Italic } else { FontStyle::Normal },
        ..Font::MONOSPACE
    };
    let mut span = span(content)
        .font(font)
        .underline(look.underline)
        .strikethrough(look.strikethrough);
    if let Some(color) = look.role.map(|role| role_color(palette, role)).or(color) {
        span = span.color(color);
    }
    if look.code_background {
        span = span.background(palette.editor_code_background);
    }
    match style {
        Style::Plain => span,
        Style::Dot => span.background(palette.editor_dot).color(palette.editor_dot_text),
        Style::Bar => span.background(bar(palette)),
    }
}

/// A thin bar on the left edge of a character, drawn as a background that is
/// solid for the first fifth of its width and clear for the rest. This draws a
/// bar between two characters without shifting any text.
fn bar(palette: &theme::Palette) -> Gradient {
    // Stops at the same offset replace each other, so the hard edge uses two
    // stops a hundredth apart.
    let clear = Color {
        a: 0.0,
        ..palette.editor_insert_dot
    };
    Gradient::Linear(
        // A quarter turn points the gradient from left to right.
        gradient::Linear::new(Radians(FRAC_PI_2))
            .add_stop(0.0, palette.editor_insert_dot)
            .add_stop(BAR_WIDTH, palette.editor_insert_dot)
            .add_stop(BAR_WIDTH + 0.01, clear)
            .add_stop(1.0, clear),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conceal(start: usize, end: usize, with: &str, reveal: Reveal) -> Decoration {
        Decoration {
            start,
            end,
            look: Look::default(),
            conceal: Some(with.to_string()),
            pad: false,
            reveal,
        }
    }

    /// The text of line `n` as drawn.
    fn drawn(editor: &TextEditor, n: usize) -> String {
        let e = editor.editor();
        let all: Vec<&Decoration> = e.decorations().touching(0, usize::MAX).collect();
        let spans = editor.line_spans(e.line_start(n), e.line_end(n), &all, &theme::palette(), |_| None);
        spans.iter().map(|s| s.text.to_string()).collect()
    }

    #[test]
    fn concealed_text_is_drawn_as_its_replacement_until_revealed() {
        let mut editor = TextEditor::new("f x -> y\nnext\n");
        let mut arrow = conceal(4, 6, "→", Reveal::Dot);
        arrow.pad = true;
        let len = editor.editor().len();
        editor.editor_mut().decorations_mut().set(1, "c", vec![arrow, conceal(0, 1, "", Reveal::CursorLine)], Vec::new(), len);

        // The dot is on the next line: both concealed, the arrow padded.
        editor.editor_mut().set_selection(Selection::point(10));
        assert_eq!(drawn(&editor, 0), " x →  y ");
        // On this line but off the arrow: the line's own is revealed.
        editor.editor_mut().set_selection(Selection::point(2));
        assert_eq!(drawn(&editor, 0), "f x →  y ");
        // On the arrow: it shows as it is.
        editor.editor_mut().set_selection(Selection::point(5));
        assert_eq!(drawn(&editor, 0), "f x -> y ");
    }
}
