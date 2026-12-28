//! The window's contents, and what happens between frames.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use eframe::egui::{Context, Event, Id, Key, KeyboardShortcut, Modifiers, Rect, Ui, pos2, vec2};
use suzu_core::export;

use crate::backend::{Backend, DeviceEq, EqApoBackend, Status};
use crate::dialogs::{Dialog, Import};
use crate::graph::{GraphState, graph};
use crate::model::Model;
use crate::store::{Profile, Store, read_limited};
use crate::table;
use crate::theme::*;
use crate::widgets::region;

/// At most 20 writes a second while dragging.
const WRITE_INTERVAL: f64 = 0.05;
/// Scrolling and arrow keys count as one step until they pause this long.
const STEP_PAUSE: f64 = 0.4;
const TOAST_SECONDS: f64 = 10.0;

pub const FOOTER: f32 = 40.0;
pub const NOTICE: f32 = 44.0;

const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::S);
const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::O);
const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::Z);
const REDO: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::CTRL.plus(Modifiers::SHIFT), Key::Z);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Eq,
    Settings,
}

pub struct Toast {
    pub text: String,
    pub error: bool,
    /// Set when the message offers to bring a profile back.
    pub deleted: Option<Profile>,
    pub until: f64,
}

/// Results from file dialogs, which run on their own thread.
enum FileEvent {
    Chosen(PathBuf),
    Failed(String),
}

pub struct App {
    pub model: Model,
    pub backend: EqApoBackend,
    pub status: Status,
    pub page: Page,
    pub selected: Option<usize>,
    pub dialog: Option<Dialog>,
    pub toast: Option<Toast>,
    graph: GraphState,
    /// Scroll the table to the selected band.
    reveal: bool,
    /// When the last wheel or arrow step happened.
    stepped_at: Option<f64>,
    sent: Option<Vec<DeviceEq>>,
    sent_at: f64,
    failed_writes: u32,
    saved_state: Option<crate::store::State>,
    files: (Sender<FileEvent>, Receiver<FileEvent>),
    /// The window, for file dialogs to sit on.
    parent: Option<rfd::FileDialog>,
    started: bool,
}

impl App {
    pub fn new(store: Store, backend: EqApoBackend) -> Self {
        let (model, unreadable) = Model::load(store);
        let mut app = Self {
            model,
            status: backend.status(),
            backend,
            page: Page::Eq,
            selected: None,
            dialog: None,
            toast: None,
            graph: GraphState::default(),
            reveal: false,
            stepped_at: None,
            sent: None,
            sent_at: f64::NEG_INFINITY,
            failed_writes: 0,
            saved_state: None,
            files: channel(),
            parent: None,
            started: false,
        };
        if !unreadable.is_empty() {
            app.error(format!(
                "Couldn't read {}. Left as it is.",
                unreadable.join(", ")
            ));
        }
        app
    }

    /// Asks Windows and Equalizer APO how things are now.
    pub fn refresh(&mut self) {
        match suzu_setup::output_devices() {
            Ok(devices) => self.model.set_devices(devices),
            Err(error) => self.error(format!("Couldn't list the outputs: {error}")),
        }
        self.backend = EqApoBackend::find();
        self.status = self.backend.status();
    }

    pub fn error(&mut self, text: String) {
        self.toast = Some(Toast {
            text,
            error: true,
            deleted: None,
            until: f64::INFINITY,
        });
    }

