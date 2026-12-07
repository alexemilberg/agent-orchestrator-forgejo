//! `aors-desktop`: the native desktop app (egui) for the Rust port. It starts
//! and supervises its own `aors serve`, and shows projects and chats.
//!
//! Debug builds keep a console for logs; release builds are a windowed app
//! on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod app;
mod backend;
mod chat;
mod composer;
mod highlight;
mod icons;
mod inspector;
mod markdown;
mod model;
mod pages;
mod prefs;
mod protocol;
mod sidebar;
mod theme;
mod widgets;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let explicit_bin = std::env::var("AORS_BIN").ok();
    let explicit_home = std::env::var("AORS_HOME").ok();
    let exe = std::env::current_exe().ok();
    let binary =
        protocol::resolve_daemon_binary(explicit_bin.as_deref(), exe.as_deref(), |p| p.is_file());
    let home_dir = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let home =
        protocol::resolve_daemon_home(explicit_home.as_deref(), &home_dir, !cfg!(debug_assertions));
    let config = backend::Config { binary, home };

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Orchestrator (Rust preview)")
            .with_app_id("aors-desktop")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([720.0, 480.0]),
        // No eframe persistence: it would write to the OS app-data folder.
        // Layout choices live in desktop.json under ~/.ao/rust (prefs.rs).
        persist_window: false,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Orchestrator (Rust preview)",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc, config)))),
    )
}
