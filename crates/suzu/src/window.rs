//! Title bar, window edges, footer and messages.

use eframe::egui::{
    Align2, CursorIcon, Id, PointerButton, Rect, ResizeDirection, Role, Sense, StrokeKind, Ui,
    ViewportCommand, WidgetInfo, pos2, text::LayoutJob, vec2,
};
use suzu_core::{Eq, Preamp};

use crate::app::{App, Page};
use crate::dialogs::Dialog;
use crate::icons::Icon;
use crate::model::{Side, set_auto_preamp};
use crate::number::{Number, number_at};
use crate::theme::*;
use crate::widgets::{
    Kind, button_at, button_width, focus_ring, menu_at, menu_item, menu_width, text, text_width,
    toggle_button_at, window_button,
};

/// Unlike `Sense::click_and_drag()`, not a stop for the Tab key.
pub const MOUSE_ONLY: Sense = Sense::CLICK.union(Sense::DRAG);

fn is_maximized(ui: &Ui) -> bool {
    ui.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// Lets a part of the window drag it, and maximise it with a double click.
pub fn drag_area(ui: &Ui, rect: Rect, name: &str) {
    let response = ui.interact(rect, Id::unique(("drag", name)), MOUSE_ONLY);
    if response.double_clicked() {
        let maximized = is_maximized(ui);
        ui.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if response.drag_started_by(PointerButton::Primary) {
        ui.send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

impl App {
    pub fn title_bar(&mut self, ui: &mut Ui, rect: Rect) {
        drag_area(ui, rect, "title");
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line(BORDER));

        let mut right = rect.right();
        let mut take = |width: f32| {
            right -= width;
            Rect::from_min_size(pos2(right, rect.top()), vec2(width, rect.height()))
        };
        // Taken from the right, drawn from the left, so Tab goes left to right.
        let (close, maximize, minimize) = (take(40.0), take(40.0), take(40.0));
        let control = |r: Rect| Rect::from_center_size(r.center(), vec2(r.width() - 8.0, CONTROL));
        if self.page == Page::Eq {
            let save = control(take(button_width(ui, "Save", false) + 8.0));
            let import = control(take(button_width(ui, "Import", false) + 8.0));
            let sides = control(take(64.0));
            self.title(ui, Rect::from_min_max(rect.min, pos2(right, rect.bottom())));

            let dirty = self.model.is_dirty();
            ui.add_enabled_ui(dirty, |ui| self.sides(ui, sides));
            let import_id = ui.scope_id().with("import");
            self.import_button(ui, import, import_id);
            let kind = if dirty {
                Kind::Primary
            } else {
                Kind::Secondary
            };
            ui.add_enabled_ui(dirty, |ui| {
                if button_at(ui, save, kind, None, "Save").clicked() {
                    self.save();
                }
            });
        } else {
            let area = Rect::from_min_max(rect.min + vec2(16.0, 0.0), pos2(right, rect.bottom()));
            text(
                ui,
                area,
                Align2::LEFT_CENTER,
                "Settings",
                page_title(),
                TEXT,
            );
        }

        let minimise = window_button(ui, minimize, "Minimise", false, |ui, at, color| {
            Icon::Minimise.paint(ui.painter(), at, ICON, color);
        });
        if minimise.clicked() {
            ui.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let maximized = is_maximized(ui);
        let name = if maximized { "Restore" } else { "Maximise" };
        let maximise = window_button(ui, maximize, name, false, |ui, at, color| {
            let square = Rect::from_center_size(at, vec2(9.0, 9.0));
            let outline = |rect| {
                ui.painter()
                    .rect(rect, 1, BG, line(color), StrokeKind::Inside);
            };
            if maximized {
                outline(square.shrink(1.0).translate(vec2(2.0, -2.0)));
                outline(square.shrink(1.0).translate(vec2(-1.0, 1.0)));
            } else {
                ui.painter()
                    .rect_stroke(square, 1, line(color), StrokeKind::Inside);
            }
        });
        if maximise.clicked() {
            ui.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        let close = window_button(ui, close, "Close window", true, |ui, at, color| {
            Icon::Close.paint(ui.painter(), at, ICON, color);
        });
        if close.clicked() {
            ui.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    /// "IEM / Profile *"
    fn title(&self, ui: &Ui, rect: Rect) {
        let area = rect.shrink2(vec2(16.0, 0.0));
        let Some(profile) = self.model.active() else {
            text(ui, area, Align2::LEFT_CENTER, "Flat", page_title(), TEXT);
            return;
        };
        let star = if self.model.is_dirty() { " *" } else { "" };
        let name = format!("{}{star}", profile.name);
        let name_width = text_width(ui, &name, page_title()).min(area.width() * 0.6);
        let mut left = area.left();
        if !profile.iem.is_empty() {
            let iem = Rect::from_min_max(
                area.min,
                pos2(area.right() - name_width - 18.0, area.bottom()),
            );
            let drawn = text(
                ui,
                iem,
                Align2::LEFT_CENTER,
                &profile.iem,
                page_title(),
                TEXT3,
            );
            let slash = Rect::from_min_size(
                pos2(drawn.right() + 5.0, area.top()),
                vec2(8.0, area.height()),
            );
            text(ui, slash, Align2::CENTER_CENTER, "/", page_title(), TEXT3);
            left = slash.right() + 5.0;
        }
        let rest = Rect::from_min_max(pos2(left, area.top()), area.max);
        text(ui, rest, Align2::LEFT_CENTER, &name, page_title(), TEXT);
    }

    /// The A|B switch: the current EQ against the saved one.
    fn sides(&mut self, ui: &mut Ui, rect: Rect) {
        ui.painter()
            .rect(rect, RADIUS, SURFACE, line(BORDER), StrokeKind::Inside);
        let (left, right) = rect.split_left_right_at_fraction(0.5);
        for (half, side, label, hint) in [
            (left, Side::A, "A", "Your changes"),
            (right, Side::B, "B", "The saved profile, at the same level"),
        ] {
            let id = ui.scope_id().with(label);
            let response = ui.interact(half, id, Sense::click());
            let on = self.model.side() == side;
            response.widget_info(|| {
                eframe::egui::WidgetInfo::selected(eframe::egui::Role::RadioButton, true, on, hint)
            });
            if on {
                ui.painter()
                    .rect_filled(half.shrink(2.0), RADIUS - 2, SELECTED);
            }
            let color = if on || response.hovered() {
                TEXT
            } else {
                TEXT3
            };
            text(ui, half, Align2::CENTER_CENTER, label, medium(), color);
            focus_ring(ui, &response, half, RADIUS);
            if response.on_hover_text(hint).clicked() {
                self.model.compare(side);
            }
        }
    }

    fn import_button(&mut self, ui: &mut Ui, rect: Rect, id: Id) {
        let _ = id;
        let response = button_at(ui, rect, Kind::Secondary, None, "Import");
        eframe::egui::Popup::menu(&response).show(|ui| {
            menu_width(ui, 150.0);
            if menu_item(ui, "Open a file\u{2026}", false, TEXT) {
                self.open_file(ui.ctx());
            }
            if menu_item(ui, "Paste text", false, TEXT) {
                ui.send_viewport_cmd(ViewportCommand::RequestPaste);
            }
        });
    }

    // Footer

    pub fn footer(&mut self, ui: &mut Ui, rect: Rect, eq: &mut Eq, editable: bool) {
        ui.painter().rect_filled(rect, 0, BG);
        ui.painter()
            .hline(rect.x_range(), rect.top() + 0.5, line(BORDER));
        let slot = |left: f32, width: f32| {
            let min = pos2(left, rect.center().y - CONTROL / 2.0);
            Rect::from_min_size(min, vec2(width, CONTROL))
        };

        // The EQ button at the end, the preamp, and the device in what is left.
        // As wide as its longer label, so that it never changes size.
        let eq_width = button_width(ui, "EQ off", true);
        let eq_at = slot(rect.right() - PAGE_MARGIN - eq_width, eq_width);
        let rate = format!("{} kHz", self.model.sample_rate() / 1000.0);
        let rate_width = text_width(ui, &rate, body()) + 20.0;
        let fixed = rate_width + 52.0 + 76.0 + 50.0 + 28.0;
        let free = eq_at.left() - 16.0 - rect.left() - PAGE_MARGIN - fixed;
        let name = self.device_label();
        let device_width = (text_width(ui, &name, medium()) + 42.0)
            .ceil()
            .min(free.max(60.0));
        let device = slot(rect.left() + PAGE_MARGIN, device_width);
        self.device_menu(ui, device, &name, "output");

        let rate_at = slot(device.right() + 12.0, rate_width);
        text(ui, rate_at, Align2::LEFT_CENTER, &rate, body(), TEXT3);
        let label_at = slot(rate_at.right(), 52.0);
        text(ui, label_at, Align2::LEFT_CENTER, "Preamp", body(), TEXT3);

        let sample_rate = self.model.sample_rate();
        let mut db = eq.preamp_db(sample_rate).unwrap_or(0.0);
        let over = eq.overshoot_db(sample_rate).unwrap_or(0.0);
        // Less than what rounding to 0.1 dB can cause is not worth a warning.
        let clips = eq.preamp != Preamp::Auto && over > 0.1;
        let auto = eq.preamp == Preamp::Auto;
        let value_at = slot(label_at.right(), 76.0);
        let color = if clips { WARN } else { TEXT };
        let response = ui
            .add_enabled_ui(editable && !auto, |ui| {
                let id = Self::id("preamp");
                number_at(ui, value_at, id, Number::Preamp, &mut db, "Preamp", color)
            })
            .inner;
        if response.changed() {
            eq.preamp = Preamp::Manual(db);
        }
        let auto_at = slot(value_at.right(), 50.0);
        ui.add_enabled_ui(editable, |ui| {
            let id = Self::id("auto preamp");
            let response = ui.interact(auto_at, id, Sense::click());
            response.widget_info(|| {
                eframe::egui::WidgetInfo::selected(
                    eframe::egui::Role::CheckBox,
                    ui.is_enabled(),
                    auto,
                    "Auto preamp",
                )
            });
            if auto || response.hovered() {
                ui.painter()
                    .rect_filled(auto_at.shrink2(vec2(2.0, 3.0)), RADIUS, SELECTED);
            }
            let color = if auto { TEXT } else { TEXT3 };
            text(ui, auto_at, Align2::CENTER_CENTER, "Auto", medium(), color);
            focus_ring(ui, &response, auto_at, RADIUS);
            let response = response.on_hover_text("Sets just enough preamp that boosts can't clip");
            if response.clicked() {
                set_auto_preamp(eq, !auto, sample_rate);
            }
        });
        if clips {
            let icon = slot(auto_at.right(), 24.0);
            Icon::Warning.paint(ui.painter(), icon.center(), 14.0, WARN);
            ui.interact(icon, Self::id("clip"), Sense::hover())
                .on_hover_text(format!("Can clip by up to {over:.1} dB"));
        }

        let on = &mut self.model.state.eq_on;
        let (label, hint) = if *on {
            ("EQ on", "Turn the EQ off")
        } else {
            ("EQ off", "Turn the EQ on")
        };
        toggle_button_at(ui, eq_at, Self::id("eq on"), on, Icon::Power, label, "EQ")
            .on_hover_text(hint);
    }

    pub fn device_label(&self) -> String {
        let name = self.model.device_name();
        if self.model.device_connected() || self.model.state.device.is_none() {
            name.to_owned()
        } else {
            format!("{name} (unplugged)")
        }
    }

    pub fn device_menu(&mut self, ui: &mut Ui, rect: Rect, label: &str, id: &str) {
        let id = Self::id(id);
        let names = self.model.devices.iter().filter(|d| d.connected);
        let widest = names
            .map(|d| text_width(ui, &d.full_name, body()) + 46.0)
            .fold(rect.width(), f32::max);
        let width = widest.min(420.0);
        let (_, chosen) = menu_at(ui, rect, id, label, "Output", true, |ui| {
            menu_width(ui, width);
            let mut chosen = None;
            for device in self.model.devices.iter().filter(|d| d.connected) {
                let ticked = Some(&device.id) == self.model.state.device.as_ref();
                if menu_item(ui, &device.full_name, ticked, TEXT) {
                    chosen = Some(device.id.clone());
                }
            }
            chosen
        });
        if let Some(id) = chosen.flatten() {
            self.selected = None;
            self.model.select_device(&id);
        }
    }

    pub fn flat_message(&mut self, ui: &mut Ui, rect: Rect) {
        let center = rect.center();
        let line_at =
            |y: f32| Rect::from_center_size(pos2(center.x, y), vec2(rect.width() - 32.0, 20.0));
        text(
            ui,
            line_at(center.y - 34.0),
            Align2::CENTER_CENTER,
            "Flat changes nothing",
            medium(),
            TEXT,
        );
        let hint = "Make a profile for your IEM to start tuning, or import one.";
        text(
            ui,
            line_at(center.y - 13.0),
            Align2::CENTER_CENTER,
            hint,
            body(),
            TEXT3,
        );
        let size = vec2(button_width(ui, "New profile", true), CONTROL);
        let place = Rect::from_center_size(pos2(center.x, center.y + 20.0), size);
        if button_at(ui, place, Kind::Secondary, Some(Icon::Plus), "New profile").clicked() {
            self.dialog = Some(Dialog::new_profile(""));
        }
    }

    // Messages

    /// A card in the bottom right corner, above the bar of the page.
    pub fn toast(&mut self, ui: &mut Ui, page: Rect) {
        const WIDTH: f32 = 356.0;
        const EDGE: f32 = 16.0;
        const LEFT: f32 = 42.0;
        const PAD: f32 = 12.0;
        let Some(toast) = &self.toast else {
            return;
        };
        let undo = toast.deleted.is_some();
        let width = WIDTH.min(page.width() - 2.0 * EDGE);
        let mut job = LayoutJob::simple(toast.text.clone(), medium(), TEXT, width - LEFT - 14.0);
        job.wrap.max_rows = 5;
        let words = ui.painter().layout_job(job);
        let button = if undo { 8.0 + CONTROL } else { 0.0 };
        let height = words.size().y + button + 2.0 * PAD;
        let foot = if self.page == Page::Eq {
            ACTION_BAR
        } else {
            0.0
        };
        let corner = page.max - vec2(EDGE, foot + EDGE);
        let rect = Rect::from_min_max(corner - vec2(width, height), corner);

        // Stops clicks from reaching what is underneath.
        ui.interact(rect, Self::id("toast"), MOUSE_ONLY);
        ui.painter()
            .rect(rect, CARD_RADIUS, SURFACE, line(BORDER), StrokeKind::Inside);
        let (icon, color) = if toast.error {
            (Icon::Error, ERR)
        } else {
            (Icon::Done, SUCCESS)
        };
        let at = rect.min + vec2(14.0 + ICON / 2.0, PAD + ICON / 2.0);
        icon.paint(ui.painter(), at, ICON, color);
        let below = rect.top() + PAD + words.size().y + 8.0;
        ui.painter().galley(rect.min + vec2(LEFT, PAD), words, TEXT);

        let place = Rect::from_min_size(
            pos2(rect.left() + LEFT, below),
            vec2(button_width(ui, "Undo", false), CONTROL),
        );
        if undo && button_at(ui, place, Kind::Secondary, None, "Undo").clicked() {
            if let Some(profile) = self.toast.take().and_then(|t| t.deleted) {
                let result = self.model.restore(profile);
                self.check("Couldn't bring the profile back", result);
            }
            return;
        }

        let center = rect.min + vec2(4.0, 4.0);
        let area = Rect::from_center_size(center, vec2(20.0, 20.0));
        let dismiss = ui.interact(area, Self::id("dismiss"), Sense::click());
        dismiss.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Dismiss"));
        let fill = if dismiss.hovered() { SELECTED } else { SURFACE };
        let edge = if dismiss.has_focus() { ACCENT } else { BORDER };
        ui.painter().circle(center, 10.0, fill, line(edge));
        Icon::Close.paint(ui.painter(), center, 11.0, TEXT2);
        if dismiss.clicked() {
            self.toast = None;
        }
    }

    // Edges

    /// Without a system frame, the edges have to start a resize themselves.
    pub fn window_edges(&self, ui: &Ui, full: Rect) {
        if is_maximized(ui) {
            return;
        }
        ui.painter()
            .rect_stroke(full, 0, line(BORDER), StrokeKind::Inside);
        const EDGE: f32 = 4.0;
        const CORNER: f32 = 10.0;
        let (l, r, t, b) = (full.left(), full.right(), full.top(), full.bottom());
        let area = |x0, y0, x1, y1| Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
        use ResizeDirection as D;
        for (rect, direction, cursor) in [
            (area(l, t, r, t + EDGE), D::North, CursorIcon::ResizeNorth),
            (area(l, b - EDGE, r, b), D::South, CursorIcon::ResizeSouth),
            (area(l, t, l + EDGE, b), D::West, CursorIcon::ResizeWest),
            (area(r - EDGE, t, r, b), D::East, CursorIcon::ResizeEast),
            (
                area(l, t, l + CORNER, t + EDGE),
                D::NorthWest,
                CursorIcon::ResizeNorthWest,
            ),
            (
                area(r - CORNER, t, r, t + EDGE),
                D::NorthEast,
                CursorIcon::ResizeNorthEast,
            ),
            (
                area(l, b - CORNER, l + CORNER, b),
                D::SouthWest,
                CursorIcon::ResizeSouthWest,
            ),
            (
                area(r - CORNER, b - CORNER, r, b),
                D::SouthEast,
                CursorIcon::ResizeSouthEast,
            ),
        ] {
            let id = Id::unique("edge").with(format!("{direction:?}"));
            let response = ui.interact(rect, id, Sense::DRAG);
            if response.drag_started_by(PointerButton::Primary) {
                ui.send_viewport_cmd(ViewportCommand::BeginResize(direction));
            }
            response.on_hover_cursor(cursor);
        }
    }
}
