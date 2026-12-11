//! Remembered "Allow" and "Block" answers to site permission requests, per origin.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use anyhow::{Context, Result};

/// A permission Lume asks about, as stored and shown to the user.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind {
    Camera,
    Microphone,
    Screen,
    Location,
    Notifications,
    Clipboard,
    Midi,
    Other,
}

impl Kind {
    pub const ALL: [Self; 8] = [
        Self::Camera,
        Self::Microphone,
        Self::Screen,
        Self::Location,
        Self::Notifications,
        Self::Clipboard,
        Self::Midi,
        Self::Other,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Microphone => "microphone",
            Self::Screen => "screen",
            Self::Location => "location",
            Self::Notifications => "notifications",
            Self::Clipboard => "clipboard",
            Self::Midi => "midi",
            Self::Other => "other",
        }
    }

    /// What the site wants, for "example.com wants to …".
    pub fn request(self) -> &'static str {
        match self {
            Self::Camera => "use your camera",
            Self::Microphone => "use your microphone",
            Self::Screen => "share your screen",
            Self::Location => "know your location",
            Self::Notifications => "show notifications",
            Self::Clipboard => "see text and images copied to the clipboard",
            Self::Midi => "control your MIDI devices",
            Self::Other => "use other device features",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Camera => "Camera",
            Self::Microphone => "Microphone",
            Self::Screen => "Screen sharing",
            Self::Location => "Location",
            Self::Notifications => "Notifications",
            Self::Clipboard => "Clipboard",
            Self::Midi => "MIDI devices",
            Self::Other => "Other features",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// Origin → permission key → allowed.
type Decisions = BTreeMap<String, BTreeMap<String, bool>>;

static FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Keeps decisions in `directory`. Private windows point this at their temporary profile.
pub fn configure(directory: &Path) {
    if let Ok(mut file) = FILE.lock() {
        *file = Some(directory.join("site-permissions.json"));
    }
}

fn path() -> Option<PathBuf> {
    FILE.lock().ok()?.clone()
}

fn load() -> Decisions {
    path()
        .and_then(|path| fs::read(path).ok())
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}

fn save(decisions: &Decisions) -> Result<()> {
    let path = path().context("Site permissions are unavailable")?;
    crate::search::save_preference(&path, &serde_json::to_vec_pretty(decisions)?)
        .context("Could not save site permissions")
}

/// The remembered answer for every kind in `kinds`, when all of them have one: `Some(true)` only
/// when all are allowed.
pub fn remembered(origin: &str, kinds: &[Kind]) -> Option<bool> {
    let decisions = load();
    let site = decisions.get(origin)?;
    let mut allowed = true;
    for kind in kinds {
        allowed &= *site.get(kind.key())?;
    }
    Some(allowed)
}

pub fn remember(origin: &str, kinds: &[Kind], allowed: bool) -> Result<()> {
    let mut decisions = load();
    let site = decisions.entry(origin.to_owned()).or_default();
    for kind in kinds {
        site.insert(kind.key().to_owned(), allowed);
    }
    save(&decisions)
}

/// Forgets every answer for `origin`, so the site asks again.
pub fn reset(origin: &str) -> Result<()> {
    let mut decisions = load();
    if decisions.remove(origin).is_some() {
        save(&decisions)?;
    }
    Ok(())
}

/// Sites with remembered answers, sorted by origin.
pub fn sites() -> Vec<(String, Vec<(Kind, bool)>)> {
    load()
        .into_iter()
        .map(|(origin, kinds)| {
            let mut kinds: Vec<_> = kinds
                .iter()
                .filter_map(|(key, allowed)| Some((Kind::from_key(key)?, *allowed)))
                .collect();
            kinds.sort();
            (origin, kinds)
        })
        .filter(|(_, kinds)| !kinds.is_empty())
        .collect()
}

/// "Camera: Allowed · Location: Blocked".
pub fn summary(kinds: &[(Kind, bool)]) -> String {
    kinds
        .iter()
        .map(|(kind, allowed)| {
            format!(
                "{}: {}",
                kind.label(),
                if *allowed { "Allowed" } else { "Blocked" }
            )
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// "example.com wants to use your camera and use your microphone".
pub fn question(origin: &str, kinds: &[Kind]) -> String {
    let host = url::Url::parse(origin)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_else(|| origin.to_owned());
    let wants: Vec<_> = kinds.iter().map(|kind| kind.request()).collect();
    let wants = match wants.as_slice() {
        [] => "use a device feature".to_owned(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!("{host} wants to {wants}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_and_resets_per_site() {
        let directory = tempfile::tempdir().unwrap();
        configure(directory.path());
        let site = "https://meet.example";
        assert_eq!(remembered(site, &[Kind::Camera]), None);
        remember(site, &[Kind::Camera, Kind::Microphone], true).unwrap();
        remember(site, &[Kind::Location], false).unwrap();
        assert_eq!(
            remembered(site, &[Kind::Camera, Kind::Microphone]),
            Some(true)
        );
        assert_eq!(
            remembered(site, &[Kind::Camera, Kind::Location]),
            Some(false)
        );
        assert_eq!(remembered(site, &[Kind::Notifications]), None);
        let listed = sites();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            summary(&listed[0].1),
            "Camera: Allowed · Microphone: Allowed · Location: Blocked"
        );
        reset(site).unwrap();
        assert!(sites().is_empty());
        assert_eq!(
            question(site, &[Kind::Camera, Kind::Microphone]),
            "meet.example wants to use your camera and use your microphone"
        );
    }
}
