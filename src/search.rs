use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use url::Url;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    Google,
    Brave,
    Bing,
    Ecosia,
}

impl SearchEngine {
    pub const ALL: [Self; 5] = [
        Self::DuckDuckGo,
        Self::Google,
        Self::Brave,
        Self::Bing,
        Self::Ecosia,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Google => "Google",
            Self::Brave => "Brave Search",
            Self::Bing => "Bing",
            Self::Ecosia => "Ecosia",
        }
    }

    const fn id(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "duckduckgo",
            Self::Google => "google",
            Self::Brave => "brave",
            Self::Bing => "bing",
            Self::Ecosia => "ecosia",
        }
    }

    const fn endpoint(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "https://duckduckgo.com/",
            Self::Google => "https://www.google.com/search",
            Self::Brave => "https://search.brave.com/search",
            Self::Bing => "https://www.bing.com/search",
            Self::Ecosia => "https://www.ecosia.org/search",
        }
    }

    pub fn url(self, query: &str) -> Url {
        let mut url = Url::parse(self.endpoint()).expect("fixed HTTPS search endpoint");
        url.query_pairs_mut().append_pair("q", query);
        url
    }

    pub fn from_template(template: &str) -> Option<Self> {
        let url = Url::parse(template).ok()?;
        let host = url.host_str()?.trim_start_matches("www.");
        Self::ALL.into_iter().find(|engine| {
            Url::parse(engine.endpoint())
                .ok()
                .and_then(|endpoint| {
                    endpoint
                        .host_str()
                        .map(|value| value.trim_start_matches("www.") == host)
                })
                .unwrap_or(false)
        })
    }
}

pub struct SearchPreference {
    pub engine: SearchEngine,
    path: PathBuf,
}

impl SearchPreference {
    pub fn load(directory: &Path) -> Self {
        let path = directory.join("search-engine.txt");
        let engine = fs::read_to_string(&path)
            .ok()
            .and_then(|saved| {
                SearchEngine::ALL
                    .into_iter()
                    .find(|engine| engine.id() == saved.trim())
            })
            .unwrap_or_default();
        Self { engine, path }
    }

    pub fn set(&mut self, engine: SearchEngine) -> io::Result<()> {
        if self.engine == engine {
            return Ok(());
        }
        save_preference(&self.path, engine.id().as_bytes())?;
        self.engine = engine;
        Ok(())
    }
}

pub(crate) fn save_preference(path: &Path, contents: &[u8]) -> io::Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temporary)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
