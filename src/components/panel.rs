//! Drawing a plugin's panel: a header with its title and a close button, then
//! its content, scrollable.
//!
//! Widget content arrives as a flat list in which each widget names its parent
//! (WIT has no recursive types). [`view`] rebuilds the tree once, linking each
//! widget to a column or row earlier in the list, then turns it into iced
//! widgets. Styles are roles (`heading`, `code`, `link`…) that are mapped to
//! colours here, so plugin UI always matches the editor.
//!
//! What the user does comes out as [`UiEvent`]s. They are a type of their own
//! (rather than the window's messages) because iced buttons need messages
//! they can clone; the window maps them into its own.

use std::collections::HashMap;

use iced::font::{Style as FontStyle, Weight};
use iced::widget::text::{Span, Wrapping};
use iced::widget::{
    Column, Id, Row, button, column, container, rich_text, row, rule, scrollable, space, span,
    text, text_input,
};
use iced::{Border, Color, Element, Fill, Font, Length};
use ropey::Rope;

use crate::plugins::ui_types::{BoxStyle, Role, StyledSpan, TextSize, Widget, WidgetKind};
use crate::plugins::{Content, Panel, PanelId, UiAction, UiEvent};

const BACKGROUND: Color = Color::from_rgb8(26, 27, 35);
const HEADER: Color = Color::from_rgb8(44, 46, 58);
const HEADER_FOCUSED: Color = Color::from_rgb8(70, 74, 98);
const TEXT: Color = Color::from_rgb8(215, 217, 225);
const MUTED: Color = Color::from_rgb8(130, 134, 150);
const ACCENT: Color = Color::from_rgb8(97, 175, 239);
const HEADING: Color = Color::from_rgb8(229, 192, 123);
const CODE: Color = Color::from_rgb8(152, 195, 121);
const CODE_BACKGROUND: Color = Color::from_rgb8(36, 38, 48);
const LINK: Color = Color::from_rgb8(86, 182, 194);
const ERROR: Color = Color::from_rgb8(224, 108, 117);
const WARNING: Color = Color::from_rgb8(229, 192, 123);
const SUCCESS: Color = Color::from_rgb8(152, 195, 121);

/// How deep columns and rows may nest before the rest is left out, so a
/// strange widget list can't overflow the stack while drawing.
const MAX_DEPTH: usize = 64;

/// Text the user typed into a panel's inputs, by (panel, widget id), with the
/// panel revision it was typed against.
pub type Typed = HashMap<(PanelId, String), (u64, String)>;

/// The scrollable's id for a panel, so the window can scroll it from keys.
pub fn scroll_id(panel: PanelId) -> Id {
    Id::from(format!("panel-{panel}"))
}

/// Draw `panel`. `buffer` is the text of the buffer it shows, if it shows one.
pub fn view<'a>(panel: &'a Panel, focused: bool, buffer: Option<&'a Rope>, typed: &'a Typed) -> Element<'a, UiEvent> {
    let id = panel.id;
    let closed = UiEvent {
        panel: id,
        widget: String::new(),
        action: UiAction::Closed,
    };
    // The header says how to use the panel: its keys while it has them, and
    // how to give it them while it hasn't.
    let hint = match (&panel.content, focused) {
        (_, false) => "click or Ctrl-w to focus",
        (Content::Menu(_), true) => "type to filter · Enter choose · Esc close",
        (Content::Tree(_), true) => "h j k l move · Enter open · Esc close",
        (_, true) => "j/k scroll · q close · Esc editor",
    };
    let header = container(
        row![
            text(&panel.spec.title).size(13).color(if focused { TEXT } else { MUTED }),
            space::horizontal(),
            text(hint).size(12).color(MUTED),
            button(text("×").size(13)).padding([0, 6]).style(button::text).on_press(closed),
        ]
        .align_y(iced::Center),
    )
    .padding([2, 8])
    .width(Fill)
    .style(move |_| container::Style {
        background: Some(if focused { HEADER_FOCUSED } else { HEADER }.into()),
        ..Default::default()
    });

    let scrolled = |content: Element<'a, UiEvent>| -> Element<'a, UiEvent> {
        scrollable(container(content).padding(10).width(Fill))
            .id(scroll_id(id))
            .height(Fill)
            .into()
    };
    let content: Element<'a, UiEvent> = match &panel.content {
        Content::Widgets(widgets) => scrolled(WidgetTree::new(panel, widgets, typed).root()),
        Content::Buffer(_) => scrolled(match buffer {
            Some(rope) => buffer_lines(rope),
            None => text("(the buffer has been closed)").color(MUTED).into(),
        }),
        // Menus draw only the rows that fit, and keep the selection in view
        // themselves.
        Content::Menu(menu) => menu.view(),
        Content::Tree(tree) => tree.view(),
    };
    let body = container(content)
        .width(Fill)
        .height(Fill)
        .style(|_| container::Style {
            background: Some(BACKGROUND.into()),
            text_color: Some(TEXT),
            ..Default::default()
        });
    // A focused panel is outlined, so it's clear where the keys go. The gap
    // for the outline is always there (the panel's own colour when it isn't
    // focused), so focusing doesn't shift anything.
    container(column![header, body])
        .padding(2)
        .width(Fill)
        .height(Fill)
        .style(move |_| container::Style {
            background: Some(BACKGROUND.into()),
            border: Border::default()
                .width(2)
                .color(if focused { ACCENT } else { BACKGROUND }),
            ..Default::default()
        })
        .into()
}

