//! "Find an EQ": the AutoEq browser.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::{
    Align2, Context, Key, Modifiers, OpenUrl, Rect, Role, ScrollArea, Sense, Ui, WidgetInfo, pos2,
    vec2,
};
use suzu_autoeq::{Client, Error, Fetched, Index, Measurement, Query};
use suzu_core::Eq;

use crate::app::{App, Page};
use crate::icons::Icon;
use crate::store::Source;
use crate::theme::*;
use crate::widgets::{Kind, button_at, button_width, link_at, text, text_box, text_width};

const BAR: f32 = 44.0;
const NOTE: f32 = 28.0;

enum Event {
    Index(Result<Fetched, Error>),
    Preset(Choice, Result<String, Error>),
}

/// One measurement of one model.
#[derive(Clone, PartialEq, Eq)]
struct Choice {
    model: String,
    measurement: Measurement,
}

enum Preset {
    Loading,
    Ready { eq: Eq, skipped: usize },
    Failed(String),
}

#[derive(Clone, Copy)]
enum Row {
    Model(usize),
    Measurement(usize, usize),
}

/// Lives as long as the window, so the list is only read once.
pub struct Finder {
    client: Client,
    pub search: String,
    index: Option<Arc<Index>>,
    loading: bool,
    /// Why the list is missing or may be old.
    problem: Option<Error>,
    rows: Vec<Row>,
    chosen: Option<(Choice, Preset)>,
    /// A preset is being fetched. One at a time is enough.
    busy: bool,
    events: (Sender<Event>, Receiver<Event>),
    focus: bool,
    reveal: bool,
}

impl Finder {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            search: String::new(),
            index: None,
            loading: false,
            problem: None,
            rows: Vec::new(),
            chosen: None,
            busy: false,
            events: channel(),
            focus: false,
            reveal: false,
        }
    }

    fn load(&mut self, ctx: &Context, refresh: bool) {
        if self.loading {
            return;
        }
        self.loading = true;
        let (client, sender, ctx) = (self.client.clone(), self.events.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = sender.send(Event::Index(client.index(refresh)));
            ctx.request_repaint();
        });
    }

    fn fetch(&mut self, ctx: &Context) {
        let Some((choice, Preset::Loading)) = &self.chosen else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        let choice = choice.clone();
        let (client, sender, ctx) = (self.client.clone(), self.events.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = client.preset(&choice.measurement);
            let _ = sender.send(Event::Preset(choice, result));
            ctx.request_repaint();
        });
    }

    fn search_again(&mut self) {
        self.rows.clear();
        let Some(index) = &self.index else {
            return;
        };
        for model in Query::new(&self.search).run(index) {
            self.rows.push(Row::Model(model));
            let count = index.models[model].measurements.len();
            self.rows
                .extend((0..count).map(|i| Row::Measurement(model, i)));
        }
    }

    fn choice(&self, row: Row) -> Option<Choice> {
        let Row::Measurement(model, i) = row else {
            return None;
        };
        let model = self.index.as_ref()?.models.get(model)?;
        Some(Choice {
            model: model.name.clone(),
            measurement: model.measurements.get(i)?.clone(),
        })
    }

    fn is_chosen(&self, row: Row) -> bool {
        let (Some((chosen, _)), Row::Measurement(model, i), Some(index)) =
            (&self.chosen, row, &self.index)
        else {
            return false;
        };
        index.models[model].measurements[i].path == chosen.measurement.path
    }

    /// The measurement `step` places from the chosen one.
    fn neighbour(&self, step: isize) -> Option<Row> {
        let is_measurement = |row: &&Row| matches!(row, Row::Measurement(..));
        let rows: Vec<&Row> = self.rows.iter().filter(is_measurement).collect();
        let at = rows.iter().position(|row| self.is_chosen(**row));
        let next = match at {
            Some(at) => at.checked_add_signed(step)?,
            None => 0,
        };
        rows.get(next).map(|row| **row)
    }

    pub fn ready(&self) -> bool {
        matches!(self.chosen, Some((_, Preset::Ready { .. })))
    }
}

impl App {
    pub fn open_finder(&mut self, ctx: &Context) {
        if self.page == Page::Find {
            return;
        }
        self.page = Page::Find;
        self.selected = None;
        self.finder.focus = true;
        self.finder.search.clear();
        self.finder.search_again();
        self.finder.load(ctx, false);
    }

    /// Leaves the browser and puts the EQ back as it was.
    pub fn close_finder(&mut self) {
        self.leave_finder();
        if self.page == Page::Find {
            self.page = Page::Eq;
        }
    }

