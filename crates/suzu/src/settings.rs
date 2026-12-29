//! The settings page.

use eframe::egui::{Align2, CornerRadius, Id, Rect, ScrollArea, StrokeKind, Ui, pos2, vec2};

use crate::app::App;
use crate::dialogs::Dialog;
use crate::icons::Icon;
use crate::theme::*;
use crate::widgets::{Kind, button_at, button_width, switch_at, text};

const LICENCES: &str = "Suzu: MIT or Apache-2.0. AutoEq presets: MIT. Hanken Grotesk: SIL OFL 1.1.";

/// Rows in one bordered box.
struct Section {
    rect: Rect,
    next: f32,
    rows: usize,
}

const ROW_HEIGHT: f32 = 48.0;

impl Section {
    fn new(ui: &mut Ui, heading: &str, rows: usize) -> Self {
        let (_, title) = ui.allocate_space(vec2(ui.available_width(), 18.0));
        text(
            ui,
            title,
            Align2::LEFT_CENTER,
            heading,
            self::heading(),
            TEXT,
        );
        ui.add_space(8.0);
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW_HEIGHT * rows as f32));
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(PANEL_RADIUS),
            line(BORDER),
            StrokeKind::Inside,
        );
        ui.add_space(18.0);
        Self {
            rect,
            next: rect.top(),
            rows,
        }
    }

    /// Draws a label and hint, and returns where a control of `width` goes.
    fn row(&mut self, ui: &Ui, label: &str, hint: &str, width: f32) -> Rect {
        let row = Rect::from_min_size(
            pos2(self.rect.left(), self.next),
            vec2(self.rect.width(), ROW_HEIGHT),
        );
        self.next = row.bottom();
        self.rows -= 1;
        if self.rows > 0 {
            ui.painter().hline(
                row.shrink(1.0).x_range(),
                row.bottom() - 0.5,
                line(ROW_LINE),
            );
        }
        let control = Rect::from_min_size(
            pos2(row.right() - 12.0 - width, row.center().y - CONTROL / 2.0),
            vec2(width, CONTROL),
        );
        let area = Rect::from_min_max(
            row.min + vec2(12.0, 0.0),
            pos2(control.left() - 16.0, row.bottom()),
        );
        if hint.is_empty() {
            text(ui, area, Align2::LEFT_CENTER, label, body(), TEXT);
        } else {
            let (upper, lower) = area.split_top_bottom_at_fraction(0.5);
            text(ui, upper, Align2::LEFT_BOTTOM, label, body(), TEXT);
            text(ui, lower, Align2::LEFT_TOP, hint, small(), TEXT3);
        }
        control
    }
}

impl App {
    pub fn settings(&mut self, ui: &mut Ui, area: Rect) {
        let inner = Rect::from_min_max(area.min + vec2(24.0, 0.0), area.max - vec2(8.0, 0.0));
        crate::widgets::region(ui, inner, "settings", |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.set_max_width((inner.width() - 16.0).min(640.0));
                ui.add_space(16.0);
                self.sound_section(ui);
                self.tray_section(ui);
                self.files_section(ui);
                about_section(ui);
            });
        });
    }

    fn sound_section(&mut self, ui: &mut Ui) {
        let mut section = Section::new(ui, "Sound", 4);
        let label = self.device_label();
        let width = (crate::widgets::text_width(ui, &label, body()) + 40.0).min(260.0);
        let place = section.row(
            ui,
            "Output",
            "Each output remembers its last profile",
            width,
        );
        self.device_menu(ui, place, &label, true);

        let place = section.row(ui, "EQ", "", 32.0);
        switch_at(
            ui,
            place,
            Id::unique("eq on, settings"),
            &mut self.model.state.eq_on,
            "EQ",
        );

        let job = self.engine.job();
        let width = button_width(ui, job.name(), false);
        let hint = if self.setting_up {
            "Waiting for the installer\u{2026}".to_owned()
        } else {
            self.engine.details()
        };
        let place = section.row(ui, "Audio engine", &hint, width);
        let possible = !self.setting_up && self.model.state.device.is_some();
        ui.add_enabled_ui(possible, |ui| {
            if button_at(ui, place, Kind::Secondary, None, job.name()).clicked() {
                self.dialog = Some(Dialog::Setup(job));
            }
        });
        section.row(
            ui,
            "Exclusive mode",
            "Apps that use ASIO or WASAPI exclusive mode bypass the EQ",
            0.0,
        );
    }

    fn tray_section(&mut self, ui: &mut Ui) {
        let mut section = Section::new(ui, "Tray", 2);
        let hint = "Switch profiles from the taskbar, also with this window closed";
        let place = section.row(ui, "Show tray icon", hint, 32.0);
        let id = Id::unique("show tray");
        let show = &mut self.model.state.show_tray;
        switch_at(ui, place, id, show, "Show tray icon");
        if self.model.show_tray_changed() {
            // Written now: the tray looks at the file when it starts.
            let result = self.model.sync().map(|_| ());
            self.check("Couldn't save the setting", result);
            if self.model.state.show_tray {
                (self.start_tray)(self.model.store());
            }
        }

        let label = "Start tray with Windows";
        let place = section.row(ui, label, "The EQ works without it", 32.0);
        let shown = self.model.state.show_tray;
        ui.add_enabled_ui(shown, |ui| {
            // Without the icon it would start and end at once.
            let mut on = shown && self.autostarts;
            let id = Id::unique("start tray");
            if switch_at(ui, place, id, &mut on, label).clicked() {
                let result = (self.autostart.set)(on);
                self.check("Couldn't change what starts with Windows", result);
                self.autostarts = (self.autostart.is_on)();
            }
        });
    }

    fn files_section(&mut self, ui: &mut Ui) {
        let mut section = Section::new(ui, "Files", 1);
        let folder = self.model.store().profiles_dir();
        let width = button_width(ui, "Open folder", true);
        let place = section.row(ui, "Profiles", &folder.display().to_string(), width);
        if button_at(
            ui,
            place,
            Kind::Secondary,
            Some(Icon::Folder),
            "Open folder",
        )
        .clicked()
        {
            let result = std::fs::create_dir_all(&folder)
                .and_then(|()| std::process::Command::new("explorer").arg(&folder).spawn());
            self.check("Couldn't open the folder", result.map(|_| ()));
        }
    }
}

fn about_section(ui: &mut Ui) {
    let mut section = Section::new(ui, "About", 2);
    section.row(
        ui,
        "Suzu",
        concat!("Version ", env!("CARGO_PKG_VERSION")),
        0.0,
    );
    section.row(ui, "Licences", LICENCES, 0.0);
}
