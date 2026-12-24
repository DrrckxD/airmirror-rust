#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! AirMirror: mirroring iPhone ke Windows lewat AirPlay (UxPlay), kontrol iPhone lewat ESP32,
//! dan pindah data iPhone <-> PC lewat Wi-Fi.

mod app;
mod config;
mod fake_wda;
mod glass;
mod mirror;
mod phone;
mod screen;
mod transfer;
#[cfg(debug_assertions)]
mod uitest;
mod usb;
mod wda;
mod win;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("AirMirror")
            .with_inner_size([470.0, 800.0])
            .with_min_inner_size([400.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native("AirMirror", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
