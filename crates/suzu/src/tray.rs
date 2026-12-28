//! `suzu.exe --tray`: the icon by the clock. A process of its own, without
//! egui or a GPU context, that sleeps until something happens.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

use suzu_setup::install::{self, Link};
use suzu_setup::process::{self, Instance, Waker};
use tray_icon::menu::{
    CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem as Predefined, Submenu,
};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use crate::engine::Engine;
use crate::model::Model;
use crate::store::Store;

const OPEN: &str = "open";
const QUIT: &str = "quit";
const EQ: &str = "eq";
const FLAT: &str = "flat";
/// Comes before a profile's ID.
const PROFILE: &str = "profile ";

enum Event {
    Clicked,
    Menu(String),
}

/// Runs until the user quits it or turns it off in Settings.
pub fn run(store: &Store) {
    let Ok(Some(_only)) = Instance::claim(&instance_name(store)) else {
        return;
    };
    let icon_size = process::sharp_icons();
    let waker = Waker::new();
    let changed = Arc::new(AtomicBool::new(false));
    let _ = std::fs::create_dir_all(store.profiles_dir());
    for folder in [store.root().to_owned(), store.profiles_dir()] {
        let changed = changed.clone();
        // Without it the menu is only refreshed by its own actions.
        let _ = process::watch(&folder, move || {
            changed.store(true, Ordering::Relaxed);
            waker.wake();
        });
    }

    let engine_changed = Arc::new(AtomicBool::new(false));
    let folder = store.live_dir();
    let _ = std::fs::create_dir_all(&folder);
    let flag = engine_changed.clone();
    let _ = process::watch(&folder, move || {
        flag.store(true, Ordering::Relaxed);
        waker.wake();
    });

    let (sender, events) = channel();
    let menu_sender = sender.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let _ = menu_sender.send(Event::Menu(event.id.0));
        waker.wake();
    })));
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = sender.send(Event::Clicked);
            waker.wake();
        }
    }));

    let mut view = View::read(store, install::link);
    if !view.show {
        return;
    }
    let Ok(tray) = TrayIconBuilder::new()
        .with_menu_on_left_click(false)
        .with_menu(Box::new(view.menu()))
        .with_icon(view.icon(icon_size))
        .with_tooltip(view.tooltip())
        .build()
    else {
        return;
    };

    process::run_messages(|| {
        for event in events.try_iter() {
            let id = match event {
                Event::Clicked => OPEN.to_owned(),
                Event::Menu(id) => id,
            };
            match id.as_str() {
                QUIT => return false,
                OPEN => open_window(),
                _ => {
                    // If it failed, the menu goes on showing what is in use.
                    let _ = act(store, &id);
                    view.stale = true;
                    changed.store(true, Ordering::Relaxed);
                }
            }
        }
        // Every step of a drag comes by here, so it only looks at the engine.
        if engine_changed.swap(false, Ordering::Relaxed)
            && problem(store, view.output.as_deref(), install::link) != view.problem
        {
            changed.store(true, Ordering::Relaxed);
        }
        if changed.swap(false, Ordering::Relaxed) {
            let new = View::read(store, install::link);
            if !new.show {
                return false;
            }
            if new != view {
                tray.set_menu(Some(Box::new(new.menu())));
                let _ = tray.set_icon(Some(new.icon(icon_size)));
                let _ = tray.set_tooltip(Some(new.tooltip()));
                view = new;
            }
        }
        true
    });
}

pub fn instance_name(store: &Store) -> String {
    store.shared_name("tray")
}

/// Starts the tray unless it runs already.
pub fn start(store: &Store) {
    if !Instance::is_running(&instance_name(store)) {
        launch(&["--tray"]);
    }
}

fn launch(arguments: &[&str]) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut command = std::process::Command::new(&exe);
    command.args(arguments);
    // Do not keep whatever folder we were started from in use.
    if let Some(folder) = exe.parent() {
        command.current_dir(folder);
    }
    let _ = command.spawn();
}

fn open_window() {
    if !process::show_window(crate::WINDOW_CLASS, crate::WINDOW_TITLE) {
        launch(&[]);
    }
}

/// Carries out a menu item that changes the sound.
fn act(store: &Store, id: &str) -> std::io::Result<()> {
    // Always from what is on disk now, which the window may have changed.
    let (mut model, _) = Model::load(store.clone());
    if id == EQ {
        model.state.eq_on = !model.state.eq_on;
    } else if id == FLAT {
        model.switch_to(None);
    } else if let Some(profile) = id.strip_prefix(PROFILE) {
        model.switch_to(Some(profile));
    }
    let mut result = Ok(());
    for _ in 0..3 {
        // Another program, like a virus scanner, may hold a file briefly.
        result = model.sync().map(|_| ());
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    result
}

fn problem(store: &Store, output: Option<&str>, link: fn(&str) -> Link) -> Option<&'static str> {
    Engine::read(store, output, link).problem()
}

