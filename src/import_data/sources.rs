use std::{
    env, fs,
    path::{Path, PathBuf},
};

use super::{Item, read_json};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Chromium,
    Firefox,
    Folder,
    Html,
}

impl SourceKind {
    pub fn supports(self, item: Item) -> bool {
        match self {
            Self::Chromium | Self::Folder => true,
            Self::Firefox => !matches!(item, Item::Search),
            Self::Html => matches!(item, Item::Bookmarks),
        }
    }
}

pub struct Source {
    pub label: String,
    pub path: Option<PathBuf>,
    pub kind: SourceKind,
}

pub fn sources() -> Vec<Source> {
    let mut list = Vec::new();
    #[cfg(windows)]
    {
        if let Some(local) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            for (name, folder) in [
                ("Helium", "imput/Helium/User Data"),
                ("Google Chrome", "Google/Chrome/User Data"),
                ("Microsoft Edge", "Microsoft/Edge/User Data"),
                ("Brave", "BraveSoftware/Brave-Browser/User Data"),
                ("Chromium", "Chromium/User Data"),
                ("Vivaldi", "Vivaldi/User Data"),
            ] {
                chromium(&mut list, name, &local.join(folder));
            }
        }
        if let Some(roaming) = env::var_os("APPDATA").map(PathBuf::from) {
            firefox(&mut list, &roaming.join("Mozilla/Firefox"));
        }
    }
    #[cfg(target_os = "linux")]
    {
        let home = env::var_os("HOME").map(PathBuf::from);
        let config = env::var_os("XDG_CONFIG_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|path| path.join(".config")));
        if let Some(config) = config {
            for (name, folder) in [
                ("Helium", "net.imput.helium"),
                ("Helium", "helium"),
                ("Google Chrome", "google-chrome"),
                ("Microsoft Edge", "microsoft-edge"),
                ("Brave", "BraveSoftware/Brave-Browser"),
                ("Chromium", "chromium"),
                ("Vivaldi", "vivaldi"),
            ] {
                chromium(&mut list, name, &config.join(folder));
            }
        }
        if let Some(home) = home {
            for (name, folder) in [
                (
                    "Google Chrome",
                    ".var/app/com.google.Chrome/config/google-chrome",
                ),
                (
                    "Microsoft Edge",
                    ".var/app/com.microsoft.Edge/config/microsoft-edge",
                ),
                (
                    "Brave",
                    ".var/app/com.brave.Browser/config/BraveSoftware/Brave-Browser",
                ),
                ("Chromium", ".var/app/org.chromium.Chromium/config/chromium"),
                ("Chromium", "snap/chromium/common/chromium"),
            ] {
                chromium(&mut list, name, &home.join(folder));
            }
            for folder in [
                ".mozilla/firefox",
                "snap/firefox/common/.mozilla/firefox",
                ".var/app/org.mozilla.firefox/.mozilla/firefox",
            ] {
                firefox(&mut list, &home.join(folder));
            }
        }
    }
    list.push(Source {
        label: "Bookmarks HTML file…".into(),
        path: None,
        kind: SourceKind::Html,
    });
    list.push(Source {
        label: "Choose a profile folder…".into(),
        path: None,
        kind: SourceKind::Folder,
    });
    list
}

fn chromium(list: &mut Vec<Source>, browser: &str, root: &Path) {
    let Ok(folders) = fs::read_dir(root) else {
        return;
    };
    let state = read_json(&root.join("Local State")).ok();
    let cache = state
        .as_ref()
        .and_then(|state| state.pointer("/profile/info_cache"));
    let mut profiles = Vec::new();
    for folder in folders.flatten() {
        let entry = folder.file_name();
        let Some(id) = entry.to_str() else { continue };
        let info = cache.and_then(|cache| cache.get(id));
        if id != "Default" && !id.starts_with("Profile ") && info.is_none() {
            continue;
        }
        let path = folder.path();
        if id == "Guest Profile"
            || id == "System Profile"
            || !["Bookmarks", "History", "Preferences"]
                .iter()
                .any(|file| path.join(file).is_file())
        {
            continue;
        }
        let label = info.and_then(|info| info["name"].as_str()).unwrap_or(id);
        profiles.push(Source {
            label: format!("{browser} · {label}"),
            path: Some(path),
            kind: SourceKind::Chromium,
        });
    }
    profiles.sort_by(|a, b| a.label.cmp(&b.label));
    list.extend(profiles);
}

fn firefox(list: &mut Vec<Source>, root: &Path) {
    let Ok(ini) = fs::read_to_string(root.join("profiles.ini")) else {
        return;
    };
    for section in ini.split("\n[") {
        let mut lines = section.lines();
        if !lines
            .next()
            .is_some_and(|heading| heading.trim_start_matches('[').starts_with("Profile"))
        {
            continue;
        }
        let fields: std::collections::HashMap<_, _> = lines
            .filter_map(|line| line.trim().split_once('='))
            .collect();
        let Some(path) = fields.get("Path") else {
            continue;
        };
        let path = root.join(path);
        if !path.join("places.sqlite").is_file() {
            continue;
        }
        let label = fields.get("Name").copied().unwrap_or("Profile");
        list.push(Source {
            label: format!("Firefox · {label}"),
            path: Some(path),
            kind: SourceKind::Firefox,
        });
    }
}
