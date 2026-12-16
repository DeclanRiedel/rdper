#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod appearance;
mod auth_network;
mod clipboard;
mod commands;
mod config;
mod contacts;
mod credentials;
mod cursor;
mod diagnostics;
mod display_channel;
mod framebuffer;
#[cfg(test)]
mod fuzzing;
mod hardening;
mod icons;
mod import;
mod input;
mod reconnect;
mod session;
mod tls;

fn main() -> eframe::Result {
    hardening::apply().map_err(|error| eframe::Error::AppCreation(error.into()))?;
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("rdper")
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([720.0, 480.0])
            .with_app_id("io.github.rdper"),
        ..Default::default()
    };
    eframe::run_native(
        "rdper",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
