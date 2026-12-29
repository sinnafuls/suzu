//! The design's controls. Each one draws in a given rectangle.

use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Popup, Pos2, Rect, Response, Role,
    Sense, StrokeKind, TextEdit, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};

use crate::icons::Icon;
use crate::theme::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Danger,
    Secondary,
    Quiet,
}

/// Runs `add` in part of the window.
pub fn region<R>(ui: &mut Ui, rect: Rect, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().max_rect(rect).id_salt(name), add)
        .inner
}

/// One line of text, cut with "…" when it does not fit. Returns its rectangle.
pub fn text(ui: &Ui, rect: Rect, align: Align2, text: &str, font: FontId, color: Color32) -> Rect {
    let galley = clipped(ui, text, font, color, rect.width());
    let place = align.align_size_within_rect(galley.size(), rect);
    ui.painter().galley(place.min, galley, color);
    place
}

fn clipped(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> std::sync::Arc<eframe::egui::Galley> {
    let mut job = eframe::egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = eframe::egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

pub fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, TEXT)
        .size()
        .x
}

/// The keyboard focus outline.
pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(1.0),
            CornerRadius::same(radius + 1),
            (2.0, ACCENT),
            StrokeKind::Outside,
        );
    }
}

pub fn button_width(ui: &Ui, label: &str, icon: bool) -> f32 {
    let icon = if icon { ICON + 6.0 } else { 0.0 };
    (text_width(ui, label, medium()) + icon + 20.0).ceil()
}

pub fn button_at(ui: &mut Ui, rect: Rect, kind: Kind, icon: Option<Icon>, label: &str) -> Response {
    let id = ui.scope_id().with(("button", label));
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    let hot = response.hovered();
    let (fill, border, color) = match kind {
        Kind::Primary => {
            let fill = if hot {
                ACCENT.gamma_multiply(0.86)
            } else {
                ACCENT
            };
            (fill, fill, ON_ACCENT)
        }
        Kind::Secondary | Kind::Danger => {
            let color = if kind == Kind::Danger { ERR } else { TEXT };
            (if hot { SELECTED } else { SURFACE }, BORDER, color)
        }
        Kind::Quiet => {
            let fill = if hot { SELECTED } else { Color32::TRANSPARENT };
            (fill, Color32::TRANSPARENT, TEXT2)
        }
    };
    ui.painter()
        .rect(rect, RADIUS, fill, line(border), StrokeKind::Inside);
    let icon_width = if icon.is_some() { ICON + 6.0 } else { 0.0 };
    let galley = clipped(ui, label, medium(), color, rect.width() - icon_width - 8.0);
    let left = rect.center().x - (galley.size().x + icon_width) / 2.0;
    if let Some(icon) = icon {
        icon.paint(
            ui.painter(),
            pos2(left + ICON / 2.0, rect.center().y),
            ICON,
            color,
        );
    }
    let top = rect.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(pos2(left + icon_width, top), galley, color);
    focus_ring(ui, &response, rect, RADIUS);
    response
}

/// A button as wide as its label, placed by the layout.
pub fn button(ui: &mut Ui, kind: Kind, label: &str) -> Response {
    let size = vec2(button_width(ui, label, false), CONTROL);
    let (_, rect) = ui.allocate_space(size);
    button_at(ui, rect, kind, None, label)
}

pub fn icon_button_at(ui: &mut Ui, rect: Rect, id: Id, icon: Icon, name: &str) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), name));
    if response.hovered() {
        ui.painter().rect_filled(rect, RADIUS, SELECTED);
    }
    icon.paint(ui.painter(), rect.center(), 16.0, TEXT2);
    focus_ring(ui, &response, rect, RADIUS);
    response
}

/// A button that stays lit while `on`. Flips it when clicked.
pub fn toggle_button_at(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    on: &mut bool,
    icon: Icon,
    label: &str,
    name: &str,
) -> Response {
    let mut response = ui.interact(rect, id, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, name));
    let fill = match (*on, response.hovered()) {
        (true, _) => SELECTED,
        (false, true) => HOVER,
        (false, false) => BG,
    };
    let color = if *on { TEXT } else { TEXT3 };
    ui.painter()
        .rect(rect, RADIUS, fill, line(BORDER), StrokeKind::Inside);
    let inner = rect.shrink2(vec2(10.0, 0.0));
    let at = pos2(inner.left() + ICON / 2.0, rect.center().y);
    icon.paint(ui.painter(), at, ICON, color);
    let words = inner.with_min_x(inner.left() + ICON + 6.0);
    text(ui, words, Align2::LEFT_CENTER, label, medium(), color);
    focus_ring(ui, &response, rect, RADIUS);
    response
}

