mod sources;
mod sqlite;

use std::{
    cmp::Reverse,
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{self, BufReader},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(windows)]
pub use sources::Source;
pub use sources::{SourceKind, sources};

use crate::{
    address::web_url,
    search::{SearchEngine, SearchPreference, save_preference},
};

pub const PICK_PROFILE: &str = "Select the browser's profile folder. In Chromium browsers, find Profile Path on chrome://version (edge://version on Edge). In Firefox, find the Root Directory on about:profiles.";
pub const IMPORT_DETAIL: &str =
    "Import bookmarks, visited pages, and a supported default search engine.";

#[derive(Clone, Copy)]
pub enum Item {
    History,
    Bookmarks,
    Search,
}

impl Item {
    pub const ALL: [Self; 3] = [Self::History, Self::Bookmarks, Self::Search];

    pub fn label(self) -> &'static str {
        match self {
            Self::History => "Browsing history",
            Self::Bookmarks => "Bookmarks",
            Self::Search => "Default search engine",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Selection([bool; 3]);

impl Default for Selection {
    fn default() -> Self {
        Self([true; 3])
    }
}

impl Selection {
    pub fn enabled(self, item: Item) -> bool {
        self.0[item as usize]
    }

    pub fn set(&mut self, item: Item, enabled: bool) {
        self.0[item as usize] = enabled;
    }

    pub fn any(self, kind: SourceKind) -> bool {
        Item::ALL
            .into_iter()
            .any(|item| self.enabled(item) && kind.supports(item))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Entry {
    pub name: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub last_visit: i64,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub visit_count: u32,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

impl Entry {
    fn new(url: &str, name: &str, folder: &str, last_visit: i64) -> Option<Self> {
        let url = web_url(url)?.to_string();
        Some(Self {
            name: if name.trim().is_empty() {
                url.clone()
            } else {
                name.to_owned()
            },
            url,
            folder: folder.to_owned(),
            last_visit,
            visit_count: 0,
        })
    }

    pub fn description(&self) -> String {
        if self.folder.is_empty() {
            self.url.clone()
        } else {
            format!("{} · {}", self.folder, self.url)
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
pub struct Collections {
    pub bookmarks: Vec<Entry>,
    pub history: Vec<Entry>,
}

/// Visits Lume keeps, one per address, for the history page and address suggestions.
const HISTORY_LIMIT: usize = 1000;

pub struct Store(PathBuf);

impl Store {
    pub fn new(directory: &Path) -> Self {
        Self(directory.join("imported-browser-data.json"))
    }

    pub fn recent(directory: &Path) -> Self {
        Self(directory.join("recent-history.json"))
    }

    /// Records a visit and returns the saved history, or `None` for an address that is not a web page.
    pub fn record_visit(&self, url: &str, title: &str) -> Result<Option<Collections>> {
        let visited = std::time::UNIX_EPOCH.elapsed()?.as_micros() as i64;
        if let Some(mut entry) = Entry::new(url, title, "", visited) {
            return self
                .update(|saved| {
                    entry.visit_count = saved
                        .history
                        .iter()
                        .find(|previous| previous.url == entry.url)
                        .map_or(1, |previous| previous.visit_count.max(1).saturating_add(1));
                    saved.history.retain(|previous| previous.url != entry.url);
                    saved.history.insert(0, entry);
                    saved.history.truncate(HISTORY_LIMIT);
                })
                .map(|(saved, ())| Some(saved));
        }
        Ok(None)
    }

    #[cfg(windows)]
    pub fn rename_visit(&self, url: &str, title: &str) -> Result<()> {
        self.update(|saved| {
            if let Some(entry) = saved.history.iter_mut().find(|entry| entry.url == url) {
                entry.name = title.into();
            }
        })?;
        Ok(())
    }

    /// Adds url to Lume's own bookmarks, or removes it when it is already there. Returns the
    /// saved data and whether the page is now bookmarked.
    pub fn toggle_bookmark(&self, url: &str, title: &str) -> Result<(Collections, bool)> {
        let added = std::time::UNIX_EPOCH.elapsed()?.as_micros() as i64;
        let entry =
            Entry::new(url, title, "", added).context("Only web pages can be bookmarked")?;
        self.update(|saved| {
            let before = saved.bookmarks.len();
            saved.bookmarks.retain(|bookmark| bookmark.url != entry.url);
            let bookmarked = saved.bookmarks.len() == before;
            if bookmarked {
                saved.bookmarks.push(entry);
            }
            bookmarked
        })
    }

    pub fn remove_bookmark(&self, url: &str) -> Result<Collections> {
        self.update(|saved| saved.bookmarks.retain(|bookmark| bookmark.url != url))
            .map(|(saved, ())| saved)
    }

    /// Changes a bookmark's name, address or folder. The edit time is kept for sync.
    pub fn edit_bookmark(
        &self,
        url: &str,
        name: &str,
        new_url: &str,
        folder: &str,
    ) -> Result<Collections> {
        let changed = std::time::UNIX_EPOCH.elapsed()?.as_micros() as i64;
        let entry = Entry::new(new_url, name.trim(), folder.trim(), changed)
            .context("Enter a valid HTTP or HTTPS address")?;
        self.update(|saved| {
            let position = saved
                .bookmarks
                .iter()
                .position(|bookmark| bookmark.url == url);
            saved
                .bookmarks
                .retain(|bookmark| bookmark.url != url && bookmark.url != entry.url);
            let position = position
                .unwrap_or(saved.bookmarks.len())
                .min(saved.bookmarks.len());
            saved.bookmarks.insert(position, entry);
        })
        .map(|(saved, ())| saved)
    }

    /// Replaces the bookmarks and history, as a sync merge produced them.
    pub fn replace(&self, bookmarks: Vec<Entry>, mut history: Vec<Entry>) -> Result<Collections> {
        history.sort_by_key(|entry| std::cmp::Reverse(entry.last_visit));
        history.truncate(HISTORY_LIMIT);
        self.update(|saved| {
            saved.bookmarks = bookmarks;
            saved.history = history;
        })
        .map(|(saved, ())| saved)
    }
    pub fn load(&self) -> Result<Collections> {
        match File::open(&self.0) {
            Ok(file) => serde_json::from_reader(BufReader::new(file))
                .context("Could not read Lume's imported data"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Collections::default()),
            Err(error) => Err(error).context("Could not open Lume's imported data"),
        }
    }

    fn update<T>(&self, change: impl FnOnce(&mut Collections) -> T) -> Result<(Collections, T)> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.0.with_extension("lock"))?;
        lock.lock()?;
        let mut saved = self.load()?;
        let result = change(&mut saved);
        save_preference(&self.0, &serde_json::to_vec(&saved)?)
            .context("Could not save imported browser data")?;
        Ok((saved, result))
    }

    pub fn clear_history(&self) -> Result<Collections> {
        self.update(|saved| saved.history.clear())
            .map(|(saved, ())| saved)
    }

    pub fn import(
        &self,
        profile: &Path,
        search: &mut SearchPreference,
        selection: Selection,
    ) -> Result<(Collections, String)> {
        let firefox = profile.join("places.sqlite");
        let bookmarks = profile.join("Bookmarks");
        let history = profile.join("History");
        let preferences = profile.join("Preferences");
        let is_firefox = firefox.is_file();
        let has_bookmarks = bookmarks.is_file();
        let has_history = history.is_file();
        let has_preferences = preferences.is_file();
        ensure!(
            is_firefox || has_bookmarks || has_history || has_preferences,
            "The selected folder does not contain a supported browser profile. {PICK_PROFILE}"
        );

        let mut messages = Vec::new();
        let mut imported = Collections::default();
        if is_firefox && (selection.enabled(Item::Bookmarks) || selection.enabled(Item::History)) {
            match sqlite::Database::snapshot(&firefox) {
                Ok(db) => {
                    if selection.enabled(Item::Bookmarks) {
                        collect(
                            &mut imported.bookmarks,
                            &mut messages,
                            "Bookmarks",
                            db.entries(FIREFOX_BOOKMARKS),
                        );
                    }
                    if selection.enabled(Item::History) {
                        collect(
                            &mut imported.history,
                            &mut messages,
                            "History",
                            db.entries(FIREFOX_HISTORY),
                        );
                    }
                }
                Err(error) => messages.push(format!("Firefox data could not be read. {error:#}")),
            }
        } else if !is_firefox {
            if has_bookmarks && selection.enabled(Item::Bookmarks) {
                collect(
                    &mut imported.bookmarks,
                    &mut messages,
                    "Bookmarks",
                    chromium_bookmarks(&bookmarks),
                );
            }
            if has_history && selection.enabled(Item::History) {
                collect(
                    &mut imported.history,
                    &mut messages,
                    "History",
                    sqlite::Database::snapshot(&history)
                        .and_then(|db| db.entries(CHROMIUM_HISTORY)),
                );
            }
        }

        let (saved, (bookmarks, history)) = self.merge(imported)?;
        if !is_firefox && has_preferences && selection.enabled(Item::Search) {
            match chromium_engine(&preferences) {
                Ok(Some(engine)) => match search.set(engine) {
                    Ok(()) => messages.push(format!("Default search engine: {}.", engine.name())),
                    Err(error) => {
                        messages.push(format!("Could not save the default search engine: {error}"))
                    }
                },
                Ok(None) => messages.push("No supported default search engine was found.".into()),
                Err(error) => messages.push(format!("Could not read search settings: {error}")),
            }
        } else if is_firefox && selection.enabled(Item::Search) {
            messages.push("Firefox search settings are unavailable for import.".into());
        }
        if selection.enabled(Item::History) {
            messages.insert(0, format!("History entries added: {history}."));
        }
        if selection.enabled(Item::Bookmarks) {
            messages.insert(0, format!("Bookmarks added: {bookmarks}."));
        }
        if messages.is_empty() {
            messages.push("No matching data was found.".into());
        }
        Ok((saved, messages.join("\n")))
    }

    pub fn import_html(&self, path: &Path) -> Result<(Collections, String)> {
        let raw = std::fs::read(path).context("Could not read the bookmarks file")?;
        let document = Html::parse_document(&String::from_utf8_lossy(&raw));
        let selector = Selector::parse("a[href]").expect("valid bookmark selector");
        let bookmarks = document
            .select(&selector)
            .filter_map(|anchor| {
                let url = anchor.value().attr("href")?;
                let name = anchor.text().collect::<String>();
                Entry::new(url, &name, "Imported from HTML", 0)
            })
            .collect();
        let (saved, (count, _)) = self.merge(Collections {
            bookmarks,
            history: Vec::new(),
        })?;
        Ok((saved, format!("Bookmarks added: {count}.")))
    }

    fn merge(&self, imported: Collections) -> Result<(Collections, (usize, usize))> {
        if imported.bookmarks.is_empty() && imported.history.is_empty() {
            return Ok((self.load()?, (0, 0)));
        }
        self.update(|saved| {
            let mut keys: HashSet<_> = saved
                .bookmarks
                .iter()
                .map(|entry| (entry.folder.clone(), entry.url.clone()))
                .collect();
            let before = saved.bookmarks.len();
            saved.bookmarks.extend(
                imported
                    .bookmarks
                    .into_iter()
                    .filter(|entry| keys.insert((entry.folder.clone(), entry.url.clone()))),
            );

            let mut latest = std::collections::BTreeMap::new();
            let before_history = saved.history.len();
            for entry in saved.history.drain(..).chain(imported.history) {
                latest
                    .entry(entry.url.clone())
                    .and_modify(|previous: &mut Entry| {
                        if previous.last_visit < entry.last_visit {
                            *previous = entry.clone();
                        }
                    })
                    .or_insert(entry);
            }
            saved.history = latest.into_values().collect();
            saved.history.sort_by_key(|entry| Reverse(entry.last_visit));
            (
                saved.bookmarks.len() - before,
                saved.history.len().saturating_sub(before_history),
            )
        })
    }
}

fn collect(
    target: &mut Vec<Entry>,
    messages: &mut Vec<String>,
    name: &str,
    entries: Result<Vec<Entry>>,
) {
    match entries {
        Ok(entries) => *target = entries,
        Err(error) => messages.push(format!("{name} could not be read. {error:#}")),
    }
}

fn read_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_reader(BufReader::new(File::open(path)?))?)
}

fn chromium_bookmarks(path: &Path) -> Result<Vec<Entry>> {
    let data = read_json(path)?;
    let roots = data["roots"]
        .as_object()
        .context("Missing bookmark folders")?;
    let mut entries = Vec::new();
    for root in roots.values() {
        read_bookmarks(root, "", &mut entries);
    }
    Ok(entries)
}

fn read_bookmarks(node: &Value, parent: &str, entries: &mut Vec<Entry>) {
    let name = node["name"].as_str().unwrap_or("");
    if let Some(url) = node["url"].as_str() {
        entries.extend(Entry::new(url, name, parent, 0));
    }
    if let Some(children) = node["children"].as_array() {
        let folder = if parent.is_empty() {
            name.to_owned()
        } else {
            format!("{parent} / {name}")
        };
        for child in children {
            read_bookmarks(child, &folder, entries);
        }
    }
}

fn chromium_engine(path: &Path) -> Result<Option<SearchEngine>> {
    let data = read_json(path)?;
    Ok([
        "/default_search_provider_data/template_url_data/url",
        "/default_search_provider/search_url",
        "/default_search_provider/url",
    ]
    .into_iter()
    .filter_map(|path| data.pointer(path).and_then(Value::as_str))
    .find_map(|template| {
        if template.starts_with("{google:baseURL}") {
            Some(SearchEngine::Google)
        } else {
            SearchEngine::from_template(template)
        }
    }))
}

// Chromium timestamps use microseconds since 1601. Firefox uses Unix microseconds.
const CHROMIUM_HISTORY: &str =
    "SELECT url, title, '', last_visit_time - 11644473600000000 FROM urls
     WHERE visit_count > 0 AND hidden = 0 ORDER BY last_visit_time DESC";
const FIREFOX_HISTORY: &str = "SELECT url, title, '', last_visit_date FROM moz_places
     WHERE last_visit_date IS NOT NULL AND hidden = 0 ORDER BY last_visit_date DESC";
const FIREFOX_BOOKMARKS: &str = "WITH RECURSIVE folders(id, path) AS (
         SELECT id, '' FROM moz_bookmarks WHERE type = 2 AND parent = 0
         UNION ALL
         SELECT b.id, CASE WHEN f.path = '' THEN coalesce(b.title, '')
                           ELSE f.path || ' / ' || coalesce(b.title, '') END
           FROM moz_bookmarks b JOIN folders f ON b.parent = f.id WHERE b.type = 2
     )
     SELECT p.url, coalesce(b.title, p.title), f.path, 0 FROM moz_bookmarks b
     JOIN moz_places p ON b.fk = p.id JOIN folders f ON b.parent = f.id
     WHERE b.type = 1 ORDER BY f.path, b.position";

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn toggles_and_removes_bookmarks() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::recent(directory.path());
        let (saved, added) = store.toggle_bookmark("https://example.org/", "Example")?;
        assert!(added);
        assert_eq!(saved.bookmarks.len(), 1);
        assert_eq!(saved.bookmarks[0].name, "Example");
        store.toggle_bookmark("https://lume.test/a", "")?;
        let (saved, added) = store.toggle_bookmark("https://example.org/", "Example")?;
        assert!(!added);
        assert_eq!(saved.bookmarks.len(), 1);
        assert!(store.toggle_bookmark("about:blank", "").is_err());
        let saved = store.remove_bookmark("https://lume.test/a")?;
        assert!(saved.bookmarks.is_empty());
        assert!(store.load()?.bookmarks.is_empty());
        Ok(())
    }

    #[test]
    fn imports_profiles_without_duplicates_and_keeps_existing_data() -> Result<()> {
        let chromium = tempfile::tempdir()?;
        let firefox = tempfile::tempdir()?;
        let destination = tempfile::tempdir()?;
        fs::write(
            chromium.path().join("Bookmarks"),
            serde_json::to_vec(&serde_json::json!({
                "roots": {"bookmark_bar": {"name": "Bar", "children": [
                    {"name": "Work", "children": [
                        {"name": "Docs", "url": "https://example.com/docs"},
                        {"name": "Unsafe link", "url": "javascript:alert(1)"}
                    ]}
                ]}}
            }))?,
        )?;
        fs::write(
            chromium.path().join("Preferences"),
            r#"{"default_search_provider_data":{"template_url_data":{"url":"{google:baseURL}search?q={searchTerms}"}}}"#,
        )?;
        sqlite::create_fixture(
            &chromium.path().join("History"),
            "CREATE TABLE urls(url, title, last_visit_time, visit_count, hidden);
             INSERT INTO urls VALUES ('https://example.com/page', 'Older', 11644473600000005, 2, 0);
             INSERT INTO urls VALUES ('https://example.com/hidden', 'Hidden', 11644473600000008, 1, 1);",
        );
        sqlite::create_fixture(
            &firefox.path().join("places.sqlite"),
            "CREATE TABLE moz_places(id, url, title, last_visit_date, hidden);
             CREATE TABLE moz_bookmarks(id, parent, type, title, fk, position);
             INSERT INTO moz_places VALUES (1, 'https://example.com/page', 'Latest', 10, 0);
             INSERT INTO moz_bookmarks VALUES (1, 0, 2, 'Root', null, 0);
             INSERT INTO moz_bookmarks VALUES (2, 1, 2, 'Reading', null, 0);
             INSERT INTO moz_bookmarks VALUES (3, 2, 1, 'Article', 1, 0);",
        );
        let store = Store::new(destination.path());
        let mut search = SearchPreference::load(destination.path());
        let all = Selection::default();
        let mut bookmarks_only = Selection::default();
        bookmarks_only.set(Item::History, false);
        bookmarks_only.set(Item::Search, false);
        let (_, first_report) = store.import(chromium.path(), &mut search, bookmarks_only)?;
        assert_eq!(first_report, "Bookmarks added: 1.");
        assert!(store.load()?.history.is_empty());
        assert!(search.engine == SearchEngine::DuckDuckGo);
        let (_, duplicate_report) = store.import(chromium.path(), &mut search, all)?;
        assert!(duplicate_report.contains("Bookmarks added: 0."));
        assert!(duplicate_report.contains("History entries added: 1."));
        store.import(firefox.path(), &mut search, all)?;

        let saved = store.load()?;
        assert_eq!(saved.bookmarks.len(), 2);
        assert_eq!(saved.bookmarks[0].folder, "Bar / Work");
        assert_eq!(saved.bookmarks[1].folder, "Reading");
        assert_eq!(saved.history.len(), 1);
        assert_eq!(saved.history[0].name, "Latest");
        assert!(SearchPreference::load(destination.path()).engine == SearchEngine::Google);

        fs::write(chromium.path().join("History"), "Invalid database")?;
        let (_, partial_report) = store.import(chromium.path(), &mut search, all)?;
        assert!(partial_report.contains("History could not be read"));
        assert_eq!(store.load()?.history.len(), 1);

        let cleared = store.clear_history()?;
        assert!(cleared.history.is_empty());
        assert_eq!(cleared.bookmarks.len(), 2);
        assert!(store.load()?.history.is_empty());

        let html = firefox.path().join("export.html");
        fs::write(
            &html,
            "<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><DT><A HREF='https://example.com/html'>HTML &amp; text</A><DT><A HREF='file:///tmp/one'>Local</A></DL>",
        )?;
        let (saved, report) = store.import_html(&html)?;
        assert_eq!(report, "Bookmarks added: 1.");
        assert_eq!(saved.bookmarks[2].name, "HTML & text");
        Ok(())
    }
}
