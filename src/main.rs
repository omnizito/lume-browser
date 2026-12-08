#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod address;
#[cfg(windows)]
mod blocking;
#[cfg(windows)]
mod browser;
mod icon_paths;
mod import_data;
mod preferences;
mod search;
mod shortcuts;
#[cfg(windows)]
mod ui;
#[cfg(target_os = "linux")]
#[path = "linux_ui.rs"]
mod ui;

fn main() {
    if let Err(error) = ui::run() {
        ui::show_error(&format!("{error:#}"));
        std::process::exit(1);
    }
}
