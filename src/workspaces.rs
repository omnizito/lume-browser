use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{address::web_url, search::save_preference};

pub const PERSONAL: &str = "Personal";
const MAX_TABS: usize = 200;
const MAX_WORKSPACES: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    pub split: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}

impl SavedTab {
    fn validate(&mut self) {
        self.url = web_url(&self.url).map(Into::into).unwrap_or_default();
        self.split = self.split.as_deref().and_then(web_url).map(Into::into);
        self.title = self.title.chars().take(256).collect();
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    /// The workspace the window showed, for the restored session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

/// The windows open when Lume last closed, for "Continue where you left off".
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LastSession {
    pub windows: Vec<Session>,
}

impl LastSession {
    fn file(directory: &Path) -> PathBuf {
        directory.join("session.json")
    }

    pub fn load(directory: &Path) -> Self {
        let mut session: Self = fs::read(Self::file(directory))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        session.windows.truncate(MAX_WORKSPACES);
        for window in &mut session.windows {
            window.tabs.truncate(MAX_TABS);
            for tab in &mut window.tabs {
                tab.validate();
            }
            let active = window.tabs.get(window.active).map(|tab| tab.url.clone());
            window.tabs.retain(|tab| !tab.url.is_empty());
            window.active = active
                .and_then(|url| window.tabs.iter().position(|tab| tab.url == url))
                .unwrap_or(0);
        }
        session.windows.retain(|window| !window.tabs.is_empty());
        session
    }

    pub fn save(&self, directory: &Path) -> Result<()> {
        save_preference(&Self::file(directory), &serde_json::to_vec(self)?)?;
        Ok(())
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Workspace {
    pub name: String,
    pub session: Session,
}

pub struct Store(PathBuf);

impl Store {
    pub fn new(directory: &Path) -> Self {
        Self(directory.join("workspaces.json"))
    }

    pub fn load(&self) -> Result<Vec<Workspace>> {
        let bytes = match fs::read(&self.0) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut spaces: Vec<Workspace> = serde_json::from_slice(&bytes)?;
        spaces.truncate(MAX_WORKSPACES);
        for space in &mut spaces {
            space.session.tabs.truncate(MAX_TABS);
            for tab in &mut space.session.tabs {
                tab.validate();
            }
            space.session.active = space
                .session
                .active
                .min(space.session.tabs.len().saturating_sub(1));
        }
        Ok(spaces)
    }

    pub fn save(&self, name: &str, session: Session) -> Result<String> {
        self.write(name, session, true)
    }

    pub fn save_new(&self, name: &str, session: Session) -> Result<String> {
        self.write(name, session, false)
    }

    pub fn save_personal(&self, session: Session) -> Result<String> {
        let names = self.load()?;
        let name = std::iter::once(PERSONAL.to_owned())
            .chain((2..=MAX_WORKSPACES + 1).map(|i| format!("{PERSONAL} {i}")))
            .find(|name| {
                !names
                    .iter()
                    .any(|space| space.name.eq_ignore_ascii_case(name))
            })
            .expect("There are more candidate names than workspaces");
        self.save_new(&name, session)
    }

    fn write(&self, name: &str, mut session: Session, overwrite: bool) -> Result<String> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 40,
            "Enter a workspace name of 1–40 characters."
        );
        ensure!(
            !name.chars().any(char::is_control),
            "Enter a valid workspace name."
        );
        ensure!(
            session.tabs.len() <= MAX_TABS,
            "A workspace can save up to {MAX_TABS} tabs."
        );
        for tab in &mut session.tabs {
            tab.validate();
        }
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.0.with_extension("lock"))?;
        lock.lock()?;
        let mut spaces = self.load()?;
        let name = if let Some(space) = spaces
            .iter_mut()
            .find(|space| space.name.eq_ignore_ascii_case(name))
        {
            ensure!(overwrite, "A workspace with that name already exists.");
            space.session = session;
            space.name.clone()
        } else {
            ensure!(
                spaces.len() < MAX_WORKSPACES,
                "You can save up to {MAX_WORKSPACES} workspaces."
            );
            spaces.push(Workspace {
                name: name.into(),
                session,
            });
            name.into()
        };
        save_preference(&self.0, &serde_json::to_vec(&spaces)?)?;
        Ok(name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AddressAction {
    WorkspaceName,
    EmptyWorkspace,
    Split,
}

impl AddressAction {
    pub fn hint(self) -> &'static str {
        match self {
            Self::WorkspaceName => "Name this workspace and press Enter",
            Self::EmptyWorkspace => "Name the new empty workspace and press Enter",
            Self::Split => "Enter an address to open beside this page",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_split_pairs_and_preserves_existing_workspaces() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path());
        let session = Session {
            tabs: vec![SavedTab {
                url: "https://example.com/left".into(),
                title: "Left".into(),
                split: Some("https://example.com/right".into()),
                pinned: true,
            }],
            active: 0,
            workspace: None,
        };
        assert_eq!(
            store.save_new(" Projects ", session.clone()).unwrap(),
            "Projects"
        );
        assert!(store.save_new("projects", Session::default()).is_err());
        assert_eq!(store.save_personal(Session::default()).unwrap(), PERSONAL);
        assert_eq!(
            store.save_personal(Session::default()).unwrap(),
            "Personal 2"
        );
        let saved = store.load().unwrap();
        assert_eq!(saved[0].session.tabs, session.tabs);
    }

    #[test]
    fn sanitizes_saved_addresses_and_out_of_range_selection() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path());
        store
            .save(
                "Example",
                Session {
                    tabs: vec![SavedTab {
                        url: "file:///private.txt".into(),
                        split: Some("javascript:alert(1)".into()),
                        title: "An invalid page".into(),
                        pinned: false,
                    }],
                    active: 8,
                    workspace: None,
                },
            )
            .unwrap();
        let saved = store.load().unwrap();
        assert_eq!(saved[0].session.active, 0);
        assert!(saved[0].session.tabs[0].url.is_empty());
        assert!(saved[0].session.tabs[0].split.is_none());
    }

    #[test]
    fn restores_the_last_session_without_invalid_tabs() {
        let directory = tempfile::tempdir().unwrap();
        let tab = |url: &str, pinned| SavedTab {
            url: url.into(),
            title: String::new(),
            split: None,
            pinned,
        };
        LastSession {
            windows: vec![Session {
                tabs: vec![
                    tab("javascript:void(0)", false),
                    tab("https://a.example/", true),
                    tab("https://b.example/", false),
                ],
                active: 2,
                workspace: Some("Work".into()),
            }],
        }
        .save(directory.path())
        .unwrap();
        let restored = LastSession::load(directory.path());
        let window = &restored.windows[0];
        assert_eq!(window.tabs.len(), 2);
        assert!(window.tabs[0].pinned);
        assert_eq!(window.tabs[window.active].url, "https://b.example/");
        assert_eq!(window.workspace.as_deref(), Some("Work"));
    }
}
