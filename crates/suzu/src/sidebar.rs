//! Profiles, grouped by IEM.

use eframe::egui::{
    Align2, Popup, PopupCloseBehavior, Rect, RectAlign, Role, ScrollArea, Sense, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};

use crate::app::{App, Page, Toast};
use crate::dialogs::Dialog;
use crate::icons::Icon;
use crate::theme::*;
use crate::widgets::{focus_ring, menu_item, menu_width, region, text};
use crate::window::drag_area;

enum Action {
    Select(Option<String>),
    Edit(String, bool),
    Duplicate(String),
    Export(String),
    Reset(String),
    Delete(String),
    Collapse(String),
}

impl App {
    pub fn sidebar(&mut self, ui: &mut Ui, rect: Rect) {
        let narrow = self.narrow;
        ui.painter().rect_filled(rect, 0, SURFACE);
        ui.painter()
            .vline(rect.right() - 0.5, rect.y_range(), line(BORDER));
        let top = Rect::from_min_size(rect.min, vec2(rect.width(), TITLE_BAR));
        drag_area(ui, top, "sidebar");
        let x = if narrow {
            top.center().x
        } else {
            top.left() + 26.0
        };
        let mark = Rect::from_center_size(pos2(x, top.center().y), vec2(20.0, 20.0));
        ui.painter()
            .rect_stroke(mark, 4, line(TEXT), StrokeKind::Inside);
        text(ui, mark, Align2::CENTER_CENTER, "Sn", small(), TEXT);
        if !narrow {
            let name = top.with_min_x(top.left() + 42.0);
            text(ui, name, Align2::LEFT_CENTER, "Suzu", page_title(), TEXT);
        }

        let settings = Rect::from_min_size(
            rect.left_bottom() + vec2(8.0, -8.0 - CONTROL),
            vec2(rect.width() - 16.0, CONTROL),
        );
        let find = Rect::from_min_size(
            top.left_bottom() + vec2(8.0, 0.0),
            vec2(rect.width() - 16.0, CONTROL),
        );
        self.find_button(ui, find);
        let action = if narrow {
            self.profiles_button(ui, find.translate(vec2(0.0, CONTROL + 8.0)))
        } else {
            let list = Rect::from_min_max(
                pos2(rect.left(), find.bottom() + 8.0),
                pos2(rect.right() - 1.0, settings.top() - 8.0),
            );
            region(ui, list, "profiles", |ui| self.profile_list(ui, 8.0))
        };

        let open = self.page == Page::Settings;
        let icon = Some(Icon::Settings);
        if nav_row(ui, settings, "Settings", icon, open, TEXT2, narrow).clicked() {
            self.page = if open { Page::Eq } else { Page::Settings };
        }
        if let Some(action) = action {
            // Folding a group away is part of looking for a profile.
            self.profiles_open &= matches!(action, Action::Collapse(_));
            self.run(ui, action);
        }
    }

    /// The icon that opens the list of profiles beside a narrow sidebar.
    fn profiles_button(&mut self, ui: &Ui, rect: Rect) -> Option<Action> {
        let on = self.page == Page::Eq;
        let icon = Some(Icon::Headphones);
        let button = nav_row(ui, rect, "Profiles", icon, on, TEXT2, true);
        let mut open = self.profiles_open ^ button.clicked();
        let height = (ui.ctx().content_rect().height() - 160.0).min(420.0);
        // Not kept in egui's memory, which would close it for the menu of a row.
        let shown = Popup::from_response(&button)
            .open_bool(&mut open)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .align(RectAlign::RIGHT_START)
            .gap(12.0)
            .show(|ui| {
                ui.set_width(220.0);
                ui.set_max_height(height);
                self.profile_list(ui, 0.0)
            });
        self.profiles_open = open;
        shown.and_then(|shown| shown.inner)
    }

    /// `margin` is what stays free on both sides.
    fn profile_list(&self, ui: &mut Ui, margin: f32) -> Option<Action> {
        let mut action = None;
        ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
        let on_eq = self.page == Page::Eq;
        let active = self.model.active().map(|p| p.id.as_str());
        let shrink = [false, self.narrow];
        ScrollArea::vertical().auto_shrink(shrink).show(ui, |ui| {
            let width = ui.available_width();
            let next = |ui: &mut Ui, height: f32| {
                let (_, rect) = ui.allocate_space(vec2(width, height));
                rect.shrink2(vec2(margin, 0.0))
            };
            let mut group: Option<&str> = None;
            let mut hidden = false;
            for profile in &self.model.profiles {
                if group != Some(&profile.iem) {
                    if group.is_some() {
                        next(ui, 6.0);
                    }
                    group = Some(&profile.iem);
                    hidden = self.model.state.collapsed.contains(&profile.iem);
                    let rect = next(ui, GROUP_ROW);
                    if group_row(ui, rect, &profile.iem, hidden) {
                        action = Some(Action::Collapse(profile.iem.clone()));
                    }
                }
                let is_active = active == Some(profile.id.as_str());
                // The one in use stays in sight.
                if hidden && !is_active {
                    continue;
                }
                let star = if profile.draft.is_some() { " *" } else { "" };
                let rect = next(ui, CONTROL);
                let label = format!("{}{star}", profile.name);
                let response = ui
                    .push_id(&profile.id, |ui| {
                        nav_row(ui, rect, &label, None, is_active && on_eq, TEXT2, false)
                    })
                    .inner;
                if response.clicked() {
                    action = Some(Action::Select(Some(profile.id.clone())));
                }
                let id = || profile.id.clone();
                Popup::context_menu(&response).show(|ui| {
                    menu_width(ui, 150.0);
                    if menu_item(ui, "Rename", false, TEXT) {
                        action = Some(Action::Edit(id(), false));
                    }
                    if menu_item(ui, "Change IEM", false, TEXT) {
                        action = Some(Action::Edit(id(), true));
                    }
                    if menu_item(ui, "Duplicate", false, TEXT) {
                        action = Some(Action::Duplicate(id()));
                    }
                    if menu_item(ui, "Export\u{2026}", false, TEXT) {
                        action = Some(Action::Export(id()));
                    }
                    if profile.source.is_some() && menu_item(ui, "Reset to AutoEq", false, TEXT) {
                        action = Some(Action::Reset(id()));
                    }
                    if menu_item(ui, "Delete", false, ERR) {
                        action = Some(Action::Delete(id()));
                    }
                });
            }
            if group.is_some() {
                next(ui, 6.0);
            }
            let flat = next(ui, CONTROL);
            if nav_row(
                ui,
                flat,
                "Flat",
                None,
                active.is_none() && on_eq,
                TEXT2,
                false,
            )
            .clicked()
            {
                action = Some(Action::Select(None));
            }
            let new = next(ui, CONTROL);
            if nav_row(
                ui,
                new,
                "New profile",
                Some(Icon::Plus),
                false,
                TEXT3,
                false,
            )
            .clicked()
            {
                action = Some(Action::Edit(String::new(), false));
            }
        });
        action
    }

