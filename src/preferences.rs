use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::{customize::NewTab, search::save_preference};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum BrowserLayout {
    #[default]
    Classic,
    Dynamic,
    Compact,
    Vertical,
}

impl BrowserLayout {
    pub const ALL: [Self; 4] = [Self::Classic, Self::Dynamic, Self::Compact, Self::Vertical];

    pub fn name(self) -> &'static str {
        ["Classic", "Dynamic", "Compact", "Vertical"][self as usize]
    }
}

#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "embedded-chromium"), allow(dead_code))]
pub enum Switch {
    CenterAddress,
    MinimalAddress,
    Progress,
    RoundedFrame,
    Blocking,
    #[cfg(not(feature = "embedded-chromium"))]
    SaveMemory,
    Shortcuts,
    BookmarksBar,
    RestoreSession,
    HttpsOnly,
    ClearOnExit,
    AutoSuspend,
    Passwords,
    CheckUpdates,
    Extensions,
}

#[derive(Clone)]
pub struct Options {
    pub layout: BrowserLayout,
    pub new_tab: NewTab,
    center: bool,
    minimal: bool,
    progress: bool,
    rounded: bool,
    blocking: bool,
    memory: bool,
    bookmarks_bar: bool,
    restore: bool,
    https_only: bool,
    clear_on_exit: bool,
    auto_suspend: bool,
    passwords: bool,
    updates: bool,
    extensions: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            layout: BrowserLayout::Classic,
            new_tab: NewTab::default(),
            center: false,
            minimal: true,
            progress: true,
            rounded: true,
            blocking: true,
            memory: true,
            bookmarks_bar: false,
            restore: false,
            https_only: false,
            clear_on_exit: false,
            auto_suspend: false,
            passwords: true,
            updates: true,
            extensions: false,
        }
    }
}

impl Options {
    pub fn enabled(&self, option: Switch) -> bool {
        match option {
            Switch::CenterAddress => self.center,
            Switch::MinimalAddress => self.minimal,
            Switch::Progress => self.progress,
            Switch::RoundedFrame => self.rounded,
            Switch::Blocking => self.blocking,
            #[cfg(not(feature = "embedded-chromium"))]
            Switch::SaveMemory => self.memory,
            Switch::Shortcuts => false,
            Switch::BookmarksBar => self.bookmarks_bar,
            Switch::RestoreSession => self.restore,
            Switch::HttpsOnly => self.https_only,
            Switch::ClearOnExit => self.clear_on_exit,
            Switch::AutoSuspend => self.auto_suspend,
            Switch::Passwords => self.passwords,
            Switch::CheckUpdates => self.updates,
            Switch::Extensions => self.extensions,
        }
    }

    pub fn toggle(&mut self, option: Switch) {
        let value = match option {
            Switch::CenterAddress => &mut self.center,
            Switch::MinimalAddress => &mut self.minimal,
            Switch::Progress => &mut self.progress,
            Switch::RoundedFrame => &mut self.rounded,
            Switch::Blocking => &mut self.blocking,
            #[cfg(not(feature = "embedded-chromium"))]
            Switch::SaveMemory => &mut self.memory,
            Switch::Shortcuts => return,
            Switch::BookmarksBar => &mut self.bookmarks_bar,
            Switch::RestoreSession => &mut self.restore,
            Switch::HttpsOnly => &mut self.https_only,
            Switch::ClearOnExit => &mut self.clear_on_exit,
            Switch::AutoSuspend => &mut self.auto_suspend,
            Switch::Passwords => &mut self.passwords,
            Switch::CheckUpdates => &mut self.updates,
            Switch::Extensions => &mut self.extensions,
        };
        *value = !*value;
    }
}

pub struct Preferences {
    pub options: Options,
    path: PathBuf,
}

impl Preferences {
    pub fn load(directory: &Path) -> Self {
        let path = directory.join("preferences.json");
        let stored: Value = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let fallback = Options::default();
        let layout = BrowserLayout::ALL
            .get(stored["layout"].as_u64().unwrap_or_default() as usize)
            .copied()
            .unwrap_or_default();
        let read = |key: &str, default| stored[key].as_bool().unwrap_or(default);
        Self {
            options: Options {
                layout,
                new_tab: serde_json::from_value(stored["new_tab"].clone()).unwrap_or_default(),
                center: read("center_address", fallback.center),
                minimal: read("minimal_address", fallback.minimal),
                progress: read("progress", fallback.progress),
                rounded: read("rounded_frame", fallback.rounded),
                blocking: read("blocking", fallback.blocking),
                memory: read("memory_saver", fallback.memory),
                bookmarks_bar: read("bookmarks_bar", fallback.bookmarks_bar),
                restore: read("restore_session", fallback.restore),
                https_only: read("https_only", fallback.https_only),
                clear_on_exit: read("clear_on_exit", fallback.clear_on_exit),
                auto_suspend: read("auto_suspend", fallback.auto_suspend),
                passwords: read("offer_passwords", fallback.passwords),
                updates: read("check_updates", fallback.updates),
                extensions: read("chrome_extensions", fallback.extensions),
            },
            path,
        }
    }

    pub fn save(&mut self, options: Options) -> io::Result<()> {
        let stored = json!({"layout": options.layout as usize, "new_tab": options.new_tab, "center_address": options.center, "minimal_address": options.minimal,
            "progress": options.progress, "rounded_frame": options.rounded, "blocking": options.blocking, "memory_saver": options.memory, "bookmarks_bar": options.bookmarks_bar, "restore_session": options.restore, "https_only": options.https_only, "clear_on_exit": options.clear_on_exit, "auto_suspend": options.auto_suspend, "offer_passwords": options.passwords, "check_updates": options.updates, "chrome_extensions": options.extensions});
        save_preference(&self.path, &serde_json::to_vec(&stored)?)?;
        self.options = options;
        Ok(())
    }

    pub fn wallpaper_path(&self) -> PathBuf {
        self.path.with_file_name("new-tab-wallpaper")
    }
}
