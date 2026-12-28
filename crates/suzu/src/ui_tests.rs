//! Drives the whole window with real input events, without opening one.
//! Controls are found by their accessibility names.

use std::collections::HashMap;
use std::fs;
use std::time::Duration;

use eframe::egui::{
    Context, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2,
    RawInput, Rect, Shape, TouchPhase, Vec2, ViewportId, accesskit, pos2, vec2,
};
use suzu_core::{BandKind, Eq, Preamp};

use crate::app::{App, Page};
use crate::backend::EqApoBackend;
use crate::dialogs::Dialog;
use crate::model::Side;
use crate::store::Store;
use crate::testing::{TempDir, bands, device, preset, preset_text};

struct Window {
    app: App,
    ctx: Context,
    size: Vec2,
    time: f64,
    controls: HashMap<String, Rect>,
    /// How long until the window wants to draw again.
    repaint: Duration,
    modifiers: Modifiers,
    sent_modifiers: Modifiers,
    mouse: Pos2,
    config: std::path::PathBuf,
    dir: TempDir,
}

impl Window {
    fn new() -> Self {
        Self::open(TempDir::new(), "Include: suzu.txt\r\n")
    }

    fn open(dir: TempDir, config_txt: &str) -> Self {
        let config = dir.path().join("eqapo");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("config.txt"), config_txt).unwrap();
        let store = Store::new(dir.path().join("Suzu"));
        let mut app = App::new(store, EqApoBackend::new(Some(config.clone())));
        app.model.set_devices(vec![device("{0}.{dac}", true)]);
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut window = Self {
            app,
            ctx,
            size: vec2(920.0, 600.0),
            time: 0.0,
            controls: HashMap::new(),
            repaint: Duration::ZERO,
            modifiers: Modifiers::NONE,
            sent_modifiers: Modifiers::NONE,
            mouse: Pos2::ZERO,
            config,
            dir,
        };
        window.settle();
        window
    }

    /// Closes the window and opens it again on the same files.
    fn restart(mut self) -> Self {
        self.app.close();
        Self::open(self.dir, "Include: suzu.txt\r\n")
    }

    fn with(eq: Eq) -> Self {
        let mut window = Self::new();
        window.app.model.create("IEM", "One", eq).unwrap();
        window.settle();
        window
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.frame_after(1.0 / 60.0, events);
    }

    fn frame_after(&mut self, seconds: f64, events: Vec<Event>) {
        self.time += seconds;
        let mut all = events;
        // Only when they change: any event at all makes egui draw once more.
        if self.sent_modifiers != self.modifiers {
            self.sent_modifiers = self.modifiers;
            all.insert(0, Event::ModifiersChanged(self.modifiers));
        }
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            focused: true,
            events: all,
            ..RawInput::default()
        };
        let app = &mut self.app;
        let mut output = self.ctx.run_ui(input, |ui| app.show(ui));
        // There is no screen to put them on.
        output.textures_delta.clear();
        for clipped in &output.shapes {
            if let Shape::Text(text) = &clipped.shape {
                let text = text.galley.text();
                assert!(!text.contains(" use of "), "egui warns: {text}");
            }
        }
        self.repaint = output.viewport_output[&ViewportId::ROOT].repaint_delay;
        if let Some(update) = output.platform_output.accesskit_update {
            self.controls = update
                .nodes
                .iter()
                .filter_map(|(_, node)| control(node))
                .collect();
        }
    }

    /// Lets everything that is waiting finish.
    fn settle(&mut self) {
        for _ in 0..40 {
            self.frame_after(0.05, vec![]);
        }
    }

    fn at(&self, name: &str) -> Pos2 {
        let mut names: Vec<_> = self.controls.keys().collect();
        names.sort();
        let rect = self.controls.get(name);
        rect.unwrap_or_else(|| panic!("no {name:?} in {names:?}"))
            .center()
    }

    fn has(&self, name: &str) -> bool {
        self.controls.contains_key(name)
    }

    fn move_to(&mut self, at: Pos2) {
        self.mouse = at;
        self.frame(vec![Event::PointerMoved(at)]);
    }

    fn button(&mut self, button: PointerButton, pressed: bool) {
        let (pos, modifiers) = (self.mouse, self.modifiers);
        self.frame(vec![Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        }]);
    }

    fn click_at(&mut self, at: Pos2) {
        self.move_to(at);
        self.button(PointerButton::Primary, true);
        self.button(PointerButton::Primary, false);
        self.frame(vec![]);
        self.frame(vec![]);
    }

    /// A single click, far enough from others not to become a double click.
    fn click(&mut self, name: &str) {
        self.frame_after(1.0, vec![]);
        self.click_at(self.at(name));
    }

    fn drag(&mut self, from: Pos2, by: Vec2, steps: usize) {
        self.move_to(from);
        self.button(PointerButton::Primary, true);
        for i in 1..=steps {
            self.move_to(from + by * i as f32 / steps as f32);
        }
        self.button(PointerButton::Primary, false);
        self.frame(vec![]);
    }

    fn wheel(&mut self, at: Pos2, notches: f32) {
        self.move_to(at);
        self.frame(vec![Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, notches),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Wheel,
            modifiers: self.modifiers,
        }]);
    }

    fn key(&mut self, modifiers: Modifiers, key: Key) {
        self.modifiers = modifiers;
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
        self.modifiers = Modifiers::NONE;
        self.frame(vec![]);
    }

    fn write(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
        self.frame(vec![]);
    }

    fn eq(&self) -> &Eq {
        self.app.model.current()
    }

    fn played(&self) -> String {
        fs::read_to_string(self.config.join("suzu.txt")).unwrap()
    }

    /// Where a value sits on the graph, with the ±12 dB scale.
    fn graph_at(&self, freq: f64, gain: f64) -> Pos2 {
        let area = self.controls["Response graph"];
        let plot = Rect::from_min_max(area.min + vec2(44.0, 14.0), area.max - vec2(16.0, 26.0));
        let x = (freq / 20.0).ln() / 1000f64.ln();
        let y = 0.5 - gain / 24.0;
        plot.min + vec2(plot.width() * x as f32, plot.height() * y as f32)
    }
}