/// Everything the icon and its menu show.
#[derive(PartialEq, Debug)]
struct View {
    show: bool,
    eq_on: bool,
    /// "IEM / Profile", or "Flat".
    current: String,
    active: Option<String>,
    device: String,
    output: Option<String>,
    /// Why the EQ is not heard, if it is not.
    problem: Option<&'static str>,
    /// IEM, then its profiles as ID and name.
    groups: Vec<(String, Vec<(String, String)>)>,
    /// Windows ticks what was clicked, whether that is right or not.
    stale: bool,
}

impl View {
    fn read(store: &Store, link: fn(&str) -> Link) -> Self {
        let (model, _) = Model::load(store.clone());
        let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
        for profile in &model.profiles {
            let item = (profile.id.clone(), profile.name.clone());
            match groups.last_mut() {
                Some((iem, items)) if *iem == profile.iem => items.push(item),
                _ => groups.push((profile.iem.clone(), vec![item])),
            }
        }
        let current = match model.active() {
            Some(p) if p.iem.is_empty() => p.name.clone(),
            Some(p) => format!("{} / {}", p.iem, p.name),
            None => "Flat".to_owned(),
        };
        Self {
            show: model.state.show_tray,
            eq_on: model.state.eq_on,
            current,
            active: model.active().map(|p| p.id.clone()),
            device: model.device_name().to_owned(),
            problem: problem(store, model.state.device.as_deref(), link),
            output: model.state.device.clone(),
            groups,
            stale: false,
        }
    }

    fn tooltip(&self) -> String {
        let note = match self.problem {
            _ if !self.eq_on => " (EQ off)".to_owned(),
            Some(problem) => format!("\nEngine: {problem}"),
            None => String::new(),
        };
        // Windows takes 127 UTF-16 units at most.
        let name: String = self.current.chars().take(50).collect();
        format!("{name}{note}")
    }

    fn menu(&self) -> Menu {
        let menu = Menu::new();
        // Adding only fails for menus of another platform's kind.
        let line = || {
            let _ = menu.append(&Predefined::separator());
        };
        let _ = menu.append(&MenuItem::new(plain(&self.current), false, None));
        let _ = menu.append(&CheckMenuItem::with_id(EQ, "EQ on", true, self.eq_on, None));
        line();
        let flat = self.active.is_none();
        let _ = menu.append(&CheckMenuItem::with_id(FLAT, "Flat", true, flat, None));
        for (iem, profiles) in &self.groups {
            let title = if iem.is_empty() { "Other" } else { iem };
            let group = Submenu::new(plain(title), true);
            for (id, name) in profiles {
                let active = self.active.as_ref() == Some(id);
                let id = format!("{PROFILE}{id}");
                let _ = group.append(&CheckMenuItem::with_id(id, plain(name), true, active, None));
            }
            let _ = menu.append(&group);
        }
        line();
        let _ = menu.append(&MenuItem::new(plain(&self.device), false, None));
        line();
        let _ = menu.append(&MenuItem::with_id(OPEN, "Open Suzu", true, None));
        let _ = menu.append(&MenuItem::with_id(QUIT, "Quit tray", true, None));
        menu
    }

    fn icon(&self, size: u32) -> Icon {
        let warn = self.eq_on && self.problem.is_some();
        let pixels = draw_icon(size, self.eq_on, warn);
        Icon::from_rgba(pixels, size, size).expect("the size matches the pixels")
    }
}

/// `&` marks a shortcut letter in Windows menus, and a tab a second column.
fn plain(text: &str) -> String {
    text.replace('&', "&&").replace('\t', " ")
}

/// "Sn" on a black tile, on a grid of 16.
const LETTERS: [&[[f32; 2]]; 3] = [
    &[
        [7.0, 5.2],
        [6.2, 4.3],
        [4.9, 4.0],
        [3.6, 4.4],
        [3.1, 5.6],
        [3.7, 6.9],
        [5.1, 7.7],
        [6.6, 8.6],
        [7.1, 10.0],
        [6.5, 11.4],
        [5.0, 12.0],
        [3.6, 11.6],
        [2.8, 10.6],
    ],
    &[[9.3, 6.6], [9.3, 12.0]],
    &[
        [9.3, 8.4],
        [10.1, 7.0],
        [11.3, 6.6],
        [12.5, 7.1],
        [12.9, 8.3],
        [12.9, 12.0],
    ],
];

