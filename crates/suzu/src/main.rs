//! Suzu's window.
#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backend;
mod dialogs;
mod graph;
mod icons;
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

use eframe::egui;

fn main() -> eframe::Result {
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
            // Without APPDATA, keep to the folder the app was started in.
            let root = std::env::var_os("APPDATA").map_or_else(PathBuf::new, PathBuf::from);
            let store = store::Store::new(root.join("Suzu"));
            let mut app = app::App::new(store, backend::EqApoBackend::find());
            app.refresh();
            Ok(Box::new(Window(app)))
        }),
    )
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