fn control(node: &accesskit::Node) -> Option<(String, Rect)> {
    let bounds = node.bounds()?;
    let min = pos2(bounds.x0 as f32, bounds.y0 as f32);
    let max = pos2(bounds.x1 as f32, bounds.y1 as f32);
    let name = node.label().or(node.value())?;
    Some((name.to_owned(), Rect::from_min_max(min, max)))
}

const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};
const CTRL_SHIFT: Modifiers = Modifiers {
    shift: true,
    ..CTRL
};

#[test]
fn pasting_an_autoeq_preset_makes_it_play() {
    let mut window = Window::new();
    window.frame(vec![Event::Paste(preset_text("kiwi-ears-ke4"))]);
    window.settle();
    assert!(matches!(window.app.dialog, Some(Dialog::Import(_))));
    window.write("Kiwi Ears KE4");
    window.key(Modifiers::NONE, Key::Enter);
    window.settle();
    assert!(window.app.dialog.is_none());
    let profile = window.app.model.active().unwrap();
    assert_eq!(
        (profile.iem.as_str(), profile.name.as_str()),
        ("Kiwi Ears KE4", "Imported")
    );
    assert_eq!(profile.saved, preset("kiwi-ears-ke4"));
    let played = suzu_core::import(&window.played()).into_eq();
    assert_eq!(played, preset("kiwi-ears-ke4"));
}