/// A buffer's text, line by line, for reading.
fn buffer_lines<'a>(rope: &Rope) -> Element<'a, UiEvent> {
    // A panel is for results and logs; past this many lines, the start is
    // what matters.
    const MAX_LINES: usize = 10_000;
    let lines = rope.lines().take(MAX_LINES).map(|line| {
        let line = line.to_string();
        let line = line.trim_end_matches(['\n', '\r']).to_string();
        text(line).font(Font::MONOSPACE).size(13).wrapping(Wrapping::None).into()
    });
    Column::with_children(lines).into()
}

/// A panel's widgets, linked into a tree.
struct WidgetTree<'a> {
    panel: &'a Panel,
    widgets: &'a [Widget],
    /// Each widget's children, in order.
    children: Vec<Vec<usize>>,
    roots: Vec<usize>,
    typed: &'a Typed,
}

impl<'a> WidgetTree<'a> {
    fn new(panel: &'a Panel, widgets: &'a [Widget], typed: &'a Typed) -> Self {
        let mut index: HashMap<&str, usize> = HashMap::new();
        let mut children = vec![Vec::new(); widgets.len()];
        let mut roots = Vec::new();
        for (i, widget) in widgets.iter().enumerate() {
            // A parent must be a column or row that came earlier, which also
            // rules out cycles.
            let parent = widget
                .parent
                .as_deref()
                .and_then(|parent| index.get(parent).copied())
                .filter(|&p| matches!(widgets[p].kind, WidgetKind::Column(_) | WidgetKind::Row));
            match parent {
                Some(p) => children[p].push(i),
                None => roots.push(i),
            }
            index.entry(widget.id.as_str()).or_insert(i);
        }
        Self {
            panel,
            widgets,
            children,
            roots,
            typed,
        }
    }