    pub fn check(&mut self, what: &str, result: std::io::Result<()>) {
        if let Err(error) = result {
            self.error(format!("{what}: {error}"));
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if !self.started {
            self.started = true;
            apply(&ctx);
            // Fonts only arrive with the next frame.
            ctx.request_repaint();
            return;
        }
        self.receive(&ctx);
        self.keys(&ctx);

        let full = ui.max_rect();
        let side = Rect::from_min_size(full.min, vec2(SIDEBAR, full.height()));
        let main = Rect::from_min_max(pos2(side.right(), full.top()), full.max);
        ui.painter().rect_filled(full, 0, BG);
        region(ui, main, "main", |ui| self.main(ui, main));
        region(ui, side, "sidebar", |ui| self.sidebar(ui, side));
        self.toast(ui, main);
        self.window_edges(ui, full);
        self.dialogs(&ctx);
        self.finish(&ctx);
    }

    fn main(&mut self, ui: &mut Ui, area: Rect) {
        let title = Rect::from_min_size(area.min, vec2(area.width(), TITLE_BAR));
        self.title_bar(ui, title);
        let mut rest = Rect::from_min_max(title.left_bottom(), area.max);
        if self.page == Page::Settings {
            self.settings(ui, rest);
            return;
        }
        if self.has_notice() {
            let bar = Rect::from_min_size(rest.min, vec2(rest.width(), NOTICE));
            self.notice(ui, bar);
            rest.min.y = bar.bottom();
        }
        let foot = Rect::from_min_max(pos2(rest.left(), rest.bottom() - FOOTER), rest.max);
        rest.max.y = foot.top();

        let height = (rest.height() * 0.54).clamp(150.0, 480.0).round();
        let plot = Rect::from_min_size(rest.min, vec2(rest.width(), height));
        let head = Rect::from_min_size(plot.left_bottom(), vec2(rest.width(), TABLE_HEADER));
        let body = Rect::from_min_max(head.left_bottom(), rest.max);

        let rate = self.model.sample_rate();
        let editable = self.model.can_edit();
        let mut eq = self.model.shown().clone();
        let before = self.selected;
        self.selected = self.selected.filter(|&i| i < eq.bands.len());

        graph(
            ui,
            plot,
            &mut self.graph,
            &mut eq,
            &mut self.selected,
            editable,
            rate,
        );
        let from_graph = self.selected != before;
        ui.painter()
            .hline(plot.x_range(), plot.bottom() - 0.5, line(BORDER));
        if self.model.active().is_none() {
            region(ui, body.union(head), "flat", |ui| {
                self.flat_message(ui, body.union(head))
            });
        } else {
            table::header(ui, head);
            let selected = &mut self.selected;
            let reveal = std::mem::take(&mut self.reveal);
            let count = eq.bands.len();
            region(ui, body, "table", |ui| {
                table::rows(ui, body, &mut eq, selected, editable, reveal);
            });
            self.reveal = from_graph || eq.bands.len() > count;
            if self.reveal {
                ui.ctx().request_repaint();
            }
        }
        region(ui, foot, "footer", |ui| {
            self.footer(ui, foot, &mut eq, editable)
        });
        self.model.set_current(eq);
    }

    fn receive(&mut self, ctx: &Context) {
        while let Ok(event) = self.files.1.try_recv() {
            match event {
                FileEvent::Chosen(path) => match read_limited(&path) {
                    Ok(text) => {
                        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
                        self.start_import(&text, stem.as_deref());
                    }
                    Err(error) => self.error(format!("Couldn't open the file: {error}")),
                },
                FileEvent::Failed(text) => self.error(text),
            }
        }
        let (focused, pasted) = ctx.input(|input| {
            let focused = input.events.contains(&Event::WindowFocused(true));
            let pasted = input.events.iter().find_map(|event| match event {
                Event::Paste(text) => Some(text.clone()),
                _ => None,
            });
            (focused, pasted)
        });
        if focused {
            self.refresh();
        }
        if let Some(text) = pasted
            && self.dialog.is_none()
            && !ctx.text_edit_focused()
        {
            // The dialog's text box takes the focus now, and must not get it too.
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Paste(_))));
            self.start_import(&text, None);
        }
    }

    pub fn start_import(&mut self, text: &str, stem: Option<&str>) {
        let iem = self.model.active().map_or("", |p| &p.iem);
        self.dialog = Some(Dialog::Import(Import::new(
            suzu_core::import(text),
            stem,
            iem,
        )));
    }

    fn keys(&mut self, ctx: &Context) {
        if self.dialog.is_some() {
            return;
        }
        let typing = ctx.text_edit_focused();
        let pressed = |shortcut| ctx.input_mut(|i| i.consume_shortcut(shortcut));
        if pressed(&SAVE) {
            self.save();
        }
        if pressed(&OPEN) {
            self.open_file(ctx);
        }
        if typing {
            return;
        }
        // Redo first: undo would also match with Shift held.
        if pressed(&REDO) {
            self.model.redo();
            self.save_draft();
        } else if pressed(&UNDO) {
            self.model.undo();
            self.save_draft();
        }
        if self.page == Page::Eq
            && self.model.can_edit()
            && let Some(index) = self.selected
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete))
        {
            let mut eq = self.model.current().clone();
            table::remove_band(&mut eq, &mut self.selected, index);
            self.model.set_current(eq);
        }
    }

    pub fn save(&mut self) {
        let result = self.model.save();
        self.check("Couldn't save the profile", result);
    }

    fn save_draft(&mut self) {
        let result = self.model.save_active();
        self.check("Couldn't save your changes", result);
    }

    pub fn select_profile(&mut self, id: Option<&str>) {
        self.selected = None;
        self.page = Page::Eq;
        let result = self.model.select_profile(id);
        self.check("Couldn't save your changes", result);
    }

    // Files

    pub fn set_parent(&mut self, frame: &eframe::Frame) {
        if self.parent.is_none() {
            self.parent = Some(rfd::FileDialog::new().set_parent(frame));
        }
    }

    fn file_dialog(&self) -> rfd::FileDialog {
        self.parent.clone().unwrap_or_default()
    }

    pub fn open_file(&self, ctx: &Context) {
        let dialog = self
            .file_dialog()
            .set_title("Import an EQ")
            .add_filter("EQ text", &["txt"])
            .add_filter("All files", &["*"]);
        let (sender, ctx) = (self.files.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Some(path) = dialog.pick_file() {
                let _ = sender.send(FileEvent::Chosen(path));
                ctx.request_repaint();
            }
        });
    }

    pub fn export_file(&self, ctx: &Context, profile: &Profile) {
        let eq = profile.current();
        let preamp = eq.preamp_db(self.model.sample_rate()).unwrap_or(0.0);
        let text = export(&eq.bands, preamp);
        let name: String = format!("{} {}", profile.iem, profile.name)
            .chars()
            .map(|c| {
                if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let dialog = self
            .file_dialog()
            .set_title("Export EQ")
            .add_filter("EQ text", &["txt"])
            .set_file_name(format!("{}.txt", name.trim()));
        let (sender, ctx) = (self.files.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Some(path) = dialog.save_file()
                && let Err(error) = std::fs::write(path, text)
            {
                let _ = sender.send(FileEvent::Failed(format!("Couldn't export: {error}")));
                ctx.request_repaint();
            }
        });
    }

    // After drawing

    fn finish(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.time);
        self.end_gesture(ctx, now);
        self.apply_eq(ctx, now);
        if self.saved_state.as_ref() != Some(&self.model.state) {
            let result = self.model.save_state();
            self.saved_state = Some(self.model.state.clone());
            self.check("Couldn't save the app's settings", result);
        }
        if let Some(toast) = &mut self.toast {
            if !toast.error && toast.until == f64::INFINITY {
                toast.until = now + TOAST_SECONDS;
            }
            if now >= toast.until {
                self.toast = None;
            } else if toast.until.is_finite() {
                ctx.request_repaint_after(Duration::from_secs_f64(toast.until - now));
            }
        }
    }

    /// Makes one undo step out of a whole drag or run of wheel steps.
    fn end_gesture(&mut self, ctx: &Context, now: f64) {
        let (down, arrows) = ctx.input(|i| {
            let arrows = i.key_down(Key::ArrowUp) || i.key_down(Key::ArrowDown);
            (i.pointer.any_down(), arrows)
        });
        if arrows
            || ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, Event::MouseWheel { .. }))
            })
        {
            self.stepped_at = Some(now);
        }
        if down {
            return;
        }
        if let Some(at) = self.stepped_at {
            let left = STEP_PAUSE - (now - at);
            if left > 0.0 {
                ctx.request_repaint_after(Duration::from_secs_f64(left));
                return;
            }
            self.stepped_at = None;
        }
        if self.model.settle() {
            self.save_draft();
        }
    }

    fn apply_eq(&mut self, ctx: &Context, now: f64) {
        let outputs = self.model.outputs();
        if self.sent.as_ref() == Some(&outputs) {
            return;
        }
        let left = WRITE_INTERVAL - (now - self.sent_at);
        if left > 0.0 {
            ctx.request_repaint_after(Duration::from_secs_f64(left));
            return;
        }
        self.sent_at = now;
        match self.backend.apply(&outputs) {
            Ok(()) => {
                self.sent = Some(outputs);
                self.failed_writes = 0;
            }
            // Equalizer APO may be reading the file at this moment.
            Err(_) if self.failed_writes < 10 => {
                self.failed_writes += 1;
                ctx.request_repaint_after(Duration::from_secs_f64(WRITE_INTERVAL));
            }
            Err(error) => {
                self.sent = Some(outputs);
                self.failed_writes = 0;
                self.error(format!("Couldn't update the EQ: {error}"));
            }
        }
    }

    /// Writes whatever is still waiting. The EQ keeps playing after this.
    pub fn close(&mut self) {
        self.model.settle();
        let _ = self.model.save_active();
        let _ = self.model.save_state();
        let outputs = self.model.outputs();
        if self.sent.as_ref() != Some(&outputs) {
            let _ = self.backend.apply(&outputs);
        }
    }

    pub fn id(name: &str) -> Id {
        Id::unique("suzu").with(name)
    }
}