    /// Ends the preview, if there is one.
    pub fn leave_finder(&mut self) {
        self.finder.chosen = None;
        if self.model.is_previewing() {
            self.model.set_preview(None);
        }
    }

    /// Handles finished downloads, on any page.
    pub fn receive_presets(&mut self, ctx: &Context) {
        while let Ok(event) = self.finder.events.1.try_recv() {
            match event {
                Event::Index(result) => {
                    self.finder.loading = false;
                    match result {
                        Ok(fetched) => {
                            self.finder.problem = fetched.stale;
                            self.finder.index = Some(Arc::new(fetched.index));
                            self.finder.search_again();
                        }
                        Err(error) => self.finder.problem = Some(error),
                    }
                }
                Event::Preset(choice, result) => {
                    self.finder.busy = false;
                    self.take_preset(&choice, result);
                    // The user may have moved on while this one loaded.
                    self.finder.fetch(ctx);
                }
            }
        }
    }

    fn take_preset(&mut self, choice: &Choice, result: Result<String, Error>) {
        let Some((chosen, preset)) = &mut self.finder.chosen else {
            return;
        };
        if chosen != choice {
            return;
        }
        // Whatever happened, the one before it is no longer chosen.
        self.model.set_preview(None);
        *preset = match result {
            Ok(text) => {
                let import = suzu_core::import(&text);
                let skipped = import.skipped.len();
                if import.bands.is_empty() {
                    Preset::Failed("This preset has no bands Suzu can use".into())
                } else {
                    let eq = import.into_eq();
                    self.model.set_preview(Some(eq.clone()));
                    Preset::Ready { eq, skipped }
                }
            }
            Err(Error::Offline) => {
                Preset::Failed("Offline, and this one hasn't been opened before".into())
            }
            Err(error) => Preset::Failed(error.to_string()),
        };
    }

    fn choose(&mut self, ctx: &Context, row: Row) {
        let Some(choice) = self.finder.choice(row) else {
            return;
        };
        let failed = matches!(self.finder.chosen, Some((_, Preset::Failed(_))));
        if self.finder.is_chosen(row) && !failed {
            return;
        }
        self.finder.chosen = Some((choice, Preset::Loading));
        self.finder.fetch(ctx);
    }

    /// Makes an editable profile of the preset being previewed.
    pub fn add_found(&mut self) {
        let Some((choice, Preset::Ready { eq, .. })) = self.finder.chosen.take() else {
            return;
        };
        let measurement = choice.measurement;
        let taken: HashSet<&str> = self
            .model
            .profiles
            .iter()
            .filter(|p| p.iem == choice.model)
            .map(|p| p.name.as_str())
            .collect();
        let name = if taken.contains("AutoEq") {
            format!("AutoEq ({})", measurement.measurer)
        } else {
            "AutoEq".to_owned()
        };
        let source = Source {
            measurer: measurement.measurer,
            rig: measurement.rig,
            path: measurement.path.join("/"),
            added: today(),
            original: eq.clone(),
        };
        self.close_finder();
        let result = self
            .model
            .create_from(&choice.model, &name, eq, Some(source));
        self.check("Couldn't add the profile", result);
    }

    pub fn finder_keys(&mut self, ctx: &Context) {
        let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if pressed(Key::Escape) {
            self.close_finder();
            return;
        }
        let step = isize::from(pressed(Key::ArrowDown)) - isize::from(pressed(Key::ArrowUp));
        if step != 0
            && let Some(row) = self.finder.neighbour(step)
        {
            self.choose(ctx, row);
            self.finder.reveal = true;
        }
        // From the search box only: on a button, Enter presses that.
        let searching = ctx.memory(|m| m.has_focus(Self::id("search")));
        if searching && self.finder.ready() && pressed(Key::Enter) {
            self.add_found();
        }
    }

    pub fn finder_panel(&mut self, ui: &mut Ui, area: Rect) {
        let bar = Rect::from_min_size(area.min, vec2(area.width(), BAR));
        let note = Rect::from_min_max(pos2(area.left(), area.bottom() - NOTE), area.max);
        let list = Rect::from_min_max(bar.left_bottom(), note.right_top());
        self.finder_bar(ui, bar);
        crate::widgets::region(ui, list, "found", |ui| self.finder_list(ui, list));
        finder_note(ui, note);
    }