#[test]
fn dragging_a_point_changes_the_sound_and_is_one_undo_step() {
    let mut window = Window::with(bands(1));
    let from = window.graph_at(100.0, 2.0);
    let to = window.graph_at(1_000.0, 8.0);
    window.drag(from, to - from, 60);
    window.settle();
    let band = window.eq().bands[0];
    // A drag starts after a few pixels, so a shaky click moves nothing. The
    // point stays that far behind instead of jumping to the pointer.
    let point = window.graph_at(band.freq_hz, band.gain_db);
    assert!(point.distance(to) < 8.0, "{band:?}");
    assert_eq!(window.app.selected, Some(0));
    let played = suzu_core::import(&window.played());
    assert_eq!(
        played.bands,
        window.eq().bands,
        "the last value is always written"
    );
    assert!(window.app.model.is_dirty());

    window.key(CTRL, Key::Z);
    assert_eq!(window.eq(), &bands(1));
    window.key(CTRL_SHIFT, Key::Z);
    assert_eq!(window.eq().bands[0], band);
}

#[test]
fn shift_makes_a_drag_finer() {
    let mut window = Window::with(bands(1));
    let from = window.graph_at(100.0, 2.0);
    let by = window.graph_at(100.0, 10.0) - from;
    window.modifiers = Modifiers::SHIFT;
    window.drag(from, by, 80);
    assert!(
        (window.eq().bands[0].gain_db - 2.8).abs() < 0.11,
        "{:?}",
        window.eq().bands[0]
    );
}

#[test]
fn a_drag_writes_at_most_twenty_times_a_second() {
    let mut window = Window::with(bands(1));
    let from = window.graph_at(100.0, 2.0);
    window.move_to(from);
    window.button(PointerButton::Primary, true);
    let (mut writes, mut last, start) = (0, window.played(), window.time);
    for i in 1..=240 {
        window.time += 1.0 / 240.0 - 1.0 / 60.0;
        window.move_to(from + vec2(i as f32, 0.0));
        let now = window.played();
        writes += u32::from(now != last);
        last = now;
    }
    let seconds = window.time - start;
    println!("{writes} writes in {seconds:.2} s");
    assert!(f64::from(writes) <= 20.0 * seconds + 1.0 && writes > 10);
}

#[test]
fn double_click_adds_a_band_or_zeroes_one() {
    let mut window = Window::with(bands(1));
    let empty = window.graph_at(3_000.0, -6.0);
    window.click_at(empty);
    window.click_at(empty);
    assert_eq!(window.eq().bands.len(), 2);
    let added = window.eq().bands[1];
    assert!(
        (added.freq_hz - 3_000.0).abs() < 30.0 && (added.gain_db + 6.0).abs() < 0.15,
        "{added:?}"
    );
    assert_eq!(window.app.selected, Some(1));

    window.frame_after(2.0, vec![]);
    let point = window.graph_at(100.0, 2.0);
    window.click_at(point);
    window.click_at(point);
    assert_eq!(window.eq().bands[0].gain_db, 0.0);
    assert_eq!(window.eq().bands.len(), 2);

    window.key(Modifiers::NONE, Key::Delete);
    assert_eq!(window.eq().bands, [added]);
}

#[test]
fn the_wheel_changes_q_on_the_graph_as_one_step() {
    let mut window = Window::with(bands(1));
    let point = window.graph_at(100.0, 2.0);
    for _ in 0..5 {
        window.wheel(point, 1.0);
    }
    window.settle();
    let q = window.eq().bands[0].q;
    assert!((q - 1.61).abs() < 0.03, "{q}");
    window.key(CTRL, Key::Z);
    assert_eq!(window.eq().bands[0].q, 1.0);
}

