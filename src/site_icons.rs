use std::rc::Rc;

use crate::address::web_url;

#[cfg(feature = "embedded-chromium")]
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub fn for_url(url: &str) -> Option<Rc<[u8]>> {
    let url = web_url(url)?;
    #[cfg(feature = "embedded-chromium")]
    if let Some(icon) =
        CACHE.with_borrow_mut(|cache| cache.load(&url.origin().ascii_serialization()))
    {
        return Some(icon);
    }

    if url.scheme() != "https" || url.port().is_some() {
        return None;
    }
    let host = url.host_str()?;
    let bytes: &[u8] = match host.strip_prefix("www.").unwrap_or(host) {
        "gmail.com" | "mail.google.com" => include_bytes!("../assets/site-icons/gmail.png"),
        "github.com" => include_bytes!("../assets/site-icons/github.png"),
        "google.com" => include_bytes!("../assets/site-icons/google.png"),
        "wikipedia.org" | "en.wikipedia.org" => {
            include_bytes!("../assets/site-icons/wikipedia.png")
        }
        "youtube.com" => include_bytes!("../assets/site-icons/youtube.png"),
        _ => return None,
    };
    Some(Rc::from(bytes))
}

#[cfg(feature = "embedded-chromium")]
pub const MAX_PNG_BYTES: usize = 32 * 1024;
#[cfg(feature = "embedded-chromium")]
const DISK_SLOTS: u64 = 512;

#[cfg(feature = "embedded-chromium")]
thread_local! {
    static CACHE: RefCell<Cache> = const { RefCell::new(Cache {
        directory: None, entries: VecDeque::new(), generation: 0,
    }) };
}

#[cfg(feature = "embedded-chromium")]
struct Cache {
    directory: Option<PathBuf>,
    entries: VecDeque<(String, Option<Rc<[u8]>>)>,
    generation: u64,
}

#[cfg(feature = "embedded-chromium")]
impl Cache {
    fn path(&self, origin: &str) -> Option<PathBuf> {
        let mut hash = DefaultHasher::new();
        origin.hash(&mut hash);
        Some(
            self.directory
                .as_ref()?
                .join((hash.finish() % DISK_SLOTS).to_string()),
        )
    }

    fn remember(&mut self, origin: &str, icon: Option<Rc<[u8]>>) {
        self.entries.retain(|(key, _)| key != origin);
        if self.entries.len() >= 64 {
            self.entries.pop_front();
        }
        self.entries.push_back((origin.to_owned(), icon));
    }

    fn load(&mut self, origin: &str) -> Option<Rc<[u8]>> {
        if let Some((_, icon)) = self.entries.iter().find(|(key, _)| key == origin) {
            return icon.clone();
        }
        let icon = (|| {
            let file = File::open(self.path(origin)?).ok()?;
            let mut record = Vec::new();
            file.take((origin.len() + 1 + MAX_PNG_BYTES + 1) as u64)
                .read_to_end(&mut record)
                .ok()?;
            let bytes = record
                .strip_prefix(origin.as_bytes())?
                .strip_prefix(b"\n")?;
            valid_png(bytes).then(|| Rc::from(bytes))
        })();
        self.remember(origin, icon.clone());
        icon
    }
}

#[cfg(feature = "embedded-chromium")]
pub fn configure(profile: &Path) {
    CACHE.with_borrow_mut(|cache| cache.directory = Some(profile.join("LumeFavicons")));
}

#[cfg(feature = "embedded-chromium")]
pub fn generation() -> u64 {
    CACHE.with_borrow(|cache| cache.generation)
}

#[cfg(feature = "embedded-chromium")]
pub fn save(origin: &str, generation: u64, bytes: Vec<u8>) -> bool {
    if !valid_png(&bytes) {
        return false;
    }
    CACHE.with_borrow_mut(|cache| {
        if cache.generation != generation {
            return false;
        }
        if let Some(directory) = &cache.directory
            && let Some(path) = cache.path(origin)
        {
            let _ = (|| -> std::io::Result<()> {
                fs::create_dir_all(directory)?;
                let mut file = tempfile::NamedTempFile::new_in(directory)?;
                writeln!(file, "{origin}")?;
                file.write_all(&bytes)?;
                file.persist(path)?;
                Ok(())
            })();
        }
        cache.remember(origin, Some(Rc::from(bytes)));
        true
    })
}

#[cfg(feature = "embedded-chromium")]
fn valid_png(bytes: &[u8]) -> bool {
    if bytes.len() < 24 || bytes.len() > MAX_PNG_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return false;
    }
    [16, 20].into_iter().all(|offset| {
        let dimension = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap());
        (1..=64).contains(&dimension)
    })
}

#[cfg(feature = "embedded-chromium")]
pub fn clear() {
    CACHE.with_borrow_mut(|cache| {
        cache.entries.clear();
        cache.generation = cache.generation.wrapping_add(1);
        if let Some(directory) = &cache.directory {
            for index in 0..DISK_SLOTS {
                let _ = fs::remove_file(directory.join(index.to_string()));
            }
        }
    });
}

#[cfg(all(test, feature = "embedded-chromium"))]
mod tests {
    use super::*;

    #[test]
    fn persists_icons_by_origin_and_honors_browsing_data_removal() {
        let profile = tempfile::tempdir().unwrap();
        configure(profile.path());
        let url = "https://example.test/inbox";
        let origin = "https://example.test";
        let png = include_bytes!("../assets/site-icons/gmail.png");
        let before_clear = generation();
        assert!(for_url(url).is_none());
        assert!(save(origin, before_clear, png.to_vec()));
        CACHE.with_borrow_mut(|cache| cache.entries.clear());
        assert_eq!(for_url(url).as_deref(), Some(png.as_slice()));
        assert!(for_url("https://example.test:8080/inbox").is_none());
        assert!(for_url("https://gmail.com.example.test/").is_none());
        assert!(for_url("https://gmail.com/").is_some());
        clear();
        assert!(for_url(url).is_none());
        assert!(!save(origin, before_clear, png.to_vec()));
    }
}
