//! "Find an EQ": a command palette over the AutoEq presets.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::{
    Align2, Color32, Context, Frame, Id, Key, Margin, Modal, Modifiers, OpenUrl, Rect, Role,
    ScrollArea, Sense, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use suzu_autoeq::{Client, Error, Fetched, Form, Index, Measurement, Query};
use suzu_core::Eq;

use crate::app::{App, Page};
use crate::dialogs::Dialog;
use crate::icons::Icon;
use crate::store::Source;
use crate::theme::*;
use crate::widgets::{focus_ring, text, text_box};

const WIDTH: f32 = 560.0;
/// Headings are as tall as results, so that long lists stay cheap to draw.
const ROW: f32 = 34.0;
/// Suggestions of one kind while nothing is typed.
const MOST: usize = 5;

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Heading(&'static str),
    /// A model and one of its measurements.
    Found(usize, usize),
    Action(Action),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Refresh,
    AutoEqApp,
    Crinacle,
}

impl Action {
    const ALL: [Self; 3] = [Self::Refresh, Self::AutoEqApp, Self::Crinacle];

    fn name(self) -> &'static str {
        match self {
            Self::Refresh => "Refresh the list",
            Self::AutoEqApp => "Make one for another target at autoeq.app",
            Self::Crinacle => "Make one with Crinacle's graph tool",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Refresh => Icon::Refresh,
            Self::AutoEqApp | Self::Crinacle => Icon::External,
        }
    }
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
    /// The highlighted row. Never a heading, unless there is nothing else.
    cursor: usize,
    /// The user's own IEMs, suggested before anything is typed.
    own: Vec<String>,
    /// What is being previewed, always the highlighted row.
    chosen: Option<(Choice, Preset)>,
    /// A preset is being fetched. One at a time is enough.
    busy: bool,
    events: (Sender<Event>, Receiver<Event>),
    /// Add the chosen one as soon as it is there.
    adding: bool,
    /// Scroll to the highlighted row.
    reveal: bool,
    /// How far the list is scrolled.
    offset: f32,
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
            cursor: 0,
            own: Vec::new(),
            chosen: None,
            busy: false,
            events: channel(),
            adding: false,
            reveal: false,
            offset: 0.0,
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
        let typed = self.search.trim().to_lowercase();
        if let Some(index) = &self.index {
            let own = |iem: &String| Query::new(iem).run(index).first().copied();
            let own: Vec<usize> = self.own.iter().filter_map(own).collect();
            if typed.is_empty() && !own.is_empty() {
                self.rows.push(Row::Heading("Your IEMs"));
                let found = own.into_iter().flat_map(|model| measurements(index, model));
                self.rows.extend(found.take(MOST).map(|(_, row)| row));
            } else {
                let most = if typed.is_empty() { MOST } else { usize::MAX };
                let found = Query::new(&self.search).run(index);
                let found = found.into_iter().flat_map(|m| measurements(index, m));
                self.rows.extend(grouped(found, most));
                if self.rows.is_empty() {
                    self.rows.push(Row::Heading("No headphone matches"));
                }
            }
        }
        let actions = Action::ALL
            .into_iter()
            .filter(|action| action.name().to_lowercase().contains(&typed));
        let actions: Vec<Row> = actions.map(Row::Action).collect();
        if !actions.is_empty() {
            self.rows.push(Row::Heading("Actions"));
            self.rows.extend(actions);
        }
        // A newer list may have moved the one being previewed.
        let at = self.rows.iter().position(|row| self.is_chosen(*row));
        self.cursor = at.unwrap_or(0);
        if at.is_none() {
            self.step(1);
        }
        self.reveal = true;
    }

    /// Moves the highlight, past headings and round the ends.
    fn step(&mut self, by: isize) {
        let count = self.rows.len() as isize;
        for i in 1..=count {
            let at = (self.cursor as isize + by * i).rem_euclid(count) as usize;
            if !matches!(self.rows[at], Row::Heading(_)) {
                self.cursor = at;
                return;
            }
        }
    }

    fn choice(&self, row: Row) -> Option<Choice> {
        let Row::Found(model, i) = row else {
            return None;
        };
        let model = self.index.as_ref()?.models.get(model)?;
        Some(Choice {
            model: model.name.clone(),
            measurement: model.measurements.get(i)?.clone(),
        })
    }

    fn is_chosen(&self, row: Row) -> bool {
        let chosen = self.chosen.as_ref().map(|(choice, _)| choice);
        chosen.is_some() && self.choice(row).as_ref() == chosen
    }

    #[cfg(test)]
    pub fn ready(&self) -> bool {
        matches!(self.chosen, Some((_, Preset::Ready { .. })))
    }

    /// Whatever keeps the list from being there or being new.
    fn notice(&self) -> Option<(String, Color32)> {
        match (&self.index, &self.problem) {
            _ if self.loading && self.index.is_none() => {
                Some(("Loading the list\u{2026}".into(), TEXT3))
            }
            (Some(_), Some(Error::Offline)) => Some(("Offline, using the saved list".into(), WARN)),
            (None, Some(Error::Offline)) => Some((
                "You're offline. The list is saved once it has loaded.".into(),
                WARN,
            )),
            (_, Some(error)) => Some((error.to_string(), WARN)),
            (_, None) => None,
        }
    }
}