    fn finder_bar(&mut self, ui: &mut Ui, bar: Rect) {
        ui.painter().rect_filled(bar, 0, SURFACE);
        ui.painter()
            .hline(bar.x_range(), bar.bottom() - 0.5, line(ROW_LINE));
        let finder = &mut self.finder;
        let slot = |left: f32, width: f32| {
            let min = pos2(left, bar.center().y - CONTROL / 2.0);
            Rect::from_min_size(min, vec2(width, CONTROL))
        };
        let label = if finder.index.is_none() && finder.problem.is_some() {
            "Retry"
        } else {
            "Refresh"
        };
        let refresh_width = button_width(ui, label, false);
        let refresh = slot(bar.right() - 12.0 - refresh_width, refresh_width);
        let search_width = (bar.width() * 0.45).clamp(200.0, 360.0);
        let search = slot(bar.left() + 12.0, search_width);

        let id = Self::id("search");
        let response = text_box(ui, search, id, &mut finder.search, false);
        response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Search"));
        if std::mem::take(&mut finder.focus) {
            response.request_focus();
        }
        if finder.search.is_empty() {
            let inner = search.shrink2(vec2(9.0, 0.0));
            let hint = "Search headphones and IEMs";
            text(ui, inner, Align2::LEFT_CENTER, hint, body(), TEXT3);
        }
        if response.changed() {
            finder.search_again();
        }

        let (status, color) = finder.status();
        let place = Rect::from_min_max(
            pos2(search.right() + 12.0, bar.top()),
            pos2(refresh.left() - 12.0, bar.bottom()),
        );
        text(ui, place, Align2::LEFT_CENTER, &status, small(), color);
        ui.add_enabled_ui(!finder.loading, |ui| {
            if button_at(ui, refresh, Kind::Secondary, None, label).clicked() {
                finder.load(ui.ctx(), true);
            }
        });
    }

    fn finder_list(&mut self, ui: &mut Ui, area: Rect) {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let Some(index) = self.finder.index.clone() else {
            let message = match &self.finder.problem {
                Some(Error::Offline) => "You're offline. The list is saved once it has loaded.",
                Some(_) => "The list couldn't be loaded.",
                None => "Loading the list\u{2026}",
            };
            text(ui, area, Align2::CENTER_CENTER, message, body(), TEXT3);
            return;
        };
        if self.finder.rows.is_empty() {
            let message = format!(
                "Nothing matches \u{201c}{}\u{201d}",
                self.finder.search.trim()
            );
            text(ui, area, Align2::CENTER_CENTER, &message, body(), TEXT3);
            return;
        }
        let mut scroll = ScrollArea::vertical().auto_shrink(false);
        if std::mem::take(&mut self.finder.reveal)
            && let Some(at) = self
                .finder
                .rows
                .iter()
                .position(|r| self.finder.is_chosen(*r))
        {
            // Keeps the chosen row in the middle.
            let offset = (at as f32 + 0.5) * ROW - area.height() / 2.0;
            scroll = scroll.vertical_scroll_offset(offset.max(0.0));
        }
        let mut clicked = None;
        let count = self.finder.rows.len();
        scroll.show_rows(ui, ROW, count, |ui, range| {
            for i in range {
                let row = self.finder.rows[i];
                let sense = match row {
                    Row::Model(_) => Sense::HOVER,
                    Row::Measurement(..) => Sense::click(),
                };
                let (_, rect) = ui.allocate_space(vec2(area.width(), ROW));
                let response = ui.interact(rect, ui.scope_id().with(("row", i)), sense);
                if self.finder_row(ui, rect, &index, row, &response) {
                    clicked = Some(row);
                }
            }
        });
        if let Some(row) = clicked {
            self.choose(ui.ctx(), row);
        }
    }

