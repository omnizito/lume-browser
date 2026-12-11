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
    OpenTab,
    StarterSite,
}

pub struct Suggestion {
    pub title: String,
    pub detail: String,
    pub url: String,
    pub kind: Kind,
}

impl Suggestion {
    pub fn site_icon(&self) -> Option<std::rc::Rc<[u8]>> {
        (self.kind != Kind::Search)
            .then(|| crate::site_icons::for_url(&self.url))
            .flatten()
    }
}

pub fn has_matches(rows: &[Suggestion]) -> bool {
    rows.iter()
        .any(|row| !matches!(row.kind, Kind::Search | Kind::Address))
}

pub struct InlineCompletion {
    pub text: String,
    pub url: String,
    // Completion is limited to ASCII addresses, so this is also a native caret offset.
    pub prefix_len: usize,
    pub source_url: String,
}

impl InlineCompletion {
    pub fn prioritize(&self, rows: &mut [Suggestion]) {
        if let Some(index) = rows.iter().position(|row| row.url == self.source_url) {
            rows[..=index].rotate_right(1);
        }
    }
}

pub fn add_open_tabs(
    rows: &mut Vec<Suggestion>,
    input: &str,
    tabs: impl IntoIterator<Item = (String, String)>,
) {
    let query = input.trim().to_lowercase();
    if rows.is_empty() || query.is_empty() {
        return;
    }
    let mut matched = HashSet::new();
    for (title, raw_url) in tabs {
        let Some(url) = web_url(&raw_url) else {
            continue;
        };
        let url = url.to_string();
        if (!title.to_lowercase().contains(&query) && !url.to_lowercase().contains(&query))
            || !matched.insert(url.clone())
        {
            continue;
        }
        let detail = display_address(&url);
        if let Some(row) = rows.iter_mut().find(|row| row.url == url) {
            *row = Suggestion {
                title,
                detail,
                url,
                kind: Kind::OpenTab,
            };
        } else if rows.len() < 8 {
            rows.push(Suggestion {
                title,
                detail,
                url,
                kind: Kind::OpenTab,
            });
        }
    }
}

/// Text in the address bar that turns it into a search of open and saved tabs.
pub const TAB_SEARCH: &str = "@tabs ";

/// Rows for a tab search: open tabs first (`Kind::OpenTab`), then tabs saved in workspaces
/// (`Kind::History`, with the workspace in the detail).
pub fn tab_search(
    input: &str,
    open: impl IntoIterator<Item = (String, String)>,
    saved: impl IntoIterator<Item = (String, String, String)>,
) -> Option<Vec<Suggestion>> {
    let query = input
        .strip_prefix(TAB_SEARCH.trim_end())?
        .trim()
        .to_lowercase();
    let matches = |title: &str, url: &str| {
        query.is_empty()
            || title.to_lowercase().contains(&query)
            || url.to_lowercase().contains(&query)
    };
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for (title, url) in open {
        if web_url(&url).is_some() && matches(&title, &url) && seen.insert(url.clone()) {
            rows.push(Suggestion {
                detail: display_address(&url),
                title,
                url,
                kind: Kind::OpenTab,
            });
        }
    }
    for (space, title, url) in saved {
        if web_url(&url).is_some() && matches(&title, &url) && seen.insert(url.clone()) {
            rows.push(Suggestion {
                detail: format!("{space} · {}", display_address(&url)),
                title,
                url,
                kind: Kind::History,
            });
        }
    }
    rows.truncate(12);
    if rows.is_empty() {
        rows.push(Suggestion {
            title: "No matching tabs".into(),
            detail: String::new(),
            url: String::new(),
            kind: Kind::Search,
        });
    }
    Some(rows)
}
fn display_address(url: &str) -> String {
    url.split_once("://")
        .map_or(url, |(_, address)| address)
        .into()
}

#[derive(Default)]
pub struct InlineEdit {
    previous: String,
    pub completion: Option<InlineCompletion>,
}

