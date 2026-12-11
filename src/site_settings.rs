//! Per-site choices that are not permissions: zoom, keeping data when Lume closes and never
//! suspending a site's tabs. Keys are host names, as Chromium scopes zoom.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

use crate::search::save_preference;

#[derive(Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Site {
    /// Chromium zoom level; 0 is 100%.
    pub zoom: f64,
    pub keep_data: bool,
    pub never_suspend: bool,
}

impl Site {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

struct Sites {
    file: Option<PathBuf>,
    entries: BTreeMap<String, Site>,
}

static SITES: Mutex<Sites> = Mutex::new(Sites {
    file: None,
    entries: BTreeMap::new(),
});

/// Loads the saved choices; private windows never call this, so their choices stay in memory.
pub fn configure(directory: &Path) {
    let file = directory.join("site-settings.json");
    let entries = fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    if let Ok(mut sites) = SITES.lock() {
        *sites = Sites {
            file: Some(file),
            entries,
        };
    }
}

/// Whether choices are kept: a normal Windows window called [configure].
pub fn configured() -> bool {
    SITES.lock().is_ok_and(|sites| sites.file.is_some())
}

pub fn get(host: &str) -> Site {
    SITES
        .lock()
        .ok()
        .and_then(|sites| sites.entries.get(host).cloned())
        .unwrap_or_default()
}

pub fn update(host: &str, change: impl FnOnce(&mut Site)) {
    if host.is_empty() {
        return;
    }
    let Ok(mut sites) = SITES.lock() else { return };
    let mut site = sites.entries.get(host).cloned().unwrap_or_default();
    change(&mut site);
    if site.is_default() {
        sites.entries.remove(host);
    } else {
        sites.entries.insert(host.to_owned(), site);
    }
    if let Some(file) = &sites.file
        && let Ok(bytes) = serde_json::to_vec(&sites.entries)
    {
        let _ = save_preference(file, &bytes);
    }
}

/// Hosts whose choice matches `filter`, sorted.
pub fn hosts(filter: impl Fn(&Site) -> bool) -> Vec<String> {
    SITES
        .lock()
        .map(|sites| {
            sites
                .entries
                .iter()
                .filter(|(_, site)| filter(site))
                .map(|(host, _)| host.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The host of a web address, the key used here.
pub fn host_of(url: &str) -> Option<String> {
    crate::address::web_url(url).and_then(|url| url.host_str().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_changed_sites() {
        let directory = tempfile::tempdir().unwrap();
        configure(directory.path());
        update("example.org", |site| site.zoom = 1.0);
        update("example.org", |site| site.keep_data = true);
        assert!(get("example.org").keep_data);
        update("example.org", |site| {
            site.zoom = 0.0;
            site.keep_data = false;
        });
        assert!(hosts(|_| true).is_empty());
        update("lume.test", |site| site.never_suspend = true);
        configure(directory.path());
        assert_eq!(hosts(|site| site.never_suspend), ["lume.test"]);
    }
}