#[test]
fn typing_in_the_table() {
    let mut window = Window::with(bands(2));
    window.click("Band 1 frequency");
    window.write("3k");
    // Tab moves on to the gain, ready to type.
    window.key(Modifiers::NONE, Key::Tab);
    window.write("-2.5");
    window.key(Modifiers::NONE, Key::Tab);
    window.write("1.41");
    window.key(Modifiers::NONE, Key::Enter);
    let band = window.eq().bands[0];
    assert_eq!((band.freq_hz, band.gain_db, band.q), (3_000.0, -2.5, 1.41));
    assert_eq!(window.app.selected, Some(0));

    window.click("Band 2 gain");
    assert_eq!(window.app.selected, Some(1));
    window.write("9");
    window.key(Modifiers::NONE, Key::Escape);
    assert_eq!(window.eq().bands[1].gain_db, 2.0, "Escape cancels");
    window.click("Band 2 gain");
    window.write("loud");
    window.key(Modifiers::NONE, Key::Enter);
    assert_eq!(window.eq().bands[1].gain_db, 2.0, "not a number");

    // Delete while typing edits the text, not the list of bands.
    window.click("Band 2 gain");
    window.key(Modifiers::NONE, Key::Delete);
    window.key(Modifiers::NONE, Key::Escape);
    assert_eq!(window.eq().bands.len(), 2);
}

#[test]
fn leaving_a_cell_untouched_keeps_its_exact_value() {
    let mut eq = bands(1);
    eq.bands[0].gain_db = 1.234_567_89;
    let mut window = Window::with(eq.clone());
    window.click("Band 1 gain");
    window.key(Modifiers::NONE, Key::Enter);
    assert_eq!(window.eq(), &eq);
}

#[test]
fn scrubbing_and_scrolling_in_the_table() {
    let mut window = Window::with(bands(1));
    let gain = window.at("Band 1 gain");
    window.drag(gain, vec2(40.0, 0.0), 20);
    let dragged = window.eq().bands[0].gain_db;
    assert!((3.5..=4.6).contains(&dragged), "{dragged}");
    window.settle();
    window.wheel(gain, 1.0);
    assert!((window.eq().bands[0].gain_db - dragged - 0.5).abs() < 1e-9);
    window.settle();
    window.key(CTRL, Key::Z);
    window.key(CTRL, Key::Z);
    assert_eq!(window.eq(), &bands(1));
}

#[test]
fn everything_in_the_table_works_from_the_keyboard() {
    let mut window = Window::with(Eq::default());
    // Tab until the wanted control has the focus.
    let reach = |window: &mut Window, name: &str| {
        for _ in 0..60 {
            window.key(Modifiers::NONE, Key::Tab);
            let focused = window.ctx.memory(|m| m.focused());
            let rect = focused
                .and_then(|id| window.ctx.read_response(id))
                .map(|r| r.rect);
            if rect.is_some() && rect == window.controls.get(name).copied() {
                return;
            }
        }
        panic!("Tab never reached {name}");
    };
    reach(&mut window, "Add band");
    window.key(Modifiers::NONE, Key::Enter);
    assert_eq!(window.eq().bands.len(), 1);
    reach(&mut window, "Band 1 gain");
    window.write("4");
    window.key(Modifiers::NONE, Key::ArrowUp);
    window.key(Modifiers::NONE, Key::Enter);
    assert_eq!(window.eq().bands[0].gain_db, 4.5);
    reach(&mut window, "Band 1");
    window.key(Modifiers::NONE, Key::Space);
    assert!(!window.eq().bands[0].enabled);
    reach(&mut window, "Band 1 type: Peak");
    window.key(Modifiers::NONE, Key::Enter);
    reach(&mut window, "Low shelf");
    window.key(Modifiers::NONE, Key::Enter);
    assert_eq!(window.eq().bands[0].kind, BandKind::LowShelf);
    reach(&mut window, "Remove band 1");
    window.key(Modifiers::NONE, Key::Enter);
    assert!(window.eq().bands.is_empty());
}