impl InlineEdit {
    pub fn update(&mut self, input: &str, rows: &[Suggestion], at_end: bool) {
        let can_extend = at_end && !self.previous.starts_with(input);
        self.previous.clear();
        self.previous.push_str(input);
        self.completion = if can_extend {
            inline_completion(input, rows)
        } else {
            None
        };
    }

    pub fn target(&self, displayed: &str) -> Option<String> {
        let completion = self.completion.as_ref()?;
        (completion.text == displayed).then(|| completion.url.clone())
    }

    pub fn selected_suffix(&self, displayed: &str, start: usize, end: usize) -> bool {
        self.completion.as_ref().is_some_and(|completion| {
            displayed == completion.text && start == completion.prefix_len && end == displayed.len()
        })
    }
}

fn inline_completion(input: &str, rows: &[Suggestion]) -> Option<InlineCompletion> {
    if input.is_empty()
        || !input.is_ascii()
        || input
            .chars()
            .any(|character| character.is_whitespace() || matches!(character, '?' | '#'))
    {
        return None;
    }
    let (scheme, address) = input
        .split_once("://")
        .map_or((None, input), |(scheme, address)| (Some(scheme), address));
    if address.is_empty() {
        return None;
    }
    let path_start = address.find('/');
    rows.iter()
        .filter(|row| {
            matches!(
                row.kind,
                Kind::History | Kind::Bookmark | Kind::Shortcut | Kind::OpenTab
            )
        })
        .chain(rows.iter().filter(|row| row.kind == Kind::StarterSite))
        .find_map(|row| {
            let mut url = web_url(&row.url)?;
            if scheme.is_some_and(|scheme| !url.scheme().eq_ignore_ascii_case(scheme)) {
                return None;
            }
            let origin = url.origin().ascii_serialization();
            let (_, host) = origin.split_once("://")?;
            let host = if address
                .get(..4)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www."))
            {
                host
            } else {
                host.strip_prefix("www.").unwrap_or(host)
            };
            let host_part = &address[..path_start.unwrap_or(address.len())];
            if !host.get(..host_part.len())?.eq_ignore_ascii_case(host_part) {
                return None;
            }
            let rest = if let Some(start) = path_start {
                if host.len() != start {
                    return None;
                }
                url.path().strip_prefix(&address[start..])?.to_owned()
            } else {
                url.set_path("/");
                host[host_part.len()..].to_owned()
            };
            if rest.is_empty() {
                return None;
            }
            url.set_query(None);
            url.set_fragment(None);
            Some(InlineCompletion {
                text: format!("{input}{rest}"),
                url: url.into(),
                prefix_len: input.len(),
                source_url: row.url.clone(),
            })
        })
}

#[derive(Default)]
pub struct Sources {
    saved: Collections,
    recent: Collections,
    starter_sites: bool,
}

impl Sources {
    pub fn load(imported: &Store, recent: &Store) -> Self {
        Self {
            saved: imported.load().unwrap_or_default(),
            recent: recent.load().unwrap_or_default(),
            starter_sites: true,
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
                    detail: display_address(url.as_str()),
                    url: url.into(),
                    kind,
                },
            ));
        };
        for bookmark in self.recent.bookmarks.iter().chain(&self.saved.bookmarks) {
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
        if self.starter_sites
            && inline_completion(input, &results).is_none()
            && let Some(suggestion) = starter_site(&query)
        {
            results.push(suggestion);
        }
        results
    }
}

