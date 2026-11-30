//! The status bar under the editor: the host's segments and plugins'.
//!
//! The host's segments are worked out from the editor on every draw, since
//! they change with every key: `message` (key hints and plugin messages),
//! `file` (name, `[+]` for unsaved changes), `position`, `selections` and
//! `mode`. Plugins' segments come from [`Status`]. [`arrange`] decides what
//! shows where:
//!
//! 1. Hidden segments (the layout's `hide`, from the config plugin) are left out.
//! 2. Each goes on its side: the one the layout lists it on, or its own.
//!    Listed segments sit at the edge in the listed order; the rest sit
//!    further in, higher priority nearer the edge.
//! 3. If they don't all fit, the lowest priority go first (listed ones
//!    last). The message takes what width is left, and is cut off rather
//!    than dropped.
//!
//! It's drawn in the style of Powerline: each segment is a solid block, joined
//! to the next by an arrow, shading from lighter at the edges to the dark
//! strip in the middle where the message is. The arrows are drawn as
//! triangles ([`Arrow`]) rather than taken from a Powerline font, so they look
//! right in any font.

use crate::theme;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path};
use iced::widget::text::Span;
use iced::widget::{Row, container, mouse_area, responsive, rich_text, span, text};
use iced::{Center, Color, Element, Fill, Font, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

use super::panel;
use super::text_editor::Editor;
use crate::plugins::{BufferId, Side, Status, StatusLayout};

const FONT_SIZE: f32 = 12.0;
const HEIGHT: f32 = 19.0;
/// Space either side of a segment's text.
const PADDING: f32 = 8.0;
/// An arrow is half as wide as the bar is tall, so its sides are at 45°-ish.
const ARROW_WIDTH: f32 = HEIGHT / 2.0;
/// Width of a monospace character at [`FONT_SIZE`], near enough for fitting.
const CHAR_WIDTH: f32 = FONT_SIZE * 0.6;

/// One segment, ready to place.
#[derive(Clone)]
pub struct Item {
    /// Its full id: a host segment's name, or `<plugin>.<id>`.
    pub id: String,
    pub spans: Vec<Span<'static, String, Font>>,
    pub side: Side,
    pub priority: i32,
    pub on_click: Option<String>,
    /// Drawn in this color, whatever its position (the mode, by its mode).
    pub badge: Option<Color>,
}

impl Item {
    /// Its width with its padding and the arrow beside it.
    fn width(&self) -> f32 {
        let chars: usize = self.spans.iter().map(|s| s.text.chars().count()).sum();
        chars as f32 * CHAR_WIDTH + 2.0 * PADDING + ARROW_WIDTH
    }
}

/// Decide which segments show, on which side, in what order, in `width`
/// pixels (see the module docs). `message` is the host's message segment,
/// placed between the sides.
pub fn arrange(items: &[Item], layout: &StatusLayout, width: f32) -> (Vec<Item>, bool, Vec<Item>) {
    let listed = |id: &str, list: &[String]| list.iter().position(|l| l == id);
    let shown = |item: &&Item| !layout.hide.contains(&item.id);
    let message = items.iter().filter(shown).any(|i| i.id == "message");

    // (item, side, keep score): listed segments are kept the longest.
    let mut placed: Vec<(&Item, Side, i64, Option<usize>)> = items
        .iter()
        .filter(shown)
        .filter(|i| i.id != "message")
        .map(|item| {
            if let Some(at) = listed(&item.id, &layout.left) {
                (item, Side::Left, i64::MAX - at as i64, Some(at))
            } else if let Some(at) = listed(&item.id, &layout.right) {
                (item, Side::Right, i64::MAX - at as i64, Some(at))
            } else {
                (item, item.side, i64::from(item.priority), None)
            }
        })
        .collect();

    // Drop the least important until the rest fit.
    let width_of = |placed: &[(&Item, Side, i64, Option<usize>)]| -> f32 {
        placed.iter().map(|(i, ..)| i.width()).sum::<f32>()
    };
    while width_of(&placed) > width && !placed.is_empty() {
        let least = placed
            .iter()
            .enumerate()
            .min_by_key(|(_, (_, _, keep, _))| *keep)
            .map(|(at, _)| at)
            .expect("not empty");
        placed.remove(least);
    }

    // Order: listed ones at the edge in their listed order, the others further
    // in with higher priority nearer the edge.
    let side = |which: Side| {
        let mut items: Vec<_> = placed.iter().filter(|(_, s, ..)| *s == which).collect();
        // From the edge inwards. Both lists are written as they're drawn, left
        // to right: `left` starts at the left edge, `right` ends at the right.
        items.sort_by_key(|(item, _, _, at)| match at {
            Some(at) if which == Side::Left => (0, *at as i64),
            Some(at) => (0, -(*at as i64)),
            None => (1, -i64::from(item.priority)),
        });
        items.into_iter().map(|(item, ..)| (*item).clone()).collect::<Vec<_>>()
    };
    let left = side(Side::Left);
    let mut right = side(Side::Right);
    // Right-hand items were ordered from the edge in; draw them the other way.
    right.reverse();
    (left, message, right)
}

/// The host's own segments, from the editor, laid out as Powerline does:
/// mode then file on the left, selections then position on the right.
fn built_in(editor: &Editor) -> Vec<Item> {
    let (line, column) = editor.cursor_position();
    let plain = |id: &str, text: String, side: Side, priority: i32| Item {
        id: id.to_string(),
        spans: vec![span(text).font(Font::MONOSPACE).color(theme::palette().status_text)],
        side,
        priority,
        on_click: None,
        badge: None,
    };
    let modified = if editor.is_modified() { " [+]" } else { "" };
    let selections = match editor.dots().len() {
        1 => format!("{} sel", editor.selection().len()),
        dots => format!("{dots} dots · {} sel", editor.selection().len()),
    };
    let bold = Font {
        weight: iced::font::Weight::Bold,
        ..Font::MONOSPACE
    };
    vec![
        plain("message", editor.message().unwrap_or_default().to_string(), Side::Left, i32::MAX),
        Item {
            spans: vec![span(editor.mode().to_uppercase()).font(bold).color(theme::palette().status_badge_text)],
            badge: Some(if editor.inserting() { theme::palette().status_insert } else { theme::palette().status_normal }),
            ..plain("mode", String::new(), Side::Left, 100)
        },
        plain("file", format!("{}{modified}", editor.name()), Side::Left, 85),
        plain("position", format!("{}:{}", line + 1, column + 1), Side::Right, 90),
        plain("selections", selections, Side::Right, 60),
    ]
}

/// Every segment to consider while `buffer` is current.
fn items(editor: &Editor, status: &Status, buffer: BufferId) -> Vec<Item> {
    let mut items = built_in(editor);
    items.extend(status.visible(buffer).map(|segment| Item {
        id: segment.full_id.clone(),
        spans: segment.spec.text.iter().map(panel::styled).collect(),
        side: segment.spec.side,
        priority: segment.spec.priority,
        on_click: segment.spec.on_click.clone(),
        badge: None,
    }));
    items
}

/// The status bar. `run` turns a clicked segment's command into a message.
pub fn view<'a, M: Clone + 'a>(
    editor: &'a Editor,
    status: &'a Status,
    buffer: BufferId,
    run: impl Fn(String) -> M + Clone + 'a,
) -> Element<'a, M> {
    let bar = responsive(move |size| {
        let all = items(editor, status, buffer);
        let (left, message, right) = arrange(&all, &status.layout, size.width);
        let left_colors = shades(left.iter());
        // The right side's edge is at its end.
        let mut right_colors = shades(right.iter().rev());
        right_colors.reverse();

        // Neighbours overlap by a pixel. Their edges rarely fall on whole
        // pixels, and where a block and its arrow each half-covered the same
        // pixel, the dark background showed through as a thin line. Overlapped,
        // each edge is drawn over the color that continues it, so no seam shows.
        let mut bar = Row::new().height(Fill).spacing(-1.0);
        // Left: each segment, then an arrow pointing into the next.
        for (at, item) in left.into_iter().enumerate() {
            let color = left_colors[at];
            let next = left_colors.get(at + 1).copied().unwrap_or(theme::palette().status_background);
            bar = bar.push(segment(item, color, run.clone())).push(arrow(color, next, true));
        }
        bar = bar.push(if message {
            container(
                text(editor.message().unwrap_or_default().to_string())
                    .font(Font::MONOSPACE)
                    .size(FONT_SIZE)
                    .color(theme::palette().status_message),
            )
            .padding([0.0, PADDING])
            .width(Fill)
            .height(Fill)
            .align_y(Center)
        } else {
            container(iced::widget::space::horizontal()).width(Fill)
        });
        // Right: an arrow pointing out of the segment before, then each segment.
        for (at, item) in right.into_iter().enumerate() {
            let color = right_colors[at];
            let before = if at == 0 { theme::palette().status_background } else { right_colors[at - 1] };
            bar = bar.push(arrow(color, before, false)).push(segment(item, color, run.clone()));
        }
        bar.into()
    });
    container(bar)
        .width(Fill)
        .height(Length::Fixed(HEIGHT))
        // A long message mustn't run on past the editor.
        .clip(true)
        .style(|_| container::Style {
            background: Some(theme::palette().status_background.into()),
            text_color: Some(theme::palette().status_text),
            ..Default::default()
        })
        .into()
}