#[test]
fn switching_profiles_keeps_drafts_and_changes_the_sound() {
    let mut window = Window::new();
    for (iem, preset_name) in [("KE4", "kiwi-ears-ke4"), ("Waner", "tangzu-waner-2")] {
        window
            .app
            .model
            .create(iem, &format!("{iem} EQ"), preset(preset_name))
            .unwrap();
    }
    window.settle();
    window.click("Band 1 gain");
    window.write("1");
    window.key(Modifiers::NONE, Key::Enter);
    assert!(window.has("Waner EQ *"));
    window.click("KE4 EQ");
    window.settle();
    assert!(window.app.dialog.is_none(), "switching never asks");
    assert_eq!(
        suzu_core::import(&window.played()).bands,
        preset("kiwi-ears-ke4").bands
    );
    assert!(window.has("Waner EQ *"), "still marked");

    let mut window = window.restart();
    assert_eq!(window.app.model.active().unwrap().name, "KE4 EQ");
    window.click("Waner EQ *");
    window.settle();
    assert_eq!(window.eq().bands[0].gain_db, 1.0);
    assert_eq!(suzu_core::import(&window.played()).bands[0].gain_db, 1.0);
    window.key(CTRL, Key::S);
    assert!(window.has("Waner EQ") && !window.app.model.is_dirty());
    window.click("Flat");
    window.settle();
    assert!(suzu_core::import(&window.played()).bands.is_empty());
}

#[test]
fn comparing_and_turning_the_eq_off() {
    let mut window = Window::with(bands(1));
    window.click("Band 1 gain");
    window.write("6");
    window.key(Modifiers::NONE, Key::Enter);
    window.click("The saved profile, at the same level");
    window.settle();
    assert_eq!(window.app.model.side(), Side::B);
    let b = suzu_core::import(&window.played());
    assert_eq!((b.bands[0].gain_db, b.preamp_db), (2.0, Some(-6.0)));
    window.click("Your changes");
    window.settle();
    let a = suzu_core::import(&window.played());
    assert_eq!((a.bands[0].gain_db, a.preamp_db), (6.0, Some(-6.0)));
    window.click("EQ");
    window.settle();
    let off = suzu_core::import(&window.played());
    assert_eq!((off.bands.len(), off.preamp_db), (0, Some(0.0)));
}

#[test]
fn auto_preamp_can_be_turned_off_and_on() {
    let mut window = Window::with(bands(1));
    window.click("Auto preamp");
    assert_eq!(
        window.eq().preamp,
        Preamp::Manual(-2.0),
        "it stays at the same level"
    );
    window.click("Preamp");
    window.write("-1");
    window.key(Modifiers::NONE, Key::Enter);
    assert_eq!(window.eq().preamp, Preamp::Manual(-1.0));
    window.click("Auto preamp");
    assert_eq!(window.eq().preamp, Preamp::Auto);
}

#[test]
fn deleting_from_the_menu_can_be_undone() {
    let mut window = Window::with(bands(3));
    let row = window.at("One");
    window.move_to(row);
    window.button(PointerButton::Secondary, true);
    window.button(PointerButton::Secondary, false);
    window.frame(vec![]);
    assert_eq!(window.controls["Delete"].width(), 150.0);
    window.click("Delete");
    assert!(window.app.model.profiles.is_empty() && !window.has("One"));
    window.click("Undo");
    window.settle();
    assert_eq!(window.eq(), &bands(3));
}

#[test]
fn config_txt_changes_only_after_the_user_agrees() {
    let original = "Preamp: -6 dB\r\n";
    let mut window = Window::open(TempDir::new(), original);
    let config = window.config.join("config.txt");
    window.click("Set up");
    window.click("Cancel");
    window.settle();
    assert_eq!(fs::read_to_string(&config).unwrap(), original);
    window.click("Set up");
    window.click("Add the line");
    window.settle();
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        format!("{original}Include: suzu.txt\r\n")
    );
    assert!(window.config.join("config.suzu-backup.txt").exists());
    assert!(!window.has("Set up"));
}