fn starter_site(query: &str) -> Option<Suggestion> {
    // Fixed local fallbacks for profiles that have no matching saved address yet.
    let (title, domain) = [
        ("Gmail", "gmail.com"),
        ("GitHub", "github.com"),
        ("Google", "google.com"),
        ("Wikipedia", "wikipedia.org"),
        ("YouTube", "youtube.com"),
    ]
    .into_iter()
    .find(|(_, domain)| query.len() < domain.len() && domain.starts_with(query))?;
    Some(Suggestion {
        title: title.into(),
        detail: domain.into(),
        url: format!("https://{domain}/"),
        kind: Kind::StarterSite,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_open_and_saved_tabs() {
        let open = [(
            "Rust docs".to_string(),
            "https://doc.rust-lang.org/".to_string(),
        )];
        let saved = [(
            "Work".to_string(),
            "Mail".to_string(),
            "https://mail.example/".to_string(),
        )];
        let rows = tab_search("@tabs mail", open.clone(), saved.clone()).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].detail.starts_with("Work"));
        assert_eq!(tab_search("@tabs", open, saved).unwrap().len(), 2);
        assert!(tab_search("rust", [], []).is_none());
    }
    use crate::import_data::Entry;

    #[test]
    fn completes_gmail_in_an_empty_profile_and_keeps_saved_sites_first() {
        let directory = tempfile::tempdir().unwrap();
        let imported = Store::new(directory.path());
        let recent = Store::recent(directory.path());
        let mut sources = Sources::load(&imported, &recent);
        let rows = sources.suggest("g", SearchEngine::DuckDuckGo, &[]);
        let mut edit = InlineEdit::default();
        edit.update("g", &rows, true);
        assert!(edit.selected_suffix("gmail.com", 1, 9));
        assert_eq!(
            edit.target("gmail.com").as_deref(),
            Some("https://gmail.com/")
        );
        recent.record_visit("https://git.example/", "Git").unwrap();
        sources = Sources::load(&imported, &recent);
        let rows = sources.suggest("g", SearchEngine::DuckDuckGo, &[]);
        edit = InlineEdit::default();
        edit.update("g", &rows, true);
        assert_eq!(
            edit.target("git.example").as_deref(),
            Some("https://git.example/")
        );
        let private = Sources::default().suggest("g", SearchEngine::DuckDuckGo, &[]);
        assert!(inline_completion("g", &private).is_none());
        assert!(!has_matches(&private));
    }

    #[test]
    fn completes_only_the_address_prefix_and_respects_deletions() {
        let rows = vec![Suggestion {
            title: "Gmail".into(),
            detail: "www.gmail.com/mail/inbox".into(),
            url: "https://www.gmail.com/mail/inbox?account=2#messages".into(),
            kind: Kind::History,
        }];
        let mut edit = InlineEdit::default();
        edit.update("G", &rows, true);
        assert!(edit.selected_suffix("Gmail.com", 1, 9));
        assert_eq!(
            edit.target("Gmail.com").as_deref(),
            Some("https://www.gmail.com/")
        );
        edit.update("G", &rows, true);
        assert!(edit.completion.is_none());
        edit.update("gm", &rows, false);
        assert!(edit.completion.is_none());
        edit.update("gmail.com/mail/i", &rows, true);
        assert_eq!(
            edit.target("gmail.com/mail/inbox").as_deref(),
            Some("https://www.gmail.com/mail/inbox")
        );
        assert!(inline_completion("mail", &rows).is_none());
        assert!(inline_completion("gmail.com/mail/inbox?", &rows).is_none());
    }

    #[test]
    fn ranks_and_deduplicates_local_suggestions() {
        let entry = |name: &str, url: &str| Entry {
            name: name.into(),
            url: url.into(),
            folder: String::new(),
            last_visit: 1,
            visit_count: 0,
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
            starter_sites: false,
        };
        let rows = sources.suggest(" GIT ", SearchEngine::Google, &[]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].url, "https://www.google.com/search?q=GIT");
        assert!(rows[1].kind == Kind::Bookmark);
        assert_eq!(rows[1].url, "https://github.com/");
        assert_eq!(rows[2].url, "https://example.com/");
        let mut rows = rows;
        add_open_tabs(
            &mut rows,
            "git",
            [
                ("GitHub already open".into(), "https://github.com/".into()),
                ("GitHub duplicate tab".into(), "https://github.com/".into()),
                (
                    "GitHub documentation".into(),
                    "https://docs.github.com/".into(),
                ),
            ],
        );
        assert_eq!(rows.len(), 4);
        assert!(rows[1].kind == Kind::OpenTab);
        assert_eq!(rows[1].title, "GitHub already open");
        assert!(sources.suggest(" ", SearchEngine::Google, &[]).is_empty());
        assert!(
            Sources::default()
                .suggest("git", SearchEngine::Google, &[])
                .len()
                == 1
        );
    }
}
