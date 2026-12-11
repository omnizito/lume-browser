mod address;
mod address_suggestions;
#[cfg(any(windows, feature = "embedded-chromium"))]
mod blocking;
#[cfg(all(windows, not(feature = "embedded-chromium")))]
mod browser;
#[cfg(feature = "embedded-chromium")]
mod chromium;
#[cfg(all(target_os = "linux", feature = "embedded-chromium"))]
mod chromium_linux;
#[cfg(all(windows, feature = "embedded-chromium"))]
mod chromium_windows;
mod customize;
mod history;
mod icon_paths;
mod import_data;
#[cfg(feature = "embedded-chromium")]
mod memory;
#[cfg_attr(not(feature = "embedded-chromium"), allow(dead_code))]
mod page_scripts;
#[cfg_attr(not(feature = "embedded-chromium"), allow(dead_code))]
mod passwords;
mod preferences;
mod search;
mod shortcuts;
mod site_icons;
#[cfg_attr(not(feature = "embedded-chromium"), allow(dead_code))]
mod site_permissions;
#[cfg_attr(not(feature = "embedded-chromium"), allow(dead_code))]
mod site_settings;
mod sync;
#[cfg(windows)]
mod ui;
#[cfg(target_os = "linux")]
#[path = "linux_ui.rs"]
mod ui;
#[cfg_attr(not(feature = "embedded-chromium"), allow(dead_code))]
mod updates;
mod workspaces;

pub fn run() -> i32 {
    match ui::run() {
        Ok(()) => 0,
        Err(error) => {
            ui::show_error(&format!("{error:#}"));
            1
        }
    }
}

#[cfg(all(windows, feature = "embedded-chromium"))]
#[unsafe(no_mangle)]
unsafe extern "C" fn RunWinMain(
    instance: cef::sys::HINSTANCE,
    _command_line: *const u16,
    _show: i32,
    sandbox: *mut u8,
    _version: *const std::ffi::c_void,
) -> i32 {
    let args = cef::MainArgs { instance };
    if let Some(code) = chromium::Runtime::execute_child(&args, sandbox) {
        return code;
    }
    let result = (|| -> anyhow::Result<i32> {
        let private = std::env::args_os().any(|arg| arg == "--private");
        let temporary = private.then(tempfile::tempdir).transpose()?;
        let profile = match &temporary {
            Some(directory) => directory.path().to_owned(),
            None => {
                let data = std::env::var_os("LOCALAPPDATA")
                    .ok_or_else(|| anyhow::anyhow!("The LocalAppData folder is unavailable"))?;
                std::path::PathBuf::from(data)
                    .join("LumeBrowser")
                    .join("ChromiumProfile")
            }
        };
        let Some(_runtime) = chromium::Runtime::start(&args, sandbox, &profile)? else {
            return Ok(0);
        };
        Ok(run())
    })();
    result.unwrap_or_else(|error| {
        ui::show_error(&format!("{error:#}"));
        1
    })
}
