//! The inline preview: Markdown drawn styled in the buffer itself, through
//! the host's `decorations` interface. Headings are bigger and bold, emphasis
//! is italic, code has its background, links are underlined, and the markup
//! around them (`#`, `**`, `` ` ``, `[`, `](url)`) is hidden. Hidden markup
//! shows again on the line the cursor is on (`reveal: cursor-line`), so it
//! can be edited.
//!
//! The text is parsed again on every change. pulldown-cmark reports byte
//! ranges, and decorations are in characters, so [`Builder`] converts.

use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag};

use crate::arrow::plugin::decorations::{self, Decoration, LineStyle, Reveal};
use crate::arrow::plugin::types::Role;

/// The layer this plugin's inline decorations live in.
pub const LAYER: &str = "markdown";

/// Decorate the current buffer's Markdown, `text`.
pub fn decorate(text: &str) {
    let mut builder = Builder::new(text);
    builder.build();
    decorations::set_layer(LAYER, &builder.decorations, &builder.lines);
}

pub fn clear() {
    decorations::clear_layer(LAYER);
}

/// Decorations in the making.
struct Builder<'a> {
    text: &'a str,
    /// The character index of every byte offset (and one past the end).
    chars: Vec<u32>,
    decorations: Vec<Decoration>,
    lines: Vec<LineStyle>,
}

impl<'a> Builder<'a> {
    fn new(text: &'a str) -> Self {
        let mut chars = vec![0; text.len() + 1];
        let mut count = 0;
        for (byte, c) in text.char_indices() {
            chars[byte..byte + c.len_utf8()].fill(count);
            count += 1;
        }
        chars[text.len()] = count;
        Self {
            text,
            chars,
            decorations: Vec::new(),
            lines: Vec::new(),
        }
    }

    fn build(&mut self) {
        let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
        for (event, range) in Parser::new_ext(self.text, options).into_offset_iter() {
            match event {
                Event::Start(Tag::Heading { level, .. }) => self.heading(level, range),
                Event::Start(Tag::Emphasis) => self.emphasis(range, 1, |d| d.italic = true),
                Event::Start(Tag::Strong) => self.emphasis(range, 2, |d| d.bold = true),
                Event::Start(Tag::Strikethrough) => self.emphasis(range, 2, |d| d.strikethrough = true),
                Event::Code(_) => self.code(range),
                Event::Start(Tag::Link { .. }) => self.link(range),
                Event::Start(Tag::Item) => self.item(range),
                Event::TaskListMarker(done) => self.hide(range, if done { "■" } else { "□" }, true),
                Event::Start(Tag::BlockQuote(_)) => self.quote(range),
                Event::Start(Tag::CodeBlock(kind)) => self.code_block(range, matches!(kind, CodeBlockKind::Fenced(_))),
                Event::Rule => self.rule(range),
                _ => {}
            }
        }
    }

    /// `# Title`: bigger and bold, with the `#`s hidden.
    fn heading(&mut self, level: HeadingLevel, range: Range<usize>) {
        let scale = match level {
            HeadingLevel::H1 => 160,
            HeadingLevel::H2 => 140,
            HeadingLevel::H3 => 120,
            _ => 100,
        };
        self.line(range.start, scale, false);
        let range = self.trim_newline(range);
        self.style(range.clone(), |d| {
            d.role = Some(Role::Heading);
            d.bold = true;
        });
        let marks = self.text[range.clone()].bytes().take_while(|&b| b == b'#').count();
        if marks > 0 {
            let spaces = self.text[range.start + marks..range.end].bytes().take_while(|&b| b == b' ').count();
            self.hide(range.start..range.start + marks + spaces, "", false);
        }
    }

    /// `*x*`, `**x**`, `~~x~~`: styled, with `width` marker characters
    /// hidden at each end.
    fn emphasis(&mut self, range: Range<usize>, width: usize, look: impl FnOnce(&mut Decoration)) {
        if range.len() < 2 * width {
            return;
        }
        self.style(range.clone(), look);
        self.hide(range.start..range.start + width, "", false);
        self.hide(range.end - width..range.end, "", false);
    }

    /// `` `code` ``: in the code color, on its background, backticks hidden.
    fn code(&mut self, range: Range<usize>) {
        let ticks = self.text[range.clone()].bytes().take_while(|&b| b == b'`').count();
        if ticks == 0 || range.len() < 2 * ticks {
            return;
        }
        self.style(range.clone(), |d| {
            d.role = Some(Role::Code);
            d.code_background = true;
        });
        self.hide(range.start..range.start + ticks, "", false);
        self.hide(range.end - ticks..range.end, "", false);
    }

