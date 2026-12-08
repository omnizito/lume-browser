#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    #[cfg(all(windows, feature = "embedded-chromium"))]
    {
        eprintln!("Run Lume with the Chromium bootstrap executable bundled with it.");
        std::process::exit(1);
    }
    #[cfg(not(all(windows, feature = "embedded-chromium")))]
    std::process::exit(lume::run());
}