    fn run(&mut self, ui: &Ui, action: Action) {
        match action {
            Action::Select(id) => self.select_profile(id.as_deref()),
            Action::Collapse(iem) => {
                let collapsed = &mut self.model.state.collapsed;
                if !collapsed.remove(&iem) {
                    collapsed.insert(iem);
                }
            }
            Action::Edit(id, iem_first) => {
                let profile = self.model.profiles.iter().find(|p| p.id == id);
                self.dialog = Some(match profile {
                    Some(profile) => Dialog::edit(profile, iem_first),
                    None => Dialog::new_profile(self.model.active().map_or("", |p| &p.iem)),
                });
            }
            Action::Duplicate(id) => {
                let result = self.model.duplicate(&id);
                self.selected = None;
                self.check("Couldn't duplicate the profile", result);
            }
            Action::Export(id) => {
                if let Some(profile) = self.model.profiles.iter().find(|p| p.id == id) {
                    self.export_file(ui.ctx(), profile);
                }
            }
            Action::Reset(id) => {
                self.selected = None;
                self.page = Page::Eq;
                let result = self.model.reset_to_source(&id);
                self.check("Couldn't save your changes", result);
            }
            Action::Delete(id) => match self.model.delete(&id) {
                Ok(deleted) => {
                    self.selected = None;
                    self.toast = deleted.map(|profile| Toast {
                        text: format!("Deleted {}", profile.name),
                        error: false,
                        deleted: Some(profile),
                    });
                }
                Err(error) => self.error(format!("Couldn't delete the profile: {error}")),
            },
        }
    }
}

/// With `icon_only`, the label is a tooltip.
fn nav_row(
    ui: &Ui,
    rect: Rect,
    label: &str,
    icon: Option<Icon>,
    selected: bool,
    color: eframe::egui::Color32,
    icon_only: bool,
) -> eframe::egui::Response {
    let response = ui.interact(rect, ui.scope_id().with(("nav", label)), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, label));
    let (fill, color, font) = match (selected, response.hovered()) {
        (true, _) => (SELECTED, TEXT, medium()),
        (false, true) => (HOVER, color, body()),
        (false, false) => (SURFACE, color, body()),
    };
    ui.painter().rect_filled(rect, RADIUS, fill);
    if let (true, Some(icon)) = (icon_only, icon) {
        icon.paint(ui.painter(), rect.center(), ICON, color);
        focus_ring(ui, &response, rect.shrink(1.0), RADIUS);
        return response.on_hover_text(label);
    }
    let mut inner = rect.shrink2(vec2(8.0, 0.0));
    match icon {
        Some(icon) => {
            icon.paint(
                ui.painter(),
                pos2(inner.left() + 8.0, rect.center().y),
                16.0,
                color,
            );
            inner.min.x += 24.0;
        }
        // Lines up with the text of the group headings.
        None => inner.min.x += 16.0,
    }
    text(ui, inner, Align2::LEFT_CENTER, label, font, color);
    focus_ring(ui, &response, rect.shrink(1.0), RADIUS);
    response
}

/// Returns whether it was clicked.
fn group_row(ui: &Ui, rect: Rect, iem: &str, hidden: bool) -> bool {
    let name = if iem.is_empty() {
        "No IEM".to_owned()
    } else {
        iem.to_owned()
    };
    let response = ui.interact(rect, ui.scope_id().with(("group", iem)), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, !hidden, &name));
    let icon = if hidden {
        Icon::ChevronRight
    } else {
        Icon::ChevronDown
    };
    let color = if response.hovered() { TEXT2 } else { TEXT3 };
    icon.paint(
        ui.painter(),
        pos2(rect.left() + 12.0, rect.center().y),
        12.0,
        color,
    );
    let inner = Rect::from_min_max(rect.min + vec2(24.0, 0.0), rect.max);
    text(ui, inner, Align2::LEFT_CENTER, &name, small(), color);
    focus_ring(ui, &response, rect.shrink(1.0), RADIUS);
    response.clicked()
}
