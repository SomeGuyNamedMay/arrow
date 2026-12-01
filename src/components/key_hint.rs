//! The box of keys that can follow an unfinished sequence (`Space`, then
//! `l` for the language server…), in the style of Kakoune's info box: drawn
//! over the bottom right of the editor, with a line-art cat inside it,
//! until the next key.

use std::sync::OnceLock;

use iced::font::Weight;
use iced::widget::{Column, Row, column, container, row, svg, text};
use iced::{Border, Element, Font, Length};

use crate::plugins::KeyHint;
use crate::theme;

/// The assistant: a line-art cat (`assets/cat.svg`), after Kakoune's ASCII
/// one. It's drawn in one colour, which `view` tints to the theme's accent.
const CAT: &[u8] = include_bytes!("../../assets/cat.svg");
/// Its size in the box; the drawing is 104 by 122.
const CAT_WIDTH: f32 = 52.0;
const CAT_HEIGHT: f32 = 61.0;

/// The cat, parsed once.
fn cat() -> svg::Handle {
    static HANDLE: OnceLock<svg::Handle> = OnceLock::new();
    HANDLE.get_or_init(|| svg::Handle::from_memory(CAT)).clone()
}

/// More entries than this go in two columns.
const ONE_COLUMN: usize = 12;
const SIZE: f32 = 13.0;

pub fn view<'a, Message: 'a>(hint: &'a KeyHint) -> Element<'a, Message> {
    let palette = theme::palette();
    let bold = Font { weight: Weight::Bold, ..Font::MONOSPACE };

    let title = if hint.title == hint.keys {
        hint.keys.clone()
    } else {
        format!("{} · {}", hint.keys, hint.title)
    };
    let title = text(title).font(Font { weight: Weight::Bold, ..Font::DEFAULT }).size(SIZE).color(palette.panel_heading);

    let key_width = hint.entries.iter().map(|e| e.key.chars().count()).max().unwrap_or(1) as f32 * SIZE * 0.62 + 10.0;
    let entry = |entry: &'a crate::plugins::HintEntry| -> Element<'a, Message> {
        let (description, color) = if entry.prefix {
            let label = if entry.description.is_empty() { "more" } else { entry.description.as_str() };
            (format!("+{label}…"), palette.panel_heading)
        } else {
            (entry.description.clone(), palette.menu_text)
        };
        row![
            text(entry.key.clone()).font(bold).size(SIZE).color(palette.menu_prompt).width(Length::Fixed(key_width)),
            text(description).size(SIZE).color(color),
        ]
        .into()
    };
    let columns: Element<'a, Message> = if hint.entries.len() > ONE_COLUMN {
        let half = hint.entries.len().div_ceil(2);
        let (left, right) = hint.entries.split_at(half);
        Row::new()
            .push(Column::with_children(left.iter().map(entry)).spacing(2))
            .push(Column::with_children(right.iter().map(entry)).spacing(2))
            .spacing(24)
            .into()
    } else {
        Column::with_children(hint.entries.iter().map(entry)).spacing(2).into()
    };

    // The cat sits inside the box, at the bottom left, beside the keys.
    let cat = svg(cat())
        .width(Length::Fixed(CAT_WIDTH))
        .height(Length::Fixed(CAT_HEIGHT))
        .style(move |_, _| svg::Style { color: Some(palette.panel_accent) });
    let body = row![cat, column![title, columns].spacing(6)]
        .spacing(12)
        .align_y(iced::alignment::Vertical::Bottom);
    container(body)
        .padding([8, 12])
        .style(move |_| container::Style {
            background: Some(palette.menu_background.into()),
            border: Border::default().rounded(4).width(1).color(palette.panel_accent),
            ..Default::default()
        })
        .into()
}
