//! The band table.

use eframe::egui::{Align2, Id, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use suzu_core::{Band, BandKind, Eq, MAX_BANDS};

use crate::icons::Icon;
use crate::number::{Number, number_at};
use crate::theme::*;
use crate::widgets::{
    Kind, button_at, button_width, icon_button_at, menu_at, menu_item, menu_width, switch_at, text,
};

pub const KINDS: [(BandKind, &str); 3] = [
    (BandKind::Peak, "Peak"),
    (BandKind::LowShelf, "Low shelf"),
    (BandKind::HighShelf, "High shelf"),
];

fn kind_name(kind: BandKind) -> &'static str {
    KINDS
        .iter()
        .find(|(k, _)| *k == kind)
        .map_or("", |(_, name)| name)
}

struct Columns {
    on: (f32, f32),
    kind: (f32, f32),
    numbers: [(f32, f32); 3],
    remove: (f32, f32),
}

fn columns(rect: Rect) -> Columns {
    let left = rect.left();
    let start = left + 188.0;
    let width = ((rect.right() - 48.0 - start) / 3.0).min(132.0);
    let number = |i: f32| (start + width * i, start + width * (i + 1.0));
    Columns {
        on: (left + 12.0, left + 52.0),
        kind: (left + 60.0, left + 180.0),
        numbers: [number(0.0), number(1.0), number(2.0)],
        remove: (rect.right() - 40.0, rect.right() - 12.0),
    }
}

fn cell(row: Rect, (left, right): (f32, f32)) -> Rect {
    Rect::from_min_max(pos2(left, row.top()), pos2(right, row.bottom()))
}

pub fn header(ui: &Ui, rect: Rect) {
    let columns = columns(rect);
    ui.painter().rect_filled(rect, 0, SURFACE);
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, line(ROW_LINE));
    let label = |x, align, name| {
        text(
            ui,
            cell(rect, x).shrink2(vec2(8.0, 0.0)),
            align,
            name,
            small(),
            TEXT3,
        );
    };
    label(columns.on, Align2::LEFT_CENTER, "On");
    label(columns.kind, Align2::LEFT_CENTER, "Type");
    for (x, name) in columns.numbers.into_iter().zip(["Freq", "Gain", "Q"]) {
        label(x, Align2::RIGHT_CENTER, name);
    }
}

/// Draws the rows and "Add band". Edits `eq` and `selected`.
pub fn rows(
    ui: &mut Ui,
    area: Rect,
    eq: &mut Eq,
    selected: &mut Option<usize>,
    editable: bool,
    reveal: bool,
) {
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let mut remove = None;
        for index in 0..eq.bands.len() {
            let (rect, response) = ui.allocate_exact_size(vec2(area.width(), ROW), Sense::CLICK);
            let is_selected = *selected == Some(index);
            if is_selected {
                ui.painter().rect_filled(rect, 0, SELECTED);
                if reveal {
                    ui.scroll_to_rect(rect, None);
                }
            } else if response.contains_pointer() {
                ui.painter().rect_filled(rect, 0, HOVER);
            }
            ui.painter()
                .hline(rect.x_range(), rect.bottom() - 0.5, line(ROW_LINE));
            let mut touched = response.clicked();
            ui.add_enabled_ui(editable, |ui| {
                touched |= row(ui, rect, index, &mut eq.bands[index], &mut remove);
            });
            if touched {
                *selected = Some(index);
            }
        }
        if let Some(index) = remove {
            remove_band(eq, selected, index);
        }
        let (row, _) = ui.allocate_exact_size(vec2(area.width(), ROW + 6.0), Sense::hover());
        let full = eq.bands.len() >= MAX_BANDS;
        ui.add_enabled_ui(editable && !full, |ui| {
            let size = vec2(button_width(ui, "Add band", true), CONTROL);
            let place = Rect::from_min_size(row.min + vec2(12.0, 4.0), size);
            let add = button_at(ui, place, Kind::Quiet, Some(Icon::Plus), "Add band");
            if add.clicked() {
                *selected = Some(eq.bands.len());
                eq.bands.push(Band {
                    enabled: true,
                    kind: BandKind::Peak,
                    freq_hz: 1_000.0,
                    gain_db: 0.0,
                    q: 1.0,
                });
            }
            if full {
                add.on_disabled_hover_text(format!("{MAX_BANDS} bands is the limit"));
            }
        });
    });
}

/// Returns whether the user touched the row.
fn row(ui: &mut Ui, rect: Rect, index: usize, band: &mut Band, remove: &mut Option<usize>) -> bool {
    let id = Id::unique("band").with(index);
    let columns = columns(rect);
    let n = index + 1;
    let on = switch_at(
        ui,
        cell(rect, columns.on),
        id.with("on"),
        &mut band.enabled,
        &format!("Band {n}"),
    );
    let mut touched = on.clicked() || on.gained_focus();

    let kind_rect = cell(rect, columns.kind).shrink2(vec2(0.0, 1.0));
    let label = format!("Band {n} type");
    let (kind, _) = menu_at(
        ui,
        kind_rect,
        id.with("kind"),
        kind_name(band.kind),
        &label,
        false,
        |ui| {
            menu_width(ui, 140.0);
            for (kind, name) in KINDS {
                if menu_item(ui, name, band.kind == kind, TEXT) {
                    band.kind = kind;
                }
            }
        },
    );
    touched |= kind.clicked() || kind.gained_focus();

    let color = if band.enabled { TEXT } else { TEXT3 };
    let numbers = [
        (Number::Freq, &mut band.freq_hz, "frequency"),
        (Number::Gain, &mut band.gain_db, "gain"),
        (Number::Q, &mut band.q, "Q"),
    ];
    for (x, (number, value, name)) in columns.numbers.into_iter().zip(numbers) {
        let response = number_at(
            ui,
            cell(rect, x),
            id.with(name),
            number,
            value,
            &format!("Band {n} {name}"),
            color,
        );
        touched |= response.changed() || response.gained_focus() || response.dragged();
    }

    let place = cell(rect, columns.remove).shrink2(vec2(0.0, 1.0));
    let name = format!("Remove band {n}");
    if icon_button_at(ui, place, id.with("remove"), Icon::Close, &name).clicked() {
        *remove = Some(index);
    }
    touched
}

pub fn remove_band(eq: &mut Eq, selected: &mut Option<usize>, index: usize) {
    if index < eq.bands.len() {
        eq.bands.remove(index);
        *selected = match *selected {
            Some(i) if i == index => None,
            Some(i) if i > index => Some(i - 1),
            other => other,
        };
    }
}