    fn finder_row(
        &self,
        ui: &Ui,
        rect: Rect,
        index: &Index,
        row: Row,
        response: &eframe::egui::Response,
    ) -> bool {
        let inner = rect.shrink2(vec2(16.0, 0.0));
        let (model, i) = match row {
            Row::Model(model) => {
                let name = &index.models[model].name;
                text(ui, inner, Align2::LEFT_CENTER, name, medium(), TEXT);
                return false;
            }
            Row::Measurement(model, i) => (&index.models[model], i),
        };
        let m = &model.measurements[i];
        let chosen = self.finder.is_chosen(row);
        response.widget_info(|| {
            let name = format!("{}, {}", model.name, m.measurer);
            WidgetInfo::selected(Role::Button, true, chosen, name)
        });
        if chosen || response.hovered() {
            let fill = if chosen { SELECTED } else { HOVER };
            ui.painter().rect_filled(rect, 0, fill);
        }
        let color = if chosen { TEXT } else { TEXT2 };
        let column = |from: f32, to: f32| {
            let x = |t: f32| inner.left() + 16.0 + (inner.width() - 16.0) * t;
            Rect::from_min_max(pos2(x(from), rect.top()), pos2(x(to) - 8.0, rect.bottom()))
        };
        let rig = m.rig.as_deref().unwrap_or("");
        text(
            ui,
            column(0.0, 0.34),
            Align2::LEFT_CENTER,
            &m.measurer,
            body(),
            color,
        );
        text(
            ui,
            column(0.34, 0.6),
            Align2::LEFT_CENTER,
            rig,
            body(),
            TEXT3,
        );
        text(
            ui,
            column(0.6, 0.74),
            Align2::LEFT_CENTER,
            m.form.name(),
            body(),
            TEXT3,
        );
        if chosen && let Some((_, preset)) = &self.finder.chosen {
            let (state, color) = match preset {
                Preset::Loading => ("Loading\u{2026}".to_owned(), TEXT3),
                Preset::Ready { skipped: 0, .. } => ("Previewing".to_owned(), TEXT2),
                Preset::Ready { skipped, .. } => (format!("{skipped} lines skipped"), WARN),
                Preset::Failed(why) => (why.clone(), ERR),
            };
            // A reason needs more room than the columns beside it.
            let from = if matches!(preset, Preset::Failed(_)) {
                0.34
            } else {
                0.74
            };
            if from < 0.5 {
                ui.painter().rect_filled(column(0.34, 1.0), 0, SELECTED);
            }
            text(
                ui,
                column(from, 1.0),
                Align2::RIGHT_CENTER,
                &state,
                small(),
                color,
            );
        }
        crate::widgets::focus_ring(ui, response, rect.shrink(3.0), RADIUS);
        response.clicked()
    }

    pub fn find_button(&mut self, ui: &mut Ui, rect: Rect) {
        let label = "Find an EQ";
        if button_at(ui, rect, Kind::Secondary, Some(Icon::Search), label).clicked() {
            self.open_finder(ui.ctx());
        }
    }
}

impl Finder {
    fn status(&self) -> (String, eframe::egui::Color32) {
        if self.loading && self.index.is_some() {
            return ("Checking for a newer list\u{2026}".into(), TEXT3);
        }
        match (&self.index, &self.problem) {
            (Some(_), Some(Error::Offline)) => ("Offline, using the saved list".into(), WARN),
            (_, Some(error)) => (error.to_string(), WARN),
            (Some(_), None) => {
                let models = self.rows.iter().filter(|r| matches!(r, Row::Model(_)));
                match models.count() {
                    1 => ("1 model".into(), TEXT3),
                    n => (format!("{n} models"), TEXT3),
                }
            }
            (None, None) => (String::new(), TEXT3),
        }
    }
}

/// What these presets are, whose they are, and where to make others.
fn finder_note(ui: &mut Ui, rect: Rect) {
    ui.painter().rect_filled(rect, 0, SURFACE);
    ui.painter()
        .hline(rect.x_range(), rect.top() + 0.5, line(ROW_LINE));
    let mut left = rect.left() + 16.0;
    let mut place = |ui: &Ui, words: &str| {
        let width = text_width(ui, words, small()).ceil();
        let at = Rect::from_min_size(pos2(left, rect.top()), vec2(width + 1.0, rect.height()));
        left += width;
        at
    };
    let mut say = |ui: &mut Ui, words: &str, url: Option<&str>| {
        let at = place(ui, words);
        match url {
            Some(url) => {
                if link_at(ui, at, words).clicked() {
                    ui.open_url(OpenUrl::new_tab(url));
                }
            }
            None => {
                text(ui, at, Align2::LEFT_CENTER, words, small(), TEXT3);
            }
        }
    };
    let wide = rect.width() > 660.0;
    say(ui, "A starting point for AutoEq's default target.", None);
    say(
        ui,
        if wide {
            "  For another, make one at "
        } else {
            "  Others: "
        },
        None,
    );
    say(ui, "autoeq.app", Some("https://autoeq.app"));
    say(ui, " or ", None);
    say(
        ui,
        "Crinacle's graph tool",
        Some("https://graph.hangout.audio/iem/"),
    );
    if wide {
        say(ui, " and import it.", None);
    }
}

/// Today in UTC, as `2026-12-28`.
fn today() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    date(seconds / 86_400)
}

/// Counts from 1 March, so that leap days come last.
fn date(days_since_1970: u64) -> String {
    let days = days_since_1970 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        for (days, date) in [
            (0, "1970-01-01"),
            (11_016, "2000-02-29"),
            (11_017, "2000-03-01"),
            (20_815, "2026-12-28"),
            (20_819, "2027-01-01"),
        ] {
            assert_eq!(super::date(days), date);
        }
    }
}
