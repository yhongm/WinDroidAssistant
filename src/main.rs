#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod features;
mod icons;
mod keys;
mod layout;
mod mapping;
mod qr;
mod runtime;
mod theme;

use app::WinAdbApp;
use eframe::egui;
use tracing_subscriber::EnvFilter;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::from_default_env()
                .add_directive("WinDroidAssistant=info".parse().expect("directive")),
        )
        .with_target(false)
        .init();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("WinDroidAssistant")
        .with_inner_size([1520.0, 900.0])
        .with_min_inner_size([1120.0, 700.0])
        .with_transparent(true);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        persist_window: std::env::var_os("WINADB_SAVE_WINDOW_SHOT").is_none(),
        ..Default::default()
    };

    eframe::run_native(
        "WinDroidAssistant",
        options,
        Box::new(|creation| Ok(Box::new(WinAdbApp::new(creation)))),
    )
}

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/app-icon-256.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}
