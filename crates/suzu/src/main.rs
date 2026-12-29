//! Suzu's window.
#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod dialogs;
mod engine;
mod find;
mod graph;
mod icons;
mod live;
mod model;
mod number;
mod settings;
mod setup;
mod sidebar;
mod store;
mod table;
#[cfg(test)]
mod testing;
mod theme;
mod tile;
mod tray;
#[cfg(test)]
mod ui_tests;
mod widgets;
mod window;

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use eframe::egui;
use suzu_setup::process::{Instance, show_window};

const WINDOW_TITLE: &str = "Suzu";
/// `packaging/suzu.iss` looks for this name.
const RUNNING: &str = "Suzu-running";
/// The name winit gives its windows.
const WINDOW_CLASS: &str = "Window Class";

fn main() -> eframe::Result {
    // Without it the installer only cannot ask to close Suzu first.
    let _running = Instance::mark(RUNNING);
    let store = store();
    if std::env::args_os().any(|argument| argument == "--tray") {
        tray::run(&store);
        return Ok(());
    }
    let Some(_only) = only_window(&store) else {
        return Ok(());
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_icon(window_icon())
            .with_decorations(false)
            .with_inner_size([1180.0, 720.0])
            .with_min_inner_size([720.0, 480.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "suzu",
        options,
        Box::new(|cc| {
            #[cfg(feature = "dev-tools")]
            if let Some(zoom) = std::env::var("SUZU_ZOOM").ok().and_then(|z| z.parse().ok()) {
                cc.egui_ctx.set_zoom_factor(zoom);
            }
            theme::apply(&cc.egui_ctx);
            let mut app = app::App::new(store.clone(), suzu_autoeq::Client::new(cache()));
            app.link = suzu_setup::install::link;
            app.run_setup = setup::run;
            app.autostart = tray::AUTOSTART;
            watch(&store, &cc.egui_ctx, &app);
            app.refresh();
            #[cfg(feature = "dev-tools")]
            if let Ok(search) = std::env::var("SUZU_FIND") {
                app.open_finder(&cc.egui_ctx);
                app.finder.search = search;
            }
            #[cfg(feature = "dev-tools")]
            if let Ok(show) = std::env::var("SUZU_SETTINGS") {
                app.page = app::Page::Settings;
                app.dialog = match show.as_str() {
                    "install" => Some(dialogs::Dialog::Setup(setup::Job::Install)),
                    "repair" => Some(dialogs::Dialog::Setup(setup::Job::Repair)),
                    "uninstall" => Some(dialogs::Dialog::Setup(setup::Job::Uninstall)),
                    _ => None,
                };
            }
            app.start_tray = tray::start;
            if app.model.state.show_tray {
                tray::start(&store);
            }
            Ok(Box::new(Window(app)))
        }),
    )
}

/// For the taskbar and Alt+Tab.
fn window_icon() -> egui::IconData {
    let size = 64;
    egui::IconData {
        rgba: tile::draw_app_icon(size),
        width: size,
        height: size,
    }
}

/// Two windows would undo each other's edits. Brings the open one forward and
/// returns `None` if there is one.
fn only_window(store: &store::Store) -> Option<Option<Instance>> {
    let name = store.shared_name("window");
    // One that is just closing or opening has nothing to show for a moment.
    for _ in 0..30 {
        match Instance::claim(&name) {
            Ok(Some(only)) => return Some(Some(only)),
            Ok(None) if show_window(WINDOW_CLASS, WINDOW_TITLE) => return None,
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            // Better a second window than none at all.
            Err(_) => return Some(None),
        }
    }
    None
}

/// The user's files, and the one for the audio engine.
fn store() -> store::Store {
    // Without these variables, keep to the folder the app was started in.
    let folder = |name| std::env::var_os(name).map_or_else(PathBuf::new, PathBuf::from);
    store::Store::new(
        folder("APPDATA").join("Suzu"),
        folder("ProgramData").join("Suzu").join("active.toml"),
    )
}

/// Where downloads are kept. Safe to delete at any time.
fn cache() -> PathBuf {
    let folder = std::env::var_os("LOCALAPPDATA").map_or_else(PathBuf::new, PathBuf::from);
    folder.join("Suzu").join("autoeq")
}

/// Draws once more when the tray or the engine has changed something.
fn watch(store: &store::Store, ctx: &egui::Context, app: &app::App) {
    let engine = store.live_dir();
    for (folder, changed) in [
        (store.root(), &app.changed_outside),
        (engine.as_path(), &app.engine_changed),
    ] {
        let (changed, ctx) = (changed.clone(), ctx.clone());
        let _ = std::fs::create_dir_all(folder);
        // Without it only live updates are missing.
        let _ = suzu_setup::process::watch(folder, move || {
            changed.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }
}

struct Window(app::App);

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.0.set_parent(frame);
        self.0.show(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.0.close();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }
}