fn draw_icon(size: u32, on: bool, warn: bool) -> Vec<u8> {
    let scale = 16.0 / size as f32;
    let letters = if on { 243.0 } else { 120.0 };
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let at = [(x as f32 + 0.5) * scale, (y as f32 + 0.5) * scale];
            // How much of the pixel is covered, from the distance to an edge.
            let cover = |distance: f32| (0.5 - distance / scale).clamp(0.0, 1.0);
            let mut color = [0.0_f32; 3];
            let mut mix = |to: [f32; 3], part: f32| {
                for (c, to) in color.iter_mut().zip(to) {
                    *c += (to - *c) * part;
                }
            };
            let tile = rounded_box(at, 8.0, 3.0);
            // A thin edge, to stand out on a black taskbar.
            mix([62.0, 62.0, 66.0], cover(-tile - 0.8));
            let stroke = LETTERS
                .iter()
                .flat_map(|line| line.windows(2))
                .map(|ends| to_segment(at, ends[0], ends[1]))
                .fold(f32::MAX, f32::min);
            mix([letters; 3], cover(stroke - 0.72));
            if warn {
                let dot = distance(at, [13.0, 3.0]);
                mix([0.0; 3], cover(dot - 3.2));
                mix([245.0, 177.0, 76.0], cover(dot - 2.2));
            }
            pixels.extend(color.map(|c| c.round() as u8));
            pixels.push((cover(tile) * 255.0).round() as u8);
        }
    }
    pixels
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Negative inside a box around the middle of the grid.
fn rounded_box(at: [f32; 2], half: f32, radius: f32) -> f32 {
    let [x, y] = at.map(|v| (v - 8.0).abs() - half + radius);
    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - radius
}

fn to_segment(at: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let along = (at[0] - a[0]) * dx + (at[1] - a[1]) * dy;
    let t = (along / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    distance(at, [a[0] + t * dx, a[1] + t * dy])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live;
    use crate::testing::{TempDir, bands, model_in, store_in};

    #[test]
    fn menu_items_change_the_sound_and_the_view() {
        let dir = TempDir::new();
        let store = store_in(&dir);
        let mut window = model_in(&dir);
        window.create("B & W", "One", bands(1)).unwrap();
        window.create("KE4", "Two", bands(2)).unwrap();
        window.set_current(bands(4));
        window.settle();
        window.save_active().unwrap();
        window.sync().unwrap();

        let view = View::read(&store, |_| Link::Connected);
        assert_eq!(view.tooltip(), "KE4 / Two");
        let broken = View::read(&store, |_| Link::Missing);
        assert_eq!(broken.tooltip(), "KE4 / Two\nEngine: Not installed");
        assert!(broken != view, "the icon gets its mark");
        assert_eq!(view.groups.len(), 2);
        assert_eq!(plain(&view.groups[0].0), "B && W");
        // The menu is real: its texts and ticks can be read back.
        let kinds = view.menu().items();
        let texts: Vec<_> = kinds.iter().filter_map(text_of).collect();
        assert_eq!(
            texts,
            [
                "KE4 / Two",
                "EQ on *",
                "Flat",
                "B && W",
                "KE4",
                "dac",
                "Open Suzu",
                "Quit tray"
            ]
        );
        let ke4 = kinds[5].as_submenu().unwrap().items();
        assert_eq!(text_of(&ke4[0]).unwrap(), "Two *");

        let live = || {
            live::read(&dir.path().join("live/active.toml"))
                .remove(0)
                .bands
        };
        assert_eq!(live(), bands(4).bands, "unsaved changes are heard too");
        let file = store.profiles_dir().join("untouched");
        let written = |dir: &std::path::Path| {
            let mut all: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().metadata().unwrap().modified().unwrap())
                .collect();
            all.sort();
            all
        };
        let before = written(file.parent().unwrap());
        let one = view.groups[0].1[0].0.clone();
        act(&store, &format!("{PROFILE}{one}")).unwrap();
        assert_eq!(live(), bands(1).bands);
        assert_eq!(View::read(&store, |_| Link::Connected).active, Some(one));
        act(&store, FLAT).unwrap();
        assert!(live().is_empty());
        assert_eq!(View::read(&store, |_| Link::Connected).tooltip(), "Flat");
        act(&store, EQ).unwrap();
        assert_eq!(
            View::read(&store, |_| Link::Connected).tooltip(),
            "Flat (EQ off)"
        );
        assert_eq!(
            written(file.parent().unwrap()),
            before,
            "never writes profiles"
        );
    }

    fn text_of(kind: &tray_icon::menu::MenuItemKind) -> Option<String> {
        if let Some(item) = kind.as_check_menuitem() {
            let tick = if item.is_checked() { " *" } else { "" };
            return Some(format!("{}{tick}", item.text()));
        }
        let item = kind.as_menuitem().map(MenuItem::text);
        item.or_else(|| kind.as_submenu().map(Submenu::text))
    }

    #[test]
    fn icons_have_every_size() {
        for size in [16, 20, 24, 32, 48] {
            let on = draw_icon(size, true, true);
            assert_eq!(on.len(), (size * size * 4) as usize);
            assert_ne!(on, draw_icon(size, false, false));
            assert_eq!(on[3], 0, "round corners");
        }
    }
}
