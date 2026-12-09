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
pub enum Switch {
    CenterAddress,
    MinimalAddress,
    Progress,
    RoundedFrame,
    Blocking,
    #[cfg(not(feature = "embedded-chromium"))]
    SaveMemory,
    Shortcuts,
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
            },
            path,
        }
    }

    pub fn save(&mut self, options: Options) -> io::Result<()> {
        let stored = json!({"layout": options.layout as usize, "new_tab": options.new_tab, "center_address": options.center, "minimal_address": options.minimal,
            "progress": options.progress, "rounded_frame": options.rounded, "blocking": options.blocking, "memory_saver": options.memory});
        save_preference(&self.path, &serde_json::to_vec(&stored)?)?;
        self.options = options;
        Ok(())
    }

    pub fn wallpaper_path(&self) -> PathBuf {
        self.path.with_file_name("new-tab-wallpaper")
    }
}
