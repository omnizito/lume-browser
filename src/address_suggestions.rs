use std::{cmp::Reverse, collections::HashSet};

use crate::{
    address::{interpret_address, web_url},
    import_data::{Collections, Store},
    search::SearchEngine,
    shortcuts::Shortcut,
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Search,
    Address,
    History,
    Shortcut,
    Bookmark,
}

pub struct Suggestion {
    pub title: String,
    pub detail: String,
    pub url: String,
    pub kind: Kind,
}

#[derive(Default)]
pub struct Sources {
    saved: Collections,
    recent: Collections,
}

impl Sources {
    pub fn load(imported: &Store, recent: &Store) -> Self {
        Self {
            saved: imported.load().unwrap_or_default(),
            recent: recent.load().unwrap_or_default(),
        }
    }

    pub fn suggest(
        &self,
        input: &str,
        engine: SearchEngine,
        shortcuts: &[Shortcut],
    ) -> Vec<Suggestion> {
        let input = input.trim();
        let Some(target) = interpret_address(input, engine) else {
            return Vec::new();
        };
        let search = target == engine.url(input);
        let mut results = vec![Suggestion {
            title: input.into(),
            detail: if search {
                format!("Search with {}", engine.name())
            } else {
                "Go to address".into()
            },
            url: target.into(),
            kind: if search { Kind::Search } else { Kind::Address },
        }];
        let query = input.to_lowercase();
        let mut matches = Vec::new();
        let mut add = |title: &str, url: &str, kind: Kind, last_visit: i64| {
            let Some(url) = web_url(url) else { return };
            let title_key = title.to_lowercase();
            let host = url.host_str().unwrap_or_default();
            let host_key = host.strip_prefix("www.").unwrap_or(host).to_lowercase();
            let url_key = url.as_str().to_lowercase();
            let rank = if host_key == query {
                0
            } else if host_key.starts_with(&query) {
                1
            } else if title_key.starts_with(&query) {
                2
            } else if title_key.contains(&query)
                || host_key.contains(&query)
                || url_key.contains(&query)
            {
                3
            } else {
                return;
            };
            matches.push((
                (rank, Reverse(kind), Reverse(last_visit)),
                Suggestion {
                    title: if title.trim().is_empty() {
                        host.into()
                    } else {
                        title.into()
                    },
                    detail: url
                        .as_str()
                        .split_once("://")
                        .map_or(url.as_str(), |(_, address)| address)
                        .into(),
                    url: url.into(),
                    kind,
                },
            ));
        };
        for bookmark in &self.saved.bookmarks {
            add(
                &bookmark.name,
                &bookmark.url,
                Kind::Bookmark,
                bookmark.last_visit,
            );
        }
        for shortcut in shortcuts {
            add(&shortcut.name, shortcut.url.as_str(), Kind::Shortcut, 0);
        }
        for entry in self.recent.history.iter().chain(&self.saved.history) {
            add(&entry.name, &entry.url, Kind::History, entry.last_visit);
        }
        matches.sort_by_key(|(rank, _)| *rank);
        let mut seen = HashSet::from([results[0].url.clone()]);
        results.extend(
            matches
                .into_iter()
                .filter_map(|(_, item)| seen.insert(item.url.clone()).then_some(item))
                .take(6),
        );
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import_data::Entry;

    #[test]
    fn ranks_and_deduplicates_local_suggestions() {
        let entry = |name: &str, url: &str| Entry {
            name: name.into(),
            url: url.into(),
            folder: String::new(),
            last_visit: 1,
        };
        let sources = Sources {
            saved: Collections {
                bookmarks: vec![entry("GitHub", "https://github.com/")],
                history: vec![entry("Project on GitHub", "https://example.com/")],
            },
            recent: Collections {
                bookmarks: vec![],
                history: vec![entry("Previously visited", "https://github.com/")],
            },
        };
        let rows = sources.suggest(" GIT ", SearchEngine::Google, &[]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].url, "https://www.google.com/search?q=GIT");
        assert!(rows[1].kind == Kind::Bookmark);
        assert_eq!(rows[1].url, "https://github.com/");
        assert_eq!(rows[2].url, "https://example.com/");
        assert!(sources.suggest(" ", SearchEngine::Google, &[]).is_empty());
        assert!(
            Sources::default()
                .suggest("git", SearchEngine::Google, &[])
                .len()
                == 1
        );
    }
}