    /// `[text](url)`: the text underlined in the link color, the rest hidden.
    /// Other kinds of link (`<https://…>`, references) are just colored.
    fn link(&mut self, range: Range<usize>) {
        let source = &self.text[range.clone()];
        let label_end = match (source.starts_with('['), source.rfind("](")) {
            (true, Some(at)) if source.ends_with(')') => range.start + at,
            _ => {
                self.style(range, |d| {
                    d.role = Some(Role::Link);
                    d.underline = true;
                });
                return;
            }
        };
        self.style(range.start + 1..label_end, |d| {
            d.role = Some(Role::Link);
            d.underline = true;
        });
        self.hide(range.start..range.start + 1, "", false);
        self.hide(label_end..range.end, "", false);
    }

    /// `- item`: the dash drawn as a bullet.
    fn item(&mut self, range: Range<usize>) {
        let start = range.start;
        if let Some(b'-' | b'*' | b'+') = self.text.as_bytes().get(start) {
            self.hide(start..start + 1, "•", false);
            self.style(start..start + 1, |d| d.role = Some(Role::Accent));
        }
    }

    /// `> quote`: muted and italic, each `>` drawn as a bar (`│`).
    fn quote(&mut self, range: Range<usize>) {
        let range = self.trim_newline(range);
        self.style(range.clone(), |d| {
            d.role = Some(Role::Muted);
            d.italic = true;
        });
        for line in self.line_starts(range.clone()) {
            let indent = self.text[line..range.end].bytes().take_while(|&b| b == b' ').count();
            if self.text.as_bytes().get(line + indent) == Some(&b'>') {
                self.hide(line + indent..line + indent + 1, "│", false);
            }
        }
    }

    /// A code block: every line on the code background; fences dimmed.
    fn code_block(&mut self, range: Range<usize>, fenced: bool) {
        let range = self.trim_newline(range);
        let starts = self.line_starts(range.clone());
        for &line in &starts {
            self.line(line, 100, true);
        }
        if fenced {
            let first_end = self.text[range.clone()].find('\n').map_or(range.end, |at| range.start + at);
            self.style(range.start..first_end, |d| d.role = Some(Role::Muted));
            if let Some(&last) = starts.last().filter(|&&last| last > range.start) {
                self.style(last..range.end, |d| d.role = Some(Role::Muted));
            }
        }
    }

    /// `---`: drawn as a line.
    fn rule(&mut self, range: Range<usize>) {
        let range = self.trim_newline(range);
        let width = self.chars[range.end] - self.chars[range.start];
        let line = "─".repeat(width as usize);
        self.hide(range.clone(), &line, false);
        self.style(range, |d| d.role = Some(Role::Muted));
    }

    // ----- Helpers, in bytes -----

    /// A decoration over `range` that only styles.
    fn style(&mut self, range: Range<usize>, look: impl FnOnce(&mut Decoration)) {
        let mut decoration = self.plain(range);
        look(&mut decoration);
        self.decorations.push(decoration);
    }

    /// Draw `range` as `with` ("" hides it) except on the cursor's line.
    fn hide(&mut self, range: Range<usize>, with: &str, pad: bool) {
        let mut decoration = self.plain(range);
        decoration.conceal = Some(with.to_string());
        decoration.pad = pad;
        self.decorations.push(decoration);
    }

    fn line(&mut self, at: usize, scale: u16, code_background: bool) {
        self.lines.push(LineStyle {
            at: self.chars[at],
            scale,
            code_background,
            sign: None,
            after: None,
        });
    }

    fn plain(&self, range: Range<usize>) -> Decoration {
        Decoration {
            start: self.chars[range.start],
            end: self.chars[range.end],
            role: None,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            code_background: false,
            conceal: None,
            pad: false,
            reveal: Reveal::CursorLine,
        }
    }

    /// `range` without its final newline, if it has one.
    fn trim_newline(&self, range: Range<usize>) -> Range<usize> {
        let end = if self.text[range.clone()].ends_with('\n') { range.end - 1 } else { range.end };
        range.start..end.max(range.start)
    }

    /// Where each line in `range` starts.
    fn line_starts(&self, range: Range<usize>) -> Vec<usize> {
        let mut starts = vec![range.start];
        starts.extend(
            self.text[range.clone()]
                .match_indices('\n')
                .map(|(at, _)| range.start + at + 1)
                .filter(|&at| at < range.end),
        );
        starts
    }
}
