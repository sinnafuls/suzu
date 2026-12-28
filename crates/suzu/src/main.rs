//! Suzu's window.
#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod dialogs;
mod graph;
mod icons;
mod live;
mod model;
mod number;
mod settings;
mod sidebar;
mod store;
mod table;
#[cfg(test)]
mod testing;
mod theme;
#[cfg(test)]
mod ui_tests;
mod widgets;
mod window;

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use eframe::egui;

fn main() -> eframe::Result {
    let store = store();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Suzu")
            .with_decorations(false)
            .with_inner_size([920.0, 600.0])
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
            let mut app = app::App::new(store.clone());
            watch(&store, &cc.egui_ctx, &app);
            app.refresh();
            Ok(Box::new(Window(app)))
        }),
    )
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

/// Draws once more when the tray has changed something.
fn watch(store: &store::Store, ctx: &egui::Context, app: &app::App) {
    let (changed, ctx) = (app.changed_outside.clone(), ctx.clone());
    let _ = std::fs::create_dir_all(store.root());
    // Without it only live updates from the tray are missing.
    let _ = suzu_setup::process::watch(store.root(), move || {
        changed.store(true, Ordering::Relaxed);
        ctx.request_repaint();
    });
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
