//! Checks GitHub once a day for a newer Lume release. Lume only tells the user and opens the
//! release page; it never downloads or installs anything by itself.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::search::save_preference;

pub const RELEASES_PAGE: &str = "https://github.com/omnizito/lume-browser/releases/latest";
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/omnizito/lume-browser/releases/latest";
const CHECK_INTERVAL_SECONDS: u64 = 24 * 3600;

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Record {
    checked: u64,
    latest: String,
}

fn file(directory: &Path) -> PathBuf {
    directory.join("update-check.json")
}

fn now() -> u64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |time| time.as_secs())
}

fn record(directory: &Path) -> Record {
    fs::read(file(directory))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Whether a day has passed since the last check.
pub fn due(directory: &Path) -> bool {
    now().saturating_sub(record(directory).checked) >= CHECK_INTERVAL_SECONDS
}

/// Saves the answer of GitHub's latest-release API and returns the newer version, if any.
pub fn finish(directory: &Path, response: &str) -> Option<String> {
    let latest = serde_json::from_str::<serde_json::Value>(response)
        .ok()?
        .get("tag_name")?
        .as_str()?
        .to_owned();
    let _ = save_preference(
        &file(directory),
        &serde_json::to_vec(&Record {
            checked: now(),
            latest: latest.clone(),
        })
        .unwrap_or_default(),
    );
    newer(&latest, env!("CARGO_PKG_VERSION")).then_some(latest)
}

/// A newer version found by an earlier check.
pub fn known(directory: &Path) -> Option<String> {
    let latest = record(directory).latest;
    newer(&latest, env!("CARGO_PKG_VERSION")).then_some(latest)
}

fn version(text: &str) -> Option<Vec<u64>> {
    text.trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?
        .split('.')
        .map(|part| part.parse().ok())
        .collect()
}

pub fn newer(latest: &str, current: &str) -> bool {
    matches!((version(latest), version(current)), (Some(latest), Some(current)) if latest > current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_release_tags() {
        assert!(newer("v0.10.0", "0.9.0"));
        assert!(newer("v1.0.0", "0.9.9"));
        assert!(!newer("v0.9.0", "0.9.0"));
        assert!(!newer("v0.8.1", "0.9.0"));
        assert!(!newer("nightly", "0.9.0"));
        let directory = tempfile::tempdir().unwrap();
        assert!(due(directory.path()));
        assert_eq!(
            finish(directory.path(), r#"{"tag_name":"v99.0.0"}"#).as_deref(),
            Some("v99.0.0")
        );
        assert!(!due(directory.path()));
        assert_eq!(known(directory.path()).as_deref(), Some("v99.0.0"));
    }
}