/// A 32 × 18 switch, centred in `rect`. Flips `on` when clicked.
pub fn switch_at(ui: &mut Ui, rect: Rect, id: Id, on: &mut bool, name: &str) -> Response {
    let mut response = ui.interact(rect, id, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, name));
    let track = Rect::from_center_size(rect.center(), vec2(32.0, 18.0));
    let t = ui.ctx().animate_bool_with_time(id, *on, SWITCH_SECONDS);
    let (fill, border, knob) = if *on {
        (ACCENT, ACCENT, ON_ACCENT)
    } else {
        (Color32::TRANSPARENT, TEXT3, TEXT3)
    };
    ui.painter()
        .rect(track, 9, fill, line(border), StrokeKind::Inside);
    let x = track.left() + 9.0 + 14.0 * t;
    ui.painter()
        .circle_filled(pos2(x, track.center().y), 6.0, knob);
    focus_ring(ui, &response, track, RADIUS);
    response
}

/// Text with a chevron that opens a menu below it.
pub fn menu_at<R>(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    label: &str,
    name: &str,
    bordered: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> (Response, Option<R>) {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| {
        WidgetInfo::labeled(Role::ComboBox, ui.is_enabled(), format!("{name}: {label}"))
    });
    let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&response));
    let (fill, border) = match (bordered, response.hovered() || open) {
        (true, false) => (SURFACE, BORDER),
        (true, true) => (SELECTED, BORDER),
        (false, false) => (Color32::TRANSPARENT, Color32::TRANSPARENT),
        (false, true) => (SELECTED, Color32::TRANSPARENT),
    };
    ui.painter()
        .rect(rect, RADIUS, fill, line(border), StrokeKind::Inside);
    let (pad, font) = if bordered {
        (10.0, medium())
    } else {
        (8.0, body())
    };
    let inner = Rect::from_min_max(rect.min + vec2(pad, 0.0), rect.max - vec2(pad + 22.0, 0.0));
    let drawn = text(ui, inner, Align2::LEFT_CENTER, label, font, TEXT);
    let chevron = if bordered {
        rect.right() - pad - ICON / 2.0
    } else {
        drawn.right() + 6.0 + ICON / 2.0
    };
    Icon::ChevronDown.paint(ui.painter(), pos2(chevron, rect.center().y), ICON, TEXT3);
    focus_ring(ui, &response, rect, RADIUS);
    let result = Popup::menu(&response).show(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui)
    });
    (response, result.map(|r| r.inner))
}

/// Call first in a menu: menus are otherwise as wide as egui allows.
pub fn menu_width(ui: &mut Ui, width: f32) {
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.set_min_width(width);
    ui.set_max_width(width);
}

/// One line of a menu.
pub fn menu_item(ui: &mut Ui, label: &str, ticked: bool, color: Color32) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, CONTROL), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), ticked, label));
    if response.hovered() {
        ui.painter().rect_filled(rect, RADIUS, SELECTED);
    }
    let inner = Rect::from_min_max(rect.min + vec2(30.0, 0.0), rect.max - vec2(8.0, 0.0));
    text(ui, inner, Align2::LEFT_CENTER, label, body(), color);
    if ticked {
        Icon::Check.paint(
            ui.painter(),
            pos2(rect.left() + 16.0, rect.center().y),
            14.0,
            TEXT2,
        );
    }
    focus_ring(ui, &response, rect.shrink(2.0), RADIUS);
    response.clicked()
}

/// A labelled text box for dialogs.
pub fn labelled_field(ui: &mut Ui, id: Id, label: &str, value: &mut String) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let name = ui.label(
            eframe::egui::RichText::new(label)
                .font(small())
                .color(TEXT2),
        );
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), CONTROL));
        text_box(ui, rect, id, value, false).labelled_by(name.id)
    })
    .inner
}

/// A bordered text box. `wrong` marks what is in it as not acceptable.
pub fn text_box(ui: &mut Ui, rect: Rect, id: Id, value: &mut String, wrong: bool) -> Response {
    ui.painter().rect_filled(rect, RADIUS, BG);
    let response = ui.put(
        rect,
        TextEdit::singleline(value)
            .id(id)
            .font(body())
            .text_color(TEXT)
            .frame(eframe::egui::Frame::NONE.inner_margin(eframe::egui::Margin::symmetric(9, 0)))
            .align(Align2::LEFT_CENTER)
            .desired_width(rect.width())
            .min_size(rect.size())
            .char_limit(120),
    );
    let border = match (wrong, response.hovered()) {
        (true, _) => ERR,
        (false, true) => TEXT3,
        (false, false) => BORDER,
    };
    ui.painter()
        .rect_stroke(rect, RADIUS, line(border), StrokeKind::Inside);
    focus_ring(ui, &response, rect, RADIUS);
    response
}

/// One of the three in the corner. `draw` gets its colour.
pub fn window_button(
    ui: &mut Ui,
    rect: Rect,
    name: &str,
    closing: bool,
    draw: impl FnOnce(&Ui, Pos2, Color32),
) -> Response {
    let id = ui.scope_id().with(("window", name));
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let (fill, color) = match (response.hovered(), closing) {
        (false, _) => (Color32::TRANSPARENT, TEXT2),
        (true, false) => (SELECTED, TEXT),
        (true, true) => (CLOSE_HOVER, Color32::WHITE),
    };
    ui.painter().rect_filled(rect, 0, fill);
    draw(ui, rect.center(), color);
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, 0, (2.0, ACCENT), StrokeKind::Inside);
    }
    response.on_hover_cursor(CursorIcon::Default)
}
