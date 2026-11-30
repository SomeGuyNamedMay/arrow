//! Markdown to panel widgets.
//!
//! `pulldown-cmark` reads the Markdown as a stream of events: a block starts,
//! some text, a block ends. [`Builder`] turns that stream into the flat list
//! of widgets the panel wants:
//!
//! - Blocks that contain other blocks (quotes, code blocks, lists, list
//!   items, tables) become columns or rows. They are kept on a stack, and
//!   each new widget names the innermost open one as its parent.
//! - Text accumulates as styled spans (bold, italic, code, links…) until the
//!   paragraph, heading or list item ends; then it becomes one text widget.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::arrow::plugin::types::{BoxStyle, Role, StyledSpan, TextBlock, TextSize, Widget, WidgetKind};

/// The widgets for a Markdown document.
pub fn render(markdown: &str) -> Vec<Widget> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut builder = Builder::default();
    for event in Parser::new_ext(markdown, options) {
        builder.event(event);
    }
    builder.finish()
}

#[derive(Default)]
struct Builder {
    widgets: Vec<Widget>,
    /// Ids of the columns and rows that are open, innermost last.
    open: Vec<String>,
    /// Text of the paragraph (or heading, or cell) being read.
    spans: Vec<StyledSpan>,
    size: TextSize,
    // Inline styles, counted because they can nest.
    bold: u32,
    italic: u32,
    strikethrough: u32,
    heading: bool,
    code_block: bool,
    image: bool,
    link: Option<String>,
    /// For each open list, the number of its next item (None: bullets).
    lists: Vec<Option<u64>>,
    table_head: bool,
    next_id: u32,
}

impl Default for TextSize {
    fn default() -> Self {
        TextSize::Normal
    }
}

impl Builder {
    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text, false),
            Event::Code(code) => self.text(&code, true),
            Event::InlineMath(math) | Event::DisplayMath(math) => self.text(&math, true),
            Event::Html(html) | Event::InlineHtml(html) => self.span(&html, Role::Muted, true),
            Event::FootnoteReference(name) => self.span(&format!("[{name}]"), Role::Muted, false),
            Event::SoftBreak => self.text(" ", false),
            Event::HardBreak => self.text("\n", false),
            Event::Rule => {
                self.flush();
                self.add(WidgetKind::Divider);
            }
            Event::TaskListMarker(done) => self.span(if done { "☑ " } else { "☐ " }, Role::Accent, false),
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => self.flush(),
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = true;
                self.size = match level {
                    HeadingLevel::H1 => TextSize::Largest,
                    HeadingLevel::H2 => TextSize::Larger,
                    HeadingLevel::H3 => TextSize::Large,
                    _ => TextSize::Normal,
                };
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.open(WidgetKind::Column(BoxStyle::Quote));
            }
            Tag::CodeBlock(_) => {
                self.flush();
                self.open(WidgetKind::Column(BoxStyle::Code));
                self.code_block = true;
            }
            Tag::List(first) => {
                self.flush();
                self.lists.push(first);
                self.open(WidgetKind::Column(BoxStyle::Plain));
            }
            Tag::Item => {
                self.flush();
                // A row: the bullet or number, then a column for the item.
                self.open(WidgetKind::Row);
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}.", *number - 1)
                    }
                    _ => "•".to_string(),
                };
                self.span(&marker, Role::Muted, false);
                self.flush();
                self.open(WidgetKind::Column(BoxStyle::Plain));
            }
            Tag::Table(_) => {
                self.flush();
                self.open(WidgetKind::Column(BoxStyle::Card));
            }
            Tag::TableHead => {
                self.table_head = true;
                self.open(WidgetKind::Row);
            }
            Tag::TableRow => self.open(WidgetKind::Row),
            Tag::TableCell => self.open(WidgetKind::Column(BoxStyle::Plain)),
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strikethrough += 1,
            Tag::Link { dest_url, .. } => self.link = Some(dest_url.to_string()),
            Tag::Image { .. } => {
                self.image = true;
                self.span("[image: ", Role::Muted, false);
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush(),
            TagEnd::Heading(level) => {
                self.flush();
                self.heading = false;
                self.size = TextSize::Normal;
                // Top-level headings get a line under them, as on GitHub.
                if matches!(level, HeadingLevel::H1 | HeadingLevel::H2) {
                    self.add(WidgetKind::Divider);
                }
            }
            TagEnd::CodeBlock => {
                // A code block's text ends with its last newline.
                if let Some(last) = self.spans.last_mut() {
                    let trimmed = last.text.trim_end_matches('\n').len();
                    last.text.truncate(trimmed);
                }
                self.code_block = false;
                self.close();
            }
            TagEnd::BlockQuote(_) | TagEnd::TableCell | TagEnd::TableRow | TagEnd::Table => self.close(),
            TagEnd::List(_) => {
                self.close();
                self.lists.pop();
            }
            // The item's column, then its row.
            TagEnd::Item => {
                self.close();
                self.close();
            }
            TagEnd::TableHead => {
                self.close();
                self.table_head = false;
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strikethrough = self.strikethrough.saturating_sub(1),
            TagEnd::Link => self.link = None,
            TagEnd::Image => {
                self.span("]", Role::Muted, false);
                self.image = false;
            }
            _ => {}
        }
    }

    /// Text in the current inline style.
    fn text(&mut self, text: &str, code: bool) {
        let role = if code || self.code_block {
            Role::Code
        } else if self.image {
            Role::Muted
        } else if self.link.is_some() {
            Role::Link
        } else if self.heading {
            Role::Heading
        } else {
            Role::Normal
        };
        self.spans.push(StyledSpan {
            text: text.to_string(),
            role,
            bold: self.bold > 0 || self.heading || self.table_head,
            italic: self.italic > 0,
            monospace: code || self.code_block,
            strikethrough: self.strikethrough > 0,
            link: self.link.clone(),
        });
    }

    /// A span with a role of its own (markers, raw HTML).
    fn span(&mut self, text: &str, role: Role, monospace: bool) {
        self.spans.push(StyledSpan {
            text: text.to_string(),
            role,
            bold: false,
            italic: false,
            monospace,
            strikethrough: false,
            link: None,
        });
    }

    /// Turn the text read so far into a text widget.
    fn flush(&mut self) {
        if self.spans.is_empty() {
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        self.add(WidgetKind::Text(TextBlock { spans, size: self.size }));
    }

    /// Add a widget inside the innermost open column or row.
    fn add(&mut self, kind: WidgetKind) -> String {
        self.next_id += 1;
        let id = format!("w{}", self.next_id);
        self.widgets.push(Widget {
            id: id.clone(),
            parent: self.open.last().cloned(),
            kind,
        });
        id
    }

    /// Add a column or row, and put what follows inside it.
    fn open(&mut self, kind: WidgetKind) {
        let id = self.add(kind);
        self.open.push(id);
    }

    fn close(&mut self) {
        self.flush();
        self.open.pop();
    }

    fn finish(mut self) -> Vec<Widget> {
        self.flush();
        self.widgets
    }
}
