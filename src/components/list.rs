//! A list the host runs for a plugin: rows to move through with the keys,
//! and keys that act on the highlighted row (WIT `list-view`). It's for
//! screens driven by keys, like the git plugin's status: `j`/`k` move, `s`
//! stages the highlighted file.
//!
//! Like a menu, it handles its keys in the host, so moving costs no plugin
//! call; only an action's key runs the plugin's command, with the row's
//! value. New content from the plugin keeps the highlight on the row with
//! the same value ([`List::keep_place`]), so the plugin can redraw after
//! every change without losing the user's place.

use std::cell::Cell;

use iced::widget::text::{LineHeight, Wrapping};
use iced::widget::{Column, column, container, responsive, rich_text, row, span, text};
use iced::{Element, Fill, Font, Length, Size};

use super::keys::{EditorKey, KeyChord, KeyPress, parse_keys};
use crate::plugins::ui_types::Role;
use crate::theme;

const FONT_SIZE: f32 = 14.0;
const LINE_HEIGHT: f32 = 20.0;
/// Rows a page key moves.
const PAGE: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Item,
    Header,
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub value: String,
    pub annotation: String,
    pub role: Role,
    pub kind: Kind,
}

#[derive(Clone, Debug)]
pub struct Action {
    pub key: KeyChord,
    pub command: String,
    pub description: String,
    /// The key as the plugin wrote it, for the hints.
    pub label: String,
}

/// What a key did.
pub enum ListKey {
    /// Moved the highlight (or tried to).
    Moved,
    /// An action: run `command` with the highlighted row's value.
    Run(String, String),
    /// Not the list's: the panel's other keys get it.
    Unhandled,
}

#[derive(Clone, Debug)]
pub struct List {
    items: Vec<Item>,
    actions: Vec<Action>,
    /// The highlighted row, an index into `items` (always an `Item` row, if
    /// there is one).
    highlighted: usize,
    /// The first row drawn. Adjusted while drawing to keep the highlight in
    /// view.
    top: Cell<usize>,
}

impl List {
    /// A list of these rows. Actions whose key doesn't parse are left out.
    pub fn new(items: Vec<Item>, actions: Vec<(String, String, String)>) -> Self {
        let actions = actions
            .into_iter()
            .filter_map(|(key, command, description)| {
                let chords = parse_keys(&key).ok()?;
                let [chord] = chords[..] else {
                    return None;
                };
                Some(Action {
                    key: chord,
                    command,
                    description,
                    label: key,
                })
            })
            .collect();
        let mut list = Self {
            items,
            actions,
            highlighted: 0,
            top: Cell::new(0),
        };
        list.highlighted = list.next_item(0, 1).unwrap_or(0);
        list
    }

    /// Take the place `old` had: the row with the same value if there still
    /// is one, otherwise the nearest item to the old position.
    pub fn keep_place(&mut self, old: &List) {
        self.top.set(old.top.get());
        let value = old.highlighted_value();
        if let Some(found) = value.and_then(|v| self.items.iter().position(|i| i.kind == Kind::Item && i.value == v)) {
            self.highlighted = found;
            return;
        }
        let at = old.highlighted.min(self.items.len().saturating_sub(1));
        self.highlighted = self.next_item(at, 1).or_else(|| self.next_item(at, -1)).unwrap_or(0);
    }

    /// Every row's label, for tests.
    #[cfg(test)]
    pub fn labels(&self) -> Vec<String> {
        self.items.iter().map(|item| item.label.clone()).collect()
    }

    pub fn highlighted_value(&self) -> Option<&str> {
        self.items
            .get(self.highlighted)
            .filter(|item| item.kind == Kind::Item)
            .map(|item| item.value.as_str())
    }

    /// The first item row from `from` on, stepping by `step`.
    fn next_item(&self, from: usize, step: isize) -> Option<usize> {
        let mut at = from as isize;
        while at >= 0 && (at as usize) < self.items.len() {
            if self.items[at as usize].kind == Kind::Item {
                return Some(at as usize);
            }
            at += step;
        }
        None
    }

