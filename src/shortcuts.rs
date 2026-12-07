use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::Result;
use serde_json::{Value, json};
use url::Url;

use crate::{address::web_url, search::save_preference};

#[derive(Clone)]
pub struct Shortcut {
    pub name: String,
    pub url: Url,
}

pub struct Shortcuts {
    pub visible: bool,
    pub entries: Vec<Shortcut>,
    path: PathBuf,
}

impl Shortcuts {
    pub const LIMIT: usize = 7;

    pub fn load(directory: &Path) -> Self {
        let path = directory.join("shortcuts.json");
        let saved: Value = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let entries = saved
            .get("links")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let name = item.get("name")?.as_str()?.trim();
                if name.is_empty() {
                    return None;
                }
                let url = web_url(item.get("url")?.as_str()?)?;
                Some(Shortcut {
                    name: name.into(),
                    url,
                })
            })
            .take(Self::LIMIT)
            .collect();
        let visible = saved
            .get("visible")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        Self {
            visible,
            entries,
            path,
        }
    }

    pub fn update(&mut self, visible: bool, entries: Vec<Shortcut>) -> Result<()> {
        let links: Vec<_> = entries
            .iter()
            .map(|link| json!({"name": link.name, "url": link.url.as_str()}))
            .collect();
        save_preference(
            &self.path,
            &serde_json::to_vec(&json!({"visible": visible, "links": links}))?,
        )?;
        self.visible = visible;
        self.entries = entries;
        Ok(())
    }
}
