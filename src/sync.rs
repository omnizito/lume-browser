//! Sync through a folder the user picks, such as one kept in step by OneDrive, Dropbox or
//! Syncthing. Each device writes `Lume Sync/<device>.json` with its bookmarks, history and
//! removed bookmarks, and merges the files of the other devices into its own data.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{
    import_data::{Collections, Entry, Store},
    search::save_preference,
};

/// Removed bookmarks are remembered this long, so other devices can catch up.
const REMOVAL_DAYS: i64 = 90;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub folder: Option<PathBuf>,
    device: String,
    /// `url → removal time` in microseconds.
    removed: BTreeMap<String, i64>,
    pub last_sync: i64,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct DeviceFile {
    device: String,
    updated: i64,
    bookmarks: Vec<Entry>,
    history: Vec<Entry>,
    removed: BTreeMap<String, i64>,
}

fn now() -> i64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |time| time.as_micros() as i64)
}

fn settings_file(directory: &Path) -> PathBuf {
    directory.join("sync.json")
}

pub fn settings(directory: &Path) -> Settings {
    fs::read(settings_file(directory))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_settings(directory: &Path, settings: &Settings) -> Result<()> {
    save_preference(&settings_file(directory), &serde_json::to_vec(settings)?)?;
    Ok(())
}

/// Starts syncing with `folder`, or stops when it is `None`.
pub fn set_folder(directory: &Path, folder: Option<PathBuf>) -> Result<()> {
    let mut settings = settings(directory);
    settings.folder = folder;
    save_settings(directory, &settings)
}

/// Notes a removed bookmark so the removal reaches the other devices.
pub fn record_removal(directory: &Path, url: &str) {
    let mut settings = settings(directory);
    if settings.folder.is_some() {
        settings.removed.insert(url.to_owned(), now());
        let _ = save_settings(directory, &settings);
    }
}

/// Merges the other devices' data into this profile and writes this device's file.
/// Returns `None` when sync is off.
pub fn run(directory: &Path, store: &Store) -> Result<Option<Collections>> {
    let mut settings = settings(directory);
    let Some(folder) = settings.folder.clone() else {
        return Ok(None);
    };
    let shared = folder.join("Lume Sync");
    fs::create_dir_all(&shared)
        .with_context(|| format!("Could not open the sync folder {}", shared.display()))?;
    if settings.device.is_empty() {
        settings.device = format!("device-{:x}", now() ^ i64::from(std::process::id()));
    }
    let local = store.load()?;
    let mut devices = vec![DeviceFile {
        device: settings.device.clone(),
        updated: now(),
        bookmarks: local.bookmarks,
        history: local.history,
        removed: settings.removed.clone(),
    }];
    for entry in fs::read_dir(&shared)?.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "json")
            && path
                .file_stem()
                .is_some_and(|stem| *stem != *settings.device)
            && let Ok(bytes) = fs::read(&path)
            && let Ok(device) = serde_json::from_slice::<DeviceFile>(&bytes)
        {
            devices.push(device);
        }
    }
    let (bookmarks, history, removed) = merge(&devices);
    let saved = store.replace(bookmarks, history)?;
    settings.removed = removed;
    settings.last_sync = now();
    let mine = DeviceFile {
        device: settings.device.clone(),
        updated: settings.last_sync,
        bookmarks: saved.bookmarks.clone(),
        history: saved.history.clone(),
        removed: settings.removed.clone(),
    };
    save_preference(
        &shared.join(format!("{}.json", settings.device)),
        &serde_json::to_vec(&mine)?,
    )
    .context("Could not write to the sync folder")?;
    save_settings(directory, &settings)?;
    Ok(Some(saved))
}

/// The newest version of each bookmark wins unless a later removal exists; history keeps the
/// latest visit of each address.
fn merge(devices: &[DeviceFile]) -> (Vec<Entry>, Vec<Entry>, BTreeMap<String, i64>) {
    let cutoff = now() - REMOVAL_DAYS * 24 * 3600 * 1_000_000;
    let mut removed = BTreeMap::<String, i64>::new();
    for device in devices {
        for (url, time) in &device.removed {
            if *time >= cutoff {
                let latest = removed.entry(url.clone()).or_default();
                *latest = (*latest).max(*time);
            }
        }
    }
    let mut bookmarks = Vec::<Entry>::new();
    for bookmark in devices.iter().flat_map(|device| &device.bookmarks) {
        if removed
            .get(&bookmark.url)
            .is_some_and(|time| *time >= bookmark.last_visit)
        {
            continue;
        }
        match bookmarks.iter_mut().find(|known| known.url == bookmark.url) {
            Some(known) if known.last_visit < bookmark.last_visit => *known = bookmark.clone(),
            Some(_) => {}
            None => bookmarks.push(bookmark.clone()),
        }
    }
    let mut history = BTreeMap::<String, Entry>::new();
    for visit in devices.iter().flat_map(|device| &device.history) {
        match history.get_mut(&visit.url) {
            Some(known) => {
                known.visit_count = known.visit_count.max(visit.visit_count);
                if visit.last_visit > known.last_visit {
                    known.last_visit = visit.last_visit;
                    known.name.clone_from(&visit.name);
                }
            }
            None => {
                history.insert(visit.url.clone(), visit.clone());
            }
        }
    }
    (bookmarks, history.into_values().collect(), removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bookmark(url: &str, name: &str, time: i64) -> Entry {
        Entry {
            name: name.into(),
            url: url.into(),
            folder: String::new(),
            last_visit: time,
            visit_count: 0,
        }
    }

    #[test]
    fn merges_two_devices_through_a_folder() {
        let shared = tempfile::tempdir().unwrap();
        let [first, second] = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        for profile in [&first, &second] {
            set_folder(profile.path(), Some(shared.path().into())).unwrap();
        }
        let first_store = Store::recent(first.path());
        let second_store = Store::recent(second.path());
        first_store
            .toggle_bookmark("https://one.example/", "One")
            .unwrap();
        second_store
            .toggle_bookmark("https://two.example/", "Two")
            .unwrap();
        run(first.path(), &first_store).unwrap();
        let merged = run(second.path(), &second_store).unwrap().unwrap();
        assert_eq!(merged.bookmarks.len(), 2);

        record_removal(second.path(), "https://one.example/");
        second_store
            .remove_bookmark("https://one.example/")
            .unwrap();
        run(second.path(), &second_store).unwrap();
        let merged = run(first.path(), &first_store).unwrap().unwrap();
        let urls: Vec<_> = merged
            .bookmarks
            .iter()
            .map(|entry| entry.url.as_str())
            .collect();
        assert_eq!(urls, ["https://two.example/"]);
    }

    #[test]
    fn newer_edits_win_and_later_bookmarks_survive_old_removals() {
        let devices = [
            DeviceFile {
                bookmarks: vec![bookmark("https://a.example/", "Old", 10)],
                removed: BTreeMap::from([("https://b.example/".into(), now() - 5)]),
                ..DeviceFile::default()
            },
            DeviceFile {
                bookmarks: vec![
                    bookmark("https://a.example/", "New", 20),
                    bookmark("https://b.example/", "Back", now()),
                ],
                ..DeviceFile::default()
            },
        ];
        let (bookmarks, ..) = merge(&devices);
        assert_eq!(bookmarks[0].name, "New");
        assert_eq!(bookmarks.len(), 2);
    }
}