#[test]
fn skipped_lines_are_shown_and_junk_cannot_be_imported() {
    let mut window = Window::new();
    let text = "Preamp: -3 dB\nChannel: L\nFilter 1: ON PK Fc 100 Hz Gain 1 dB Q 1\n";
    window.frame(vec![Event::Paste(text.into())]);
    window.settle();
    assert!(window.has("1 line was skipped:"));
    assert!(
        window
            .controls
            .keys()
            .any(|k| k.contains("Line 2: not a preamp or filter line"))
    );
    window.key(Modifiers::NONE, Key::Escape);
    assert!(window.app.dialog.is_none() && window.app.model.profiles.is_empty());

    window.frame(vec![Event::Paste("hello".into())]);
    window.settle();
    assert!(window.has("No EQ was found in this text."));
    window.key(Modifiers::NONE, Key::Enter);
    assert!(window.app.model.profiles.is_empty());
}

#[test]
fn an_idle_window_never_asks_to_repaint() {
    for eq in [Eq::default(), preset("kiwi-ears-ke4")] {
        let mut window = Window::with(eq);
        for page in [Page::Eq, Page::Settings] {
            window.app.page = page;
            window.settle();
            assert_eq!(
                window.repaint,
                Duration::MAX,
                "{:?}",
                window.ctx.repaint_causes()
            );
        }
        window.app.page = Page::Eq;
        window.settle();
        // Resting on the graph, and with a cell open for typing.
        window.move_to(window.at("Response graph"));
        window.settle();
        assert_eq!(window.repaint, Duration::MAX);
        if window.has("Band 1 gain") {
            window.click("Band 1 gain");
            window.settle();
            assert_eq!(window.repaint, Duration::MAX);
        }
    }
}

#[test]
fn nothing_leaves_the_window_at_its_smallest() {
    let mut window = Window::with(preset("tangzu-waner-2"));
    window
        .app
        .model
        .rename(
            &window.app.model.active().unwrap().id.clone(),
            "A very long earphone name that cannot possibly fit",
            "And an equally long profile name to go with it",
        )
        .unwrap();
    for size in [vec2(720.0, 480.0), vec2(920.0, 600.0), vec2(2560.0, 1440.0)] {
        window.size = size;
        for page in [Page::Eq, Page::Settings] {
            window.app.page = page;
            window.settle();
            let bounds = Rect::from_min_size(Pos2::ZERO, size).expand(1.0);
            for (name, rect) in &window.controls {
                assert!(
                    (bounds.left()..=bounds.right()).contains(&rect.left())
                        && rect.right() <= bounds.right(),
                    "{name} at {rect:?} in {size:?}"
                );
            }
            if page == Page::Eq {
                let order = [
                    "Your changes",
                    "Import",
                    "Save",
                    "Minimize",
                    "Maximize",
                    "Close",
                ];
                for pair in order.windows(2) {
                    let (a, b) = (window.controls[pair[0]], window.controls[pair[1]]);
                    assert!(a.right() <= b.left() + 0.5, "{pair:?} overlap at {size:?}");
                }
            }
        }
    }
}

#[test]
fn tab_only_stops_at_controls_that_show_it() {
    let mut window = Window::with(bands(2));
    let mut stops = Vec::new();
    for _ in 0..60 {
        window.key(Modifiers::NONE, Key::Tab);
        let Some(id) = window.ctx.memory(|m| m.focused()) else {
            continue;
        };
        let rect = window.ctx.read_response(id).unwrap().rect;
        let name = window.controls.iter().find(|(_, r)| **r == rect);
        let name = name
            .unwrap_or_else(|| panic!("stopped at nothing, {rect:?}"))
            .0;
        assert!(name != "Response graph");
        stops.push(name.clone());
    }
    for name in [
        "Import",
        "Band 2 Q",
        "Add band",
        "Auto preamp",
        "One",
        "EQ",
        "Settings",
    ] {
        assert!(
            stops.iter().any(|s| s == name),
            "never at {name}: {stops:?}"
        );
    }
    println!("{stops:?}");
}