    /// Move `steps` items (negative: up), stopping at the ends.
    fn step(&mut self, steps: isize) {
        let direction = steps.signum();
        for _ in 0..steps.unsigned_abs() {
            let from = self.highlighted as isize + direction;
            if from < 0 {
                break;
            }
            match self.next_item(from as usize, direction) {
                Some(next) => self.highlighted = next,
                None => break,
            }
        }
    }

    pub fn handle_key(&mut self, press: KeyPress) -> ListKey {
        let plain = !press.ctrl && !press.alt;
        match press.key {
            EditorKey::Char('j') | EditorKey::Down if plain => self.step(1),
            EditorKey::Char('k') | EditorKey::Up if plain => self.step(-1),
            EditorKey::PageDown => self.step(PAGE as isize),
            EditorKey::PageUp => self.step(-(PAGE as isize)),
            EditorKey::Char('g') | EditorKey::Home if plain => {
                self.highlighted = self.next_item(0, 1).unwrap_or(0);
            }
            EditorKey::Char('G') | EditorKey::End if plain => {
                let last = self.items.len().saturating_sub(1);
                self.highlighted = self.next_item(last, -1).unwrap_or(0);
            }
            _ => {
                let chord = KeyChord::from(press);
                let Some(action) = self.actions.iter().find(|a| a.key == chord) else {
                    return ListKey::Unhandled;
                };
                // An action with no row to act on gets an empty value.
                let value = self.highlighted_value().unwrap_or_default().to_string();
                return ListKey::Run(action.command.clone(), value);
            }
        }
        ListKey::Moved
    }