fn measurements(index: &Index, model: usize) -> impl Iterator<Item = (Form, Row)> {
    let all = index.models[model].measurements.iter().enumerate();
    all.map(move |(i, m)| (m.form, Row::Found(model, i)))
}

/// Under a heading for each kind, the one with the best match first.
fn grouped(found: impl Iterator<Item = (Form, Row)>, most: usize) -> Vec<Row> {
    let mut groups: Vec<(Form, Vec<Row>)> = Vec::new();
    for (form, row) in found {
        match groups.iter_mut().find(|(of, _)| *of == form) {
            Some((_, rows)) if rows.len() >= most => {}
            Some((_, rows)) => rows.push(row),
            None => groups.push((form, vec![row])),
        }
    }
    let heading = |form| match form {
        Form::InEar => "IEMs",
        Form::Earbud => "Earbuds",
        Form::OverEar => "Headphones",
        Form::Unknown => "Other",
    };
    groups
        .into_iter()
        .flat_map(|(form, rows)| std::iter::once(Row::Heading(heading(form))).chain(rows))
        .collect()
}

impl App {
    pub fn open_finder(&mut self, ctx: &Context) {
        self.page = Page::Eq;
        self.selected = None;
        self.dialog = Some(Dialog::Find);
        self.finder.own = self.model.iems();
        self.finder.search.clear();
        self.finder.cursor = 0;
        self.finder.search_again();
        self.finder.load(ctx, false);
    }

    /// Ends the preview, if there is one.
    pub fn leave_finder(&mut self) {
        self.finder.chosen = None;
        self.finder.adding = false;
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
                    if self.finder.adding {
                        self.add_found();
                    }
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
        if matches!(preset, Preset::Failed(_)) {
            self.finder.adding = false;
        }
    }

    /// Previews the highlighted row, if it is a preset.
    fn preview(&mut self, ctx: &Context) {
        let row = self.finder.rows[self.finder.cursor];
        let failed = matches!(self.finder.chosen, Some((_, Preset::Failed(_))));
        if self.finder.is_chosen(row) && !failed {
            return;
        }
        match self.finder.choice(row) {
            Some(choice) => {
                self.finder.adding = false;
                self.finder.chosen = Some((choice, Preset::Loading));
                self.finder.fetch(ctx);
            }
            None => self.leave_finder(),
        }
    }

    /// Enter, or a click on the row that is highlighted already.
    fn accept_row(&mut self, ctx: &Context) {
        match self.finder.rows.get(self.finder.cursor) {
            Some(Row::Found(..)) => {
                self.preview(ctx);
                self.finder.adding = true;
                self.add_found();
            }
            Some(Row::Action(Action::Refresh)) => self.finder.load(ctx, true),
            Some(Row::Action(Action::AutoEqApp)) => {
                ctx.open_url(OpenUrl::new_tab("https://autoeq.app"));
            }
            Some(Row::Action(Action::Crinacle)) => {
                ctx.open_url(OpenUrl::new_tab("https://graph.hangout.audio/iem/"));
            }
            Some(Row::Heading(_)) | None => {}
        }
    }

