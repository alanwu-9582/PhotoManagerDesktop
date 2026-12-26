// no console window behind the app in release builds
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod categories;
mod exif;
mod filters;
mod history;
mod imaging;
mod library;
mod models;
mod ops;
mod paths;
mod store;
mod ui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Photo Manager")
            .with_app_id("PhotoManager.Desktop")
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([980.0, 640.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("PhotoManager", options, Box::new(|cc| Ok(Box::new(ui::App::new(cc)))))
}