/// Each segment's color, walking in from the edge: a badge keeps its own,
/// and the others go from lighter at the edge to darker further in.
fn shades<'a>(from_edge: impl Iterator<Item = &'a Item>) -> Vec<Color> {
    let mut plain = 0;
    from_edge
        .map(|item| match item.badge {
            Some(color) => color,
            None => {
                plain += 1;
                if plain == 1 { theme::palette().status_near_edge } else { theme::palette().status_further_in }
            }
        })
        .collect()
}

/// One segment: its text on a block of `color`, clickable if it has a command.
fn segment<'a, M: Clone + 'a>(item: Item, color: Color, run: impl Fn(String) -> M) -> Element<'a, M> {
    let block: Element<'a, M> = container(rich_text(item.spans).size(FONT_SIZE))
        .padding([0.0, PADDING])
        .height(Fill)
        .align_y(Center)
        .style(move |_| container::Style {
            background: Some(color.into()),
            ..Default::default()
        })
        .into();
    match item.on_click {
        Some(command) => mouse_area(block).on_press(run(command)).into(),
        None => block,
    }
}

/// A Powerline arrow: a triangle of `fill` on `background`, pointing right
/// (out of a left-hand segment) or left (out of a right-hand one).
fn arrow<'a, M: 'a>(fill: Color, background: Color, right: bool) -> Element<'a, M> {
    Canvas::new(Arrow {
        fill,
        background,
        right,
    })
    .width(Length::Fixed(ARROW_WIDTH))
    .height(Fill)
    .into()
}