    /// Makes an editable profile of the preset being previewed, once it is there.
    fn add_found(&mut self) {
        let Some((choice, Preset::Ready { eq, .. })) = &self.finder.chosen else {
            return;
        };
        let (choice, eq) = (choice.clone(), eq.clone());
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
        self.leave_finder();
        self.dialog = None;
        let result = self
            .model
            .create_from(&choice.model, &name, eq, Some(source));
        self.check("Couldn't add the profile", result);
    }

    /// The palette. Looks and works like the one in Suigin.
    pub fn finder_dialog(&mut self, ctx: &Context) {
        let frame = Frame::new()
            .fill(SURFACE)
            .stroke(line(BORDER))
            .corner_radius(DIALOG_RADIUS)
            .inner_margin(Margin::same(20));
        let modal = Modal::new(Id::unique("find"))
            .backdrop_color(Color32::from_black_alpha(153))
            .frame(frame)
            .show(ctx, |ui| {
                let screen = ui.ctx().content_rect().size();
                ui.set_width(WIDTH.min(screen.x - 64.0));
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                self.finder_search(ui);
                self.finder_list(ui, (screen.y - 160.0).clamp(120.0, 420.0));
            });
        if modal.should_close() {
            self.dialog = None;
        }
    }

    fn finder_search(&mut self, ui: &mut Ui) {
        // Taken before the field, which would use them.
        let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let step = isize::from(pressed(Key::ArrowDown)) - isize::from(pressed(Key::ArrowUp));
        let enter = pressed(Key::Enter);

        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), CONTROL));
        let id = Self::id("search");
        let response = text_box(ui, rect, id, &mut self.finder.search, false);
        response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Search"));
        // Typing always goes here, also after a click on a row.
        if !response.has_focus() {
            response.request_focus();
        }
        if self.finder.search.is_empty() {
            let inner = rect.shrink2(vec2(9.0, 0.0));
            let hint = "Search IEMs, headphones and actions";
            text(ui, inner, Align2::LEFT_CENTER, hint, body(), TEXT3);
        }
        if response.changed() {
            self.leave_finder();
            self.finder.search_again();
        }
        if step != 0 && !self.finder.rows.is_empty() {
            // The first press lets the highlighted one be heard.
            let row = self.finder.rows[self.finder.cursor];
            if self.finder.chosen.is_some() || !matches!(row, Row::Found(..)) {
                self.finder.step(step);
            }
            self.finder.reveal = true;
            self.preview(ui.ctx());
        }
        if enter {
            self.accept_row(ui.ctx());
        }
        if let Some((notice, color)) = self.finder.notice() {
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 28.0));
            text(ui, rect, Align2::LEFT_BOTTOM, &notice, small(), color);
        }
    }

    fn finder_list(&mut self, ui: &mut Ui, height: f32) {
        let finder = &mut self.finder;
        let mut scroll = ScrollArea::vertical()
            .id_salt("found")
            .auto_shrink(false)
            .max_height(height)
            .min_scrolled_height(height);
        if std::mem::take(&mut finder.reveal) {
            let mut top = finder.cursor as f32 * ROW;
            let bottom = top + ROW;
            // With its heading, if that is right above.
            if finder.cursor > 0 && matches!(finder.rows[finder.cursor - 1], Row::Heading(_)) {
                top -= ROW;
            }
            finder.offset = finder.offset.max(bottom - height).min(top).max(0.0);
            scroll = scroll.vertical_scroll_offset(finder.offset);
        }
        let mut clicked = None;
        let finder = &self.finder;
        let output = scroll.show_rows(ui, ROW, finder.rows.len(), |ui, range| {
            for i in range {
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
                if finder.row(ui, rect, i) {
                    clicked = Some(i);
                }
            }
        });
        self.finder.offset = output.state.clamped_offset().y;
        if let Some(i) = clicked {
            let again = self.finder.is_chosen(self.finder.rows[i]);
            self.finder.cursor = i;
            if again || matches!(self.finder.rows[i], Row::Action(_)) {
                self.accept_row(ui.ctx());
            } else {
                self.preview(ui.ctx());
            }
        }
    }

    /// The search box of the sidebar, or its icon. Opens the palette.
    pub fn find_button(&mut self, ui: &mut Ui, rect: Rect) {
        let label = "Find an EQ";
        let response = ui.interact(rect, Self::id("find"), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
        let fill = if response.hovered() { SELECTED } else { BG };
        ui.painter()
            .rect(rect, RADIUS, fill, line(BORDER), StrokeKind::Inside);
        focus_ring(ui, &response, rect, RADIUS);
        let icon = if self.narrow {
            rect.center()
        } else {
            pos2(rect.left() + 16.0, rect.center().y)
        };
        Icon::Search.paint(ui.painter(), icon, ICON, TEXT3);
        if !self.narrow {
            let inner = Rect::from_min_max(rect.min + vec2(32.0, 0.0), rect.max - vec2(8.0, 0.0));
            text(ui, inner, Align2::LEFT_CENTER, label, body(), TEXT3);
            text(ui, inner, Align2::RIGHT_CENTER, "Ctrl K", small(), TEXT3);
        }
        if response.on_hover_text("Find an EQ, Ctrl K").clicked() {
            self.open_finder(ui.ctx());
        }
    }
}