    fn root(&self) -> Element<'a, UiEvent> {
        let roots = self.roots.iter().map(|&i| self.build(i, 0, false));
        Column::with_children(roots).spacing(8).width(Fill).into()
    }

    /// Build widget `i`. `in_row` says whether it sits in a row, where text
    /// takes only the width it needs (a list's bullet beside its item) and
    /// columns share out the rest.
    fn build(&self, i: usize, depth: usize, in_row: bool) -> Element<'a, UiEvent> {
        let widget = &self.widgets[i];
        let row = matches!(widget.kind, WidgetKind::Row);
        let kids = || {
            self.children[i]
                .iter()
                .filter(|_| depth < MAX_DEPTH)
                .map(move |&child| self.build(child, depth + 1, row))
        };
        let event = |action: UiAction| UiEvent {
            panel: self.panel.id,
            widget: widget.id.clone(),
            action,
        };
        match &widget.kind {
            WidgetKind::Column(style) => framed(Column::with_children(kids()).spacing(8).width(Fill).into(), *style),
            WidgetKind::Row => Row::with_children(kids()).spacing(8).width(Fill).into(),
            WidgetKind::Text(block) => {
                let id = widget.id.clone();
                let panel = self.panel.id;
                rich_text(block.spans.iter().map(styled).collect::<Vec<_>>())
                    .size(size(block.size))
                    .wrapping(Wrapping::WordOrGlyph)
                    .width(if in_row { Length::Shrink } else { Fill })
                    .on_link_click(move |link: String| UiEvent {
                        panel,
                        widget: id.clone(),
                        action: UiAction::LinkClicked(link),
                    })
                    .into()
            }
            WidgetKind::Button(label) => button(text(label).size(14)).on_press(event(UiAction::Clicked)).into(),
            WidgetKind::Input(spec) => {
                // What the user typed wins until the plugin sends new content.
                let value = match self.typed.get(&(self.panel.id, widget.id.clone())) {
                    Some((revision, typed)) if *revision == self.panel.revision => typed.as_str(),
                    _ => spec.value.as_str(),
                };
                let (panel, id) = (self.panel.id, widget.id.clone());
                text_input(&spec.placeholder, value)
                    .on_input(move |text| UiEvent {
                        panel,
                        widget: id.clone(),
                        action: UiAction::InputChanged(text),
                    })
                    .on_submit(event(UiAction::Submitted(value.to_string())))
                    .size(14)
                    .into()
            }
            WidgetKind::Divider => rule::horizontal(1).into(),
            WidgetKind::Spacer => space::vertical().height(8).into(),
        }
    }
}

/// A column inside its frame.
fn framed(content: Element<'_, UiEvent>, style: BoxStyle) -> Element<'_, UiEvent> {
    match style {
        BoxStyle::Plain => content,
        BoxStyle::Code => container(content)
            .padding(8)
            .width(Fill)
            .style(|_| container::Style {
                background: Some(CODE_BACKGROUND.into()),
                border: Border::default().rounded(4),
                ..Default::default()
            })
            .into(),
        BoxStyle::Quote => container(row![
            rule::vertical(3).style(|_| rule::Style {
                color: MUTED,
                radius: 0.0.into(),
                fill_mode: rule::FillMode::Full,
                snap: true,
            }),
            container(content).width(Fill),
        ]
        .spacing(8))
        .width(Fill)
        .into(),
        BoxStyle::Card => container(content)
            .padding(10)
            .width(Fill)
            .style(|_| container::Style {
                border: Border::default().rounded(6).color(HEADER_FOCUSED).width(1),
                ..Default::default()
            })
            .into(),
    }
}

fn styled(span_spec: &StyledSpan) -> Span<'static, String, Font> {
    let font = Font {
        weight: if span_spec.bold { Weight::Bold } else { Weight::Normal },
        style: if span_spec.italic { FontStyle::Italic } else { FontStyle::Normal },
        ..if span_spec.monospace { Font::MONOSPACE } else { Font::DEFAULT }
    };
    let mut styled = span(span_spec.text.clone())
        .font(font)
        .color(color(span_spec.role))
        .strikethrough(span_spec.strikethrough);
    if span_spec.role == Role::Code {
        styled = styled.background(CODE_BACKGROUND);
    }
    if let Some(link) = &span_spec.link {
        styled = styled.link(link.clone()).underline(true);
    }
    styled
}

fn color(role: Role) -> Color {
    match role {
        Role::Normal => TEXT,
        Role::Muted => MUTED,
        Role::Accent => ACCENT,
        Role::Heading => HEADING,
        Role::Code => CODE,
        Role::Link => LINK,
        Role::Error => ERROR,
        Role::Warning => WARNING,
        Role::Success => SUCCESS,
    }
}

fn size(size: TextSize) -> f32 {
    match size {
        TextSize::Small => 12.0,
        TextSize::Normal => 14.0,
        TextSize::Large => 17.0,
        TextSize::Larger => 20.0,
        TextSize::Largest => 25.0,
    }
}