    /// The key hints, then the rows that fit, scrolled to show the highlight.
    pub fn view<'a, Message: 'a>(&'a self, focused: bool) -> Element<'a, Message> {
        let mut hints: Vec<iced::widget::text::Span<'static, (), Font>> = Vec::new();
        for (n, action) in self.actions.iter().enumerate() {
            if n > 0 {
                hints.push(span("  ·  ").color(theme::palette().panel_muted));
            }
            hints.push(span(action.label.clone()).color(theme::palette().panel_accent).font(bold()));
            hints.push(span(format!(" {}", action.description)).color(theme::palette().panel_muted));
        }
        let hints = rich_text(hints).size(12.0).width(Fill);
        let rows = responsive(move |size| self.rows(size, focused));
        container(column![hints, rows].spacing(6))
            .padding([6.0, 10.0])
            .width(Fill)
            .height(Fill)
            .into()
    }

    fn rows<'a, Message: 'a>(&'a self, size: Size, focused: bool) -> Element<'a, Message> {
        let fit = ((size.height / LINE_HEIGHT).floor() as usize).max(1);
        let mut top = self.top.get().min(self.items.len().saturating_sub(1));
        if self.highlighted < top {
            top = self.highlighted;
        } else if self.highlighted >= top + fit {
            top = self.highlighted + 1 - fit;
        }
        self.top.set(top);

        // Labels line up in a column as wide as the longest, but always
        // leave room for the annotations, so a narrow panel cuts long labels
        // rather than hiding what's beside them.
        let width = |n: usize| n as f32 * FONT_SIZE * 0.62;
        let longest = |f: fn(&Item) -> &str| {
            let items = self.items.iter().filter(|i| i.kind == Kind::Item);
            items.map(|i| f(i).chars().count()).max().unwrap_or(0)
        };
        let annotation_width = width(longest(|i| &i.annotation));
        let room = (size.width - annotation_width - 16.0).max(width(12));
        let label_width = (width(longest(|i| &i.label)) + 16.0).min(room);
        let rows = self.items.iter().enumerate().skip(top).take(fit).map(|(n, item)| {
            let color = role_color(item.role);
            let content: Element<'a, Message> = match item.kind {
                Kind::Header => text(item.label.clone())
                    .size(FONT_SIZE)
                    .line_height(line_height())
                    .font(bold())
                    .color(theme::palette().panel_heading)
                    .into(),
                Kind::Text => text(item.label.clone())
                    .font(Font::MONOSPACE)
                    .size(FONT_SIZE - 1.0)
                    .line_height(line_height())
                    .wrapping(Wrapping::None)
                    .color(color)
                    .into(),
                Kind::Item => row![
                    text(item.label.clone())
                        .font(Font::MONOSPACE)
                        .size(FONT_SIZE)
                        .line_height(line_height())
                        .wrapping(Wrapping::None)
                        .color(color)
                        .width(Length::Fixed(label_width)),
                    text(item.annotation.clone())
                        .font(Font::MONOSPACE)
                        .size(FONT_SIZE)
                        .line_height(line_height())
                        .wrapping(Wrapping::None)
                        .color(theme::palette().panel_muted),
                ]
                .into(),
            };
            let highlighted = n == self.highlighted && item.kind == Kind::Item;
            container(content)
                .width(Fill)
                .padding([0.0, 4.0])
                .clip(true)
                .style(move |_| container::Style {
                    background: highlighted.then(|| {
                        if focused { theme::palette().menu_selected_row } else { theme::palette().panel_header }.into()
                    }),
                    ..Default::default()
                })
                .into()
        });
        Column::with_children(rows).into()
    }
}

fn line_height() -> LineHeight {
    LineHeight::Absolute(LINE_HEIGHT.into())
}

fn bold() -> Font {
    Font {
        weight: iced::font::Weight::Bold,
        ..Font::DEFAULT
    }
}

fn role_color(role: Role) -> iced::Color {
    let palette = theme::palette();
    match role {
        Role::Normal => palette.panel_text,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, kind: Kind) -> Item {
        Item {
            label: label.to_string(),
            value: label.to_string(),
            annotation: String::new(),
            role: Role::Normal,
            kind,
        }
    }

    fn press(c: char) -> KeyPress {
        KeyPress::plain(EditorKey::Char(c))
    }

    fn list(items: &[(&str, Kind)]) -> List {
        let actions = vec![("s".to_string(), "stage".to_string(), "stage".to_string())];
        List::new(items.iter().map(|(l, k)| item(l, *k)).collect(), actions)
    }

    #[test]
    fn moving_skips_headers_and_text_and_actions_get_the_value() {
        use Kind::*;
        let mut list = list(&[("Staged", Header), ("a.rs", Item), ("+ diff", Text), ("Unstaged", Header), ("b.rs", Item)]);
        assert_eq!(list.highlighted_value(), Some("a.rs"), "starts on the first item");
        list.handle_key(press('j'));
        assert_eq!(list.highlighted_value(), Some("b.rs"));
        list.handle_key(press('j'));
        assert_eq!(list.highlighted_value(), Some("b.rs"), "stops at the end");
        list.handle_key(press('g'));
        assert_eq!(list.highlighted_value(), Some("a.rs"));
        match list.handle_key(press('s')) {
            ListKey::Run(command, value) => assert_eq!((command.as_str(), value.as_str()), ("stage", "a.rs")),
            _ => panic!("s is an action"),
        }
        assert!(matches!(list.handle_key(press('q')), ListKey::Unhandled), "q is the panel's");
    }

    #[test]
    fn new_content_keeps_the_highlighted_row() {
        use Kind::*;
        let mut old = list(&[("Unstaged", Header), ("a.rs", Item), ("b.rs", Item)]);
        old.handle_key(press('j'));
        // b.rs moved to another section; a.rs is gone.
        let mut new = list(&[("Staged", Header), ("b.rs", Item), ("Unstaged", Header), ("c.rs", Item)]);
        new.keep_place(&old);
        assert_eq!(new.highlighted_value(), Some("b.rs"));
        // Gone altogether: the nearest item instead.
        let mut last = list(&[("Unstaged", Header), ("c.rs", Item)]);
        last.keep_place(&new);
        assert_eq!(last.highlighted_value(), Some("c.rs"));
    }
}