impl Finder {
    /// Draws one row. Returns whether it was clicked.
    fn row(&self, ui: &Ui, rect: Rect, i: usize) -> bool {
        let row = self.rows[i];
        let on = i == self.cursor;
        let (icon, name, note) = match row {
            Row::Heading(words) => {
                let low = rect.with_max_y(rect.bottom() - 4.0);
                text(ui, low, Align2::LEFT_BOTTOM, words, small(), TEXT3);
                return false;
            }
            Row::Found(..) => {
                let Some(Choice { model, measurement }) = self.choice(row) else {
                    return false;
                };
                let note = match measurement.rig {
                    Some(rig) => format!("{} on {rig}", measurement.measurer),
                    None => measurement.measurer,
                };
                (Icon::Headphones, model, note)
            }
            Row::Action(action) => (action.icon(), action.name().to_owned(), String::new()),
        };
        // Not a stop for the Tab key: the arrow keys come here.
        let response = ui.interact(rect, ui.scope_id().with(("row", i)), Sense::CLICK);
        response.widget_info(|| {
            let label = if note.is_empty() {
                name.clone()
            } else {
                format!("{name}, {note}")
            };
            WidgetInfo::selected(Role::Button, true, on, label)
        });
        if on || response.hovered() {
            let fill = if on { SELECTED } else { HOVER };
            ui.painter().rect_filled(rect, RADIUS, fill);
        }
        let center = rect.center().y;
        icon.paint(ui.painter(), pos2(rect.left() + 18.0, center), 16.0, TEXT2);

        let (end, color, failed) = match &self.chosen {
            Some((_, preset)) if on && self.is_chosen(row) => match preset {
                Preset::Loading => ("Loading\u{2026}".to_owned(), TEXT3, false),
                Preset::Ready { skipped: 0, .. } => ("Enter to add".to_owned(), TEXT3, false),
                Preset::Ready { skipped, .. } => (
                    format!("{skipped} lines skipped, Enter to add"),
                    WARN,
                    false,
                ),
                Preset::Failed(why) => (why.clone(), ERR, true),
            },
            _ => (String::new(), TEXT3, false),
        };
        let inner = Rect::from_min_max(rect.min + vec2(36.0, 0.0), rect.max - vec2(10.0, 0.0));
        let end = text(ui, inner, Align2::RIGHT_CENTER, &end, small(), color);
        let room = inner.with_max_x((end.left() - 10.0).max(inner.left()));
        let drawn = text(ui, room, Align2::LEFT_CENTER, &name, medium(), TEXT);
        let rest = room.with_min_x(drawn.right() + 10.0);
        if rest.width() > 20.0 && !failed {
            text(ui, rest, Align2::LEFT_CENTER, &note, body(), TEXT3);
        }
        response.clicked()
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