struct Arrow {
    fill: Color,
    background: Color,
    right: bool,
}

impl<M> canvas::Program<M> for Arrow {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let Size { width, height } = bounds.size();
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), self.background);
        // The flat side against the segment it comes out of, the point away.
        let (flat, point) = if self.right { (0.0, width) } else { (width, 0.0) };
        let triangle = Path::new(|path| {
            path.move_to(Point::new(flat, 0.0));
            path.line_to(Point::new(point, height / 2.0));
            path.line_to(Point::new(flat, height));
            path.close();
        });
        frame.fill(&triangle, self.fill);
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, side: Side, priority: i32, chars: usize) -> Item {
        Item {
            id: id.into(),
            spans: vec![span("x".repeat(chars))],
            side,
            priority,
            on_click: None,
            badge: None,
        }
    }

    fn ids(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.id.as_str()).collect()
    }

    fn bar() -> Vec<Item> {
        vec![
            item("message", Side::Left, i32::MAX, 10),
            item("file", Side::Right, 60, 10),
            item("position", Side::Right, 70, 4),
            item("mode", Side::Right, 100, 6),
            item("git.branch", Side::Right, 50, 6),
            item("lsp.errors", Side::Left, 40, 3),
        ]
    }

    #[test]
    fn higher_priority_sits_nearer_the_edge() {
        let (left, message, right) = arrange(&bar(), &StatusLayout::default(), 10_000.0);
        assert!(message);
        assert_eq!(ids(&left), ["lsp.errors"]);
        assert_eq!(ids(&right), ["git.branch", "file", "position", "mode"]);
    }

    #[test]
    fn the_layout_moves_orders_and_hides() {
        let layout = StatusLayout {
            left: vec!["mode".into()],
            right: vec!["position".into(), "git.branch".into()],
            hide: vec!["file".into(), "message".into()],
        };
        let (left, message, right) = arrange(&bar(), &layout, 10_000.0);
        assert!(!message);
        assert_eq!(ids(&left), ["mode", "lsp.errors"]);
        // Listed ones at the right edge, in their order; then the rest.
        assert_eq!(ids(&right), ["position", "git.branch"]);
    }

    #[test]
    fn narrow_bars_drop_the_lowest_priority_first() {
        // Room for file, position and mode, but not git.branch as well.
        let fits = |chars: usize| chars as f32 * CHAR_WIDTH + 2.0 * PADDING + ARROW_WIDTH;
        let narrow = fits(10) + fits(4) + fits(6) + 1.0;
        let (left, _, right) = arrange(&bar(), &StatusLayout::default(), narrow);
        assert!(left.is_empty(), "lsp.errors (40) goes first");
        assert_eq!(ids(&right), ["file", "position", "mode"], "then git.branch (50)");

        // Listed segments are kept the longest.
        let layout = StatusLayout {
            right: vec!["git.branch".into()],
            ..StatusLayout::default()
        };
        let (_, _, right) = arrange(&bar(), &layout, narrow);
        assert!(ids(&right).contains(&"git.branch"));
    }
}
