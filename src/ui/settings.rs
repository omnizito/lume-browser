use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

use super::{
    App,
    glyph::{self, Glyph},
    paint::{Theme, fill, inside, rect, rounded},
};
use crate::{
    import_data::Item,
    preferences::{BrowserLayout, Switch},
};

pub(super) const BACKGROUND: u32 = 0x001c1c1a;
const CARD: u32 = 0x00262523;
const LINE: u32 = 0x003c3b39;
pub(super) const SEARCH_FIELD: u32 = 0x00363531;
const TEXT: u32 = 0x00e9e9e9;
const SUBTEXT: u32 = 0x00cbcbcb;
const ACCENT: u32 = 0x00ffc3ba;
const BLUE: u32 = 0x00ac2b06;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Section {
    Profiles,
    #[default]
    Appearance,
    Privacy,
    Performance,
    Search,
    DefaultBrowser,
    Startup,
    Languages,
    Downloads,
    Accessibility,
    System,
    Reset,
    Extensions,
    About,
    Engines,
    History,
    Import,
    ImportedBookmarks,
    ImportedHistory,
    Permissions,
    Bookmarks,
    Passwords,
    Sync,
}

impl Section {
    pub const NAV: [Self; 16] = [
        Self::Profiles,
        Self::Appearance,
        Self::Privacy,
        Self::Passwords,
        Self::Sync,
        Self::Performance,
        Self::Search,
        Self::DefaultBrowser,
        Self::Startup,
        Self::Languages,
        Self::Downloads,
        Self::Accessibility,
        Self::System,
        Self::Reset,
        Self::Extensions,
        Self::About,
    ];

    fn info(self) -> (&'static str, &'static str, Glyph) {
        use Section::*;
        match self {
            Profiles => ("Profiles", "profiles", Glyph::Profile),
            Appearance => ("Appearance", "appearance", Glyph::Appearance),
            Privacy => ("Privacy and security", "privacy", Glyph::Shield),
            Performance => ("Performance", "performance", Glyph::Speed),
            Search => ("Search engine", "search", Glyph::Find),
            DefaultBrowser => ("Default browser", "defaultBrowser", Glyph::Tab),
            Startup => ("On startup", "onStartup", Glyph::Power),
            Languages => ("Languages", "languages", Glyph::Language),
            Downloads => ("Downloads", "downloads", Glyph::Download),
            Accessibility => ("Accessibility", "accessibility", Glyph::Access),
            System => ("System", "system", Glyph::Tools),
            Reset => ("Reset settings", "reset", Glyph::Reset),
            Extensions => ("Extensions", "extensions", Glyph::Extensions),
            About => ("About Lume", "help", Glyph::Info),
            Engines => ("Manage search engines", "searchEngines", Glyph::Find),
            History => ("History", "history", Glyph::History),
            Import => ("Import browser data", "import", Glyph::Download),
            ImportedBookmarks => ("Imported bookmarks", "importedBookmarks", Glyph::Star),
            ImportedHistory => ("Imported history", "importedHistory", Glyph::History),
            Permissions => ("Site permissions", "sitePermissions", Glyph::Shield),
            Bookmarks => ("Bookmarks", "bookmarks", Glyph::Star),
            Passwords => ("Passwords", "passwords", Glyph::Key),
            Sync => ("Sync", "sync", Glyph::Sync),
        }
    }

    pub fn title(self) -> &'static str {
        self.info().0
    }
    pub fn path(self) -> &'static str {
        self.info().1
    }

    pub fn from_address(address: &str) -> Option<Self> {
        let address = address.trim().trim_end_matches('/');
        if address.eq_ignore_ascii_case(super::SETTINGS_URL) {
            return Some(Self::Appearance);
        }
        if address.eq_ignore_ascii_case(crate::history::PAGE_URL) {
            return Some(Self::History);
        }
        let path = address.strip_prefix("lume://settings/")?;
        Self::NAV
            .into_iter()
            .chain([
                Self::Engines,
                Self::History,
                Self::Import,
                Self::ImportedBookmarks,
                Self::ImportedHistory,
                Self::Permissions,
                Self::Bookmarks,
            ])
            .find(|section| section.path().eq_ignore_ascii_case(path))
    }

    fn sidebar(self) -> Self {
        match self {
            Self::Engines => Self::Search,
            Self::Import => Self::Profiles,
            Self::Permissions => Self::Privacy,
            _ => self,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Section(Section),
    Layout(BrowserLayout),
    Toggle(Switch),
    SearchEngine,
    Engine(usize),
    ClearData,
    Downloads,
    DefaultApps,
    Reset,
    OpenHistory(usize),
    OpenSaved(usize),
    ResetPermissions(usize),
    Import,
    ImportSource,
    ImportItem(Item),
    ImportedPage(usize),
    OpenImported(bool, usize),
    OpenBookmark(usize),
    BookmarkMenu(usize),
    CopyPassword(usize),
    RemovePassword(usize),
    AllowPasswordOffers(usize),
    SyncFolder,
    SyncNow,
    SyncStop,
    #[cfg_attr(not(feature = "embedded-chromium"), allow(dead_code))]
    CheckUpdates,
    #[cfg_attr(not(feature = "embedded-chromium"), allow(dead_code))]
    OpenExtensions,
}

struct Tile {
    label: String,
    detail: String,
    icon: Option<Glyph>,
    control: Control,
}

enum Control {
    Text,
    Link(Action),
    Button(&'static str, Action),
    Toggle(Switch),
    Layouts,
    SearchChoice,
    ImportSource,
    ImportCheck(Item, bool, bool),
    ImportActions(bool),
    /// A row with its own action and a button: (button label, row action, button action).
    Entry(&'static str, Action, Action),
}

impl Tile {
    fn new(label: impl Into<String>, detail: impl Into<String>, control: Control) -> Self {
        Self {
            label: label.into(),
            detail: detail.into(),
            control,
            icon: None,
        }
    }

    fn link(
        label: impl Into<String>,
        detail: impl Into<String>,
        icon: Glyph,
        action: Action,
    ) -> Self {
        Self {
            icon: Some(icon),
            ..Self::new(label, detail, Control::Link(action))
        }
    }

    fn toggle(label: &'static str, detail: &'static str, field: Switch) -> Self {
        Self::new(label, detail, Control::Toggle(field))
    }

    fn height(&self) -> i32 {
        match self.control {
            Control::Layouts => 181,
            Control::SearchChoice => 127,
            _ if !self.detail.is_empty() => 65,
            _ => 49,
        }
    }
}

/// Visits listed at most on the history page; searching reaches older ones.
const HISTORY_LIMIT: usize = 500;

struct Group(std::borrow::Cow<'static, str>, Vec<Tile>);

impl Group {
    fn new(label: impl Into<std::borrow::Cow<'static, str>>, tiles: Vec<Tile>) -> Self {
        Self(label.into(), tiles)
    }
}

fn groups(app: &App) -> Vec<Group> {
    use Control::*;
    use Section::*;
    let active = app.settings_section;
    let text = |label, detail| Tile::new(label, detail, Text);
    let link = Tile::link;
    match active {
        Appearance => vec![
            Group::new(
                "Layout",
                vec![
                    Tile::new("", "", Layouts),
                    Tile::toggle("Center the address bar", "", Switch::CenterAddress),
                    Tile::toggle("Show bookmarks bar", "", Switch::BookmarksBar),
                    Tile::toggle(
                        "Simplify the address bar URL",
                        "Show only the domain when the address bar is inactive",
                        Switch::MinimalAddress,
                    ),
                    Tile::toggle(
                        "Show loading progress in the address bar",
                        "",
                        Switch::Progress,
                    ),
                ],
            ),
            Group::new(
                "Appearance",
                vec![
                    Tile::toggle(
                        "Use rounded corners around web pages",
                        "",
                        Switch::RoundedFrame,
                    ),
                    Tile::toggle("Show shortcuts on the new tab page", "", Switch::Shortcuts),
                ],
            ),
        ],
        Search => vec![
            Group::new(
                "Search engine",
                vec![
                    Tile::new(
                        "Search engine",
                        "Your chosen engine is used for searches from the address bar.",
                        SearchChoice,
                    ),
                    link(
                        "Manage search engines",
                        "",
                        Glyph::Find,
                        Action::Section(Engines),
                    ),
                ],
            ),
            Group::new(
                "Address bar",
                vec![Tile::toggle(
                    "Simplify the address bar URL",
                    "",
                    Switch::MinimalAddress,
                )],
            ),
        ],
        Engines => vec![Group::new(
            "Search engines",
            crate::search::SearchEngine::ALL
                .into_iter()
                .enumerate()
                .map(|(index, engine)| {
                    let label = if app.search.engine == engine {
                        "Default"
                    } else {
                        "Set default"
                    };
                    Tile::new(engine.name(), "", Button(label, Action::Engine(index)))
                })
                .collect(),
        )],
        Privacy => vec![Group::new(
            "Privacy and security",
            vec![
                link(
                    "Clear browsing data",
                    "Clear browsing history, cookies, and cache",
                    Glyph::Trash,
                    Action::ClearData,
                ),
                link(
                    "Site permissions",
                    "Camera, microphone, location, and notifications",
                    Glyph::Shield,
                    Action::Section(Permissions),
                ),
                Tile::toggle(
                    "Ad and tracker blocking",
                    "Use Brave's engine with EasyList and EasyPrivacy in new tabs",
                    Switch::Blocking,
                ),
                #[cfg(feature = "embedded-chromium")]
                Tile::toggle(
                    "Always use secure connections",
                    "Open sites over HTTPS and warn before loading an insecure page",
                    Switch::HttpsOnly,
                ),
                #[cfg(feature = "embedded-chromium")]
                Tile::toggle(
                    "Clear cookies and site data when Lume closes",
                    "Sites you keep from the shield menu stay signed in",
                    Switch::ClearOnExit,
                ),
            ],
        )],
        Performance => vec![Group::new(
            "Memory",
            vec![
                #[cfg(feature = "embedded-chromium")]
                text(
                    "Chromium",
                    "Browser memory is managed by the Chromium engine",
                ),
                #[cfg(feature = "embedded-chromium")]
                Tile::toggle(
                    "Suspend inactive tabs",
                    "Unload tabs unused for 30 minutes, except pinned or playing tabs",
                    Switch::AutoSuspend,
                ),
                #[cfg(not(feature = "embedded-chromium"))]
                Tile::toggle(
                    "Memory saver",
                    "Reduce memory use in background tabs",
                    Switch::SaveMemory,
                ),
            ],
        )],
        Downloads => vec![Group::new(
            "Downloads",
            vec![Tile::new(
                "Location",
                "Windows Downloads folder",
                Button("Open", Action::Downloads),
            )],
        )],
        Profiles => {
            let mut rows = vec![text(
                "Local profile",
                "This profile is stored in your Windows user account",
            )];
            if !app.private {
                rows.extend([
                    Tile::new(
                        "Import browser data",
                        crate::import_data::IMPORT_DETAIL,
                        Button("Open", Action::Section(Import)),
                    ),
                    link(
                        "Imported bookmarks",
                        "",
                        Glyph::Star,
                        Action::Section(ImportedBookmarks),
                    ),
                    link(
                        "Imported history",
                        "",
                        Glyph::History,
                        Action::Section(ImportedHistory),
                    ),
                ]);
            }
            vec![Group::new("Profiles", rows)]
        }
        Import => {
            let Some(source) = app
                .import_sources
                .get(app.import_source)
                .filter(|_| !app.private)
            else {
                return vec![Group::new(
                    "Import browser data",
                    vec![text("Open a regular window to import browser data.", "")],
                )];
            };
            let rows = Item::ALL
                .into_iter()
                .map(|item| {
                    let available = source.kind.supports(item);
                    Tile::new(
                        item.label(),
                        "",
                        ImportCheck(
                            item,
                            available,
                            available && app.import_selection.enabled(item),
                        ),
                    )
                })
                .chain([Tile::new(
                    "",
                    "",
                    ImportActions(app.import_selection.any(source.kind)),
                )])
                .collect();
            vec![
                Group::new(
                    "Import from",
                    vec![Tile::new(&source.label, "", ImportSource)],
                ),
                Group::new("Select items to import", rows),
            ]
        }
        DefaultBrowser => vec![Group::new(
            "Default browser",
            vec![Tile::new(
                "Default apps",
                "Manage link associations in Windows",
                Button("Open", Action::DefaultApps),
            )],
        )],
        Startup => vec![Group::new(
            "On startup",
            vec![
                Tile::toggle(
                    "Continue where you left off",
                    "Reopen the last window's tabs; each loads when you select it",
                    Switch::RestoreSession,
                ),
                Tile::toggle("Show shortcuts", "", Switch::Shortcuts),
            ],
        )],
        Languages => vec![Group::new(
            "Languages",
            vec![text("English (United States)", "Lume interface language")],
        )],
        Accessibility => vec![Group::new(
            "Accessibility",
            vec![link(
                "Appearance",
                "Adjust the window and address bar layout",
                Glyph::Appearance,
                Action::Section(Appearance),
            )],
        )],
        System => vec![Group::new(
            "System",
            vec![
                text(
                    if cfg!(feature = "embedded-chromium") {
                        "Chromium"
                    } else {
                        "Microsoft Edge WebView2"
                    },
                    "Engine used to render web pages",
                ),
                #[cfg(not(feature = "embedded-chromium"))]
                Tile::toggle("Memory saver", "", Switch::SaveMemory),
            ],
        )],
        Reset => vec![Group::new(
            "Reset settings",
            vec![Tile::new(
                "Restore default settings",
                "Reset appearance options and the default search engine",
                Button("Reset", Action::Reset),
            )],
        )],
        Extensions => {
            #[cfg_attr(not(feature = "embedded-chromium"), allow(unused_mut))]
            let mut rows = vec![link(
                "Ad and tracker blocking",
                "Brave's blocking engine built into Lume",
                Glyph::Shield,
                Action::Section(Privacy),
            )];
            #[cfg(feature = "embedded-chromium")]
            {
                rows.push(Tile::toggle(
                    "Chrome extensions (experimental)",
                    "Uses Chromium's extension support after a restart; some may not work",
                    Switch::Extensions,
                ));
                if crate::chromium::extensions_enabled() {
                    rows.push(Tile::new(
                        "Manage extensions",
                        "Load unpacked extensions or turn them on and off",
                        Button("Open", Action::OpenExtensions),
                    ));
                }
            }
            vec![Group::new("Extensions", rows)]
        }
        Passwords => {
            let mut options = vec![Tile::toggle(
                "Offer to save passwords",
                "Passwords are encrypted with your Windows account",
                Switch::Passwords,
            )];
            if app.private {
                options = vec![text("Private windows don't save passwords", "")];
            }
            let logins = crate::passwords::logins();
            let saved = if logins.is_empty() {
                vec![text(
                    "No saved passwords",
                    "Lume offers to save a password after you sign in",
                )]
            } else {
                logins
                    .iter()
                    .enumerate()
                    .map(|(index, login)| Tile {
                        icon: Some(Glyph::Key),
                        ..Tile::new(
                            login.origin.as_str(),
                            format!(
                                "{} · click to copy the password",
                                if login.username.is_empty() {
                                    "No username"
                                } else {
                                    &login.username
                                }
                            ),
                            Entry(
                                "Remove",
                                Action::CopyPassword(index),
                                Action::RemovePassword(index),
                            ),
                        )
                    })
                    .collect()
            };
            let mut groups = vec![
                Group::new("Passwords", options),
                Group::new("Saved passwords", saved),
            ];
            let never = crate::passwords::never_sites();
            if !never.is_empty() {
                groups.push(Group::new(
                    "Never saved",
                    never
                        .iter()
                        .enumerate()
                        .map(|(index, origin)| {
                            Tile::new(
                                origin.as_str(),
                                "",
                                Button("Remove", Action::AllowPasswordOffers(index)),
                            )
                        })
                        .collect(),
                ));
            }
            groups
        }
        Sync => {
            let settings = crate::sync::settings(&app.directory);
            let rows = match &settings.folder {
                _ if app.private => vec![text("Private windows don't sync", "")],
                Some(folder) => vec![
                    Tile::new(
                        "Sync folder",
                        folder.display().to_string(),
                        Button("Change", Action::SyncFolder),
                    ),
                    Tile::new(
                        "Sync bookmarks and history now",
                        if settings.last_sync > 0 {
                            format!(
                                "Last synced {}",
                                crate::history::describe_time(settings.last_sync)
                            )
                        } else {
                            "Not synced yet".to_string()
                        },
                        Button("Sync", Action::SyncNow),
                    ),
                    Tile::new(
                        "Stop syncing",
                        "Your data stays on this device",
                        Button("Stop", Action::SyncStop),
                    ),
                ],
                None => vec![Tile::new(
                    "Choose a sync folder",
                    "Pick a folder that OneDrive, Dropbox or Syncthing keeps in step",
                    Button("Choose", Action::SyncFolder),
                )],
            };
            vec![Group::new("Sync bookmarks and history", rows)]
        }
        About => vec![Group::new(
            "About Lume",
            vec![
                text("Lume", "Native Rust browser for Windows"),
                text("Version", env!("CARGO_PKG_VERSION")),
                text("Ad blocking", "adblock-rust, EasyList, and EasyPrivacy"),
                #[cfg(feature = "embedded-chromium")]
                Tile::toggle(
                    "Check for updates",
                    "Look for a new release on GitHub once a day; nothing installs by itself",
                    Switch::CheckUpdates,
                ),
                #[cfg(feature = "embedded-chromium")]
                Tile::new(
                    match &app.update_version {
                        Some(version) => format!("Lume {version} is available"),
                        None => "Check now".to_string(),
                    },
                    "",
                    Button(
                        if app.update_version.is_some() {
                            "Open"
                        } else {
                            "Check"
                        },
                        Action::CheckUpdates,
                    ),
                ),
            ],
        )],
        Permissions => {
            let sites = if app.private {
                Vec::new()
            } else {
                crate::site_permissions::sites()
            };
            let tiles = if app.private {
                vec![text(
                    "Private windows don't remember site permissions",
                    "Sites ask again each time",
                )]
            } else if sites.is_empty() {
                vec![text(
                    "No site permissions yet",
                    "Sites you allow or block appear here",
                )]
            } else {
                sites
                    .iter()
                    .enumerate()
                    .map(|(index, (origin, kinds))| {
                        Tile::new(
                            origin.as_str(),
                            crate::site_permissions::summary(kinds),
                            Button("Reset", Action::ResetPermissions(index)),
                        )
                    })
                    .collect()
            };
            vec![Group::new("Site permissions", tiles)]
        }
        History if !app.private => {
            let mut groups = vec![Group::new(
                "History",
                vec![
                    Tile::new(
                        "Clear browsing data",
                        "History, cookies, and site data",
                        Button("Clear", Action::ClearData),
                    ),
                    link(
                        "Imported history",
                        "",
                        Glyph::History,
                        Action::Section(ImportedHistory),
                    ),
                ],
            )];
            let mut shown = 0;
            for day in crate::history::days(&app.saved_history, &app.settings_query) {
                let tiles: Vec<_> = day
                    .visits
                    .iter()
                    .take(HISTORY_LIMIT.saturating_sub(shown))
                    .filter_map(|visit| {
                        let index = app
                            .saved_history
                            .iter()
                            .position(|entry| std::ptr::eq(entry, visit.entry))?;
                        Some(Tile::link(
                            &visit.entry.name,
                            format!("{}  ·  {}", visit.time, visit.entry.url),
                            Glyph::Globe,
                            Action::OpenSaved(index),
                        ))
                    })
                    .collect();
                shown += tiles.len();
                if !tiles.is_empty() {
                    groups.push(Group::new(day.label, tiles));
                }
            }
            if shown == 0 {
                groups.push(Group::new(
                    if app.settings_query.trim().is_empty() {
                        "Recent visits"
                    } else {
                        "Search results"
                    },
                    vec![if app.settings_query.trim().is_empty() {
                        text("No history yet", "Pages you visit appear here")
                    } else {
                        text("No results", "Try a different search")
                    }],
                ));
            }
            groups
        }
        History => {
            let mut entries = if app.history.is_empty() {
                vec![text(
                    "Session history",
                    "Pages visited in this window appear here",
                )]
            } else {
                app.history
                    .iter()
                    .enumerate()
                    .rev()
                    .map(|(i, entry)| {
                        link(
                            &entry.name,
                            &entry.url,
                            Glyph::History,
                            Action::OpenHistory(i),
                        )
                    })
                    .collect()
            };
            if !app.private {
                entries.insert(
                    0,
                    link(
                        "Imported history",
                        "",
                        Glyph::History,
                        Action::Section(ImportedHistory),
                    ),
                );
            }
            vec![Group::new("History", entries)]
        }
        Bookmarks => {
            let mut options = vec![Tile::toggle(
                "Show bookmarks bar",
                "Keep your bookmarks under the address bar",
                Switch::BookmarksBar,
            )];
            if !app.private {
                options.push(link(
                    "Imported bookmarks",
                    "",
                    Glyph::Star,
                    Action::Section(ImportedBookmarks),
                ));
            }
            let saved = if app.private {
                vec![text(
                    "Private windows don't keep bookmarks",
                    "Open a normal window to add or change bookmarks",
                )]
            } else if app.bookmarks.is_empty() {
                vec![text(
                    "No bookmarks yet",
                    "Press Ctrl+D or click the star in the address bar to bookmark a page",
                )]
            } else {
                app.bookmarks
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| Tile {
                        icon: Some(Glyph::Star),
                        ..Tile::new(
                            &entry.name,
                            entry.description(),
                            Entry(
                                "Edit",
                                Action::OpenBookmark(index),
                                Action::BookmarkMenu(index),
                            ),
                        )
                    })
                    .collect()
            };
            vec![
                Group::new("Bookmarks", options),
                Group::new("Saved bookmarks", saved),
            ]
        }
        ImportedBookmarks | ImportedHistory => {
            const PAGE_SIZE: usize = 100;
            let bookmarks = active == ImportedBookmarks;
            let entries = if bookmarks {
                &app.imported.bookmarks
            } else {
                &app.imported.history
            };
            if app.private || entries.is_empty() {
                return vec![Group::new(
                    active.title(),
                    vec![text("No imported entries", "")],
                )];
            }
            let page = app.import_page.min((entries.len() - 1) / PAGE_SIZE);
            let start = page * PAGE_SIZE;
            let end = (start + PAGE_SIZE).min(entries.len());
            let count = format!("{}–{} of {}", start + 1, end, entries.len());
            let mut controls = vec![Tile::new(count, "", Text)];
            if page > 0 {
                controls.push(Tile::new(
                    "Previous page",
                    "",
                    Button("Previous", Action::ImportedPage(page - 1)),
                ));
            }
            if end < entries.len() {
                controls.push(Tile::new(
                    "Next page",
                    "",
                    Button("Next", Action::ImportedPage(page + 1)),
                ));
            }
            let items = entries[start..end]
                .iter()
                .enumerate()
                .map(|(index, entry)| {
                    Tile::link(
                        &entry.name,
                        entry.description(),
                        active.info().2,
                        Action::OpenImported(bookmarks, start + index),
                    )
                })
                .collect();
            vec![
                Group::new(active.title(), controls),
                Group::new("Entries", items),
            ]
        }
    }
}

pub(super) struct View {
    body: RECT,
    title: RECT,
    search: RECT,
    pub edit: RECT,
    main: RECT,
    nav_clip: RECT,
    nav: Vec<(Section, RECT)>,
    separators: [i32; 2],
    groups: Vec<Group>,
    query: String,
    nav_scroll: i32,
    scroll: i32,
    pub max_scroll: i32,
    pub max_nav_scroll: i32,
    dpi: i32,
}

impl View {
    pub fn new(app: &App, body: RECT) -> Self {
        let dpi = app.theme.dpi;
        let s = |n| n * dpi / 96;
        let width = body.right - body.left;
        let sidebar = (width / 4).clamp(s(155), s(267));
        let nav_clip = rect(
            body.left + 1,
            body.top + s(65),
            body.left + sidebar,
            body.bottom - 1,
        );
        let left = (body.left + sidebar + s(19)).max(body.left + (width - s(680)) / 2 + s(87));
        let right = (left + s(680)).min(body.right - s(22));
        let main = rect(left, body.top + s(76), right, body.bottom - 1);
        let search = rect(
            left - s(6),
            body.top + s(11),
            right + s(6),
            body.top + s(47),
        );
        let max_nav_scroll = (s(604) - (nav_clip.bottom - nav_clip.top)).max(0);
        let nav_scroll = app.settings_nav_scroll.clamp(0, max_nav_scroll);
        let start = nav_clip.top - nav_scroll;
        let nav = Section::NAV
            .into_iter()
            .enumerate()
            .map(|(index, section)| {
                let offset = index as i32 * 40
                    + if index >= 12 {
                        34
                    } else if index >= 7 {
                        17
                    } else {
                        0
                    };
                let y = start + s(offset);
                (
                    section,
                    rect(nav_clip.left + s(7), y, nav_clip.right - s(6), y + s(39)),
                )
            })
            .collect();
        let query = app.settings_query.trim().to_lowercase();
        let groups = if query.is_empty() || app.settings_section == Section::History {
            groups(app)
        } else {
            let mut matches: Vec<_> = Section::NAV
                .into_iter()
                .filter(|section| {
                    section.title().to_lowercase().contains(&query)
                        || section.path().to_lowercase().contains(&query)
                })
                .map(|section| {
                    Tile::link(
                        section.title(),
                        "",
                        section.info().2,
                        Action::Section(section),
                    )
                })
                .collect();
            if !app.private && "import browser data".contains(&query) {
                matches.insert(
                    0,
                    Tile::link(
                        "Import browser data",
                        crate::import_data::IMPORT_DETAIL,
                        Glyph::Profile,
                        Action::Section(Section::Import),
                    ),
                );
            }
            vec![Group::new(
                "Search results",
                if matches.is_empty() {
                    vec![Tile::new(
                        "No results",
                        "Try a different search",
                        Control::Text,
                    )]
                } else {
                    matches
                },
            )]
        };
        let full_height = groups
            .iter()
            .map(|group| s(45) + group.1.iter().map(|row| s(row.height())).sum::<i32>() + s(19))
            .sum::<i32>();
        let max_scroll = (full_height - (main.bottom - main.top)).max(0);
        Self {
            body,
            title: rect(
                body.left + s(22),
                body.top + s(7),
                nav_clip.right,
                body.top + s(51),
            ),
            search,
            edit: app.theme.settings_search_rect(search),
            main,
            nav_clip,
            nav,
            separators: [start + s(289), start + s(506)],
            groups,
            query,
            nav_scroll,
            scroll: app.settings_scroll.clamp(0, max_scroll),
            max_scroll,
            max_nav_scroll,
            dpi,
        }
    }

    fn s(&self, n: i32) -> i32 {
        n * self.dpi / 96
    }

    fn rows(&self, mut visit: impl FnMut(&Group, RECT, RECT)) {
        let mut y = self.main.top - self.scroll;
        for group in &self.groups {
            let heading = rect(
                self.main.left + 1,
                y + self.s(5),
                self.main.right,
                y + self.s(35),
            );
            let top = y + self.s(45);
            let bottom = top + group.1.iter().map(|row| self.s(row.height())).sum::<i32>();
            visit(
                group,
                heading,
                rect(self.main.left, top, self.main.right, bottom),
            );
            y = bottom + self.s(19);
        }
    }

    pub fn nav_contains(&self, x: i32, y: i32) -> bool {
        inside(self.nav_clip, x, y)
    }
    pub fn search_contains(&self, x: i32, y: i32) -> bool {
        inside(self.search, x, y)
    }

    fn import_source_rect(&self, area: RECT) -> RECT {
        let left = area.left + self.s(19);
        let right = (left + self.s(320)).min(area.right - self.s(19));
        rect(left, area.top + self.s(7), right, area.bottom - self.s(7))
    }

    pub fn import_source_anchor(&self) -> RECT {
        let top = self.main.top - self.scroll + self.s(45);
        self.import_source_rect(rect(self.main.left, top, self.main.right, top + self.s(49)))
    }

    pub fn click(&self, x: i32, y: i32) -> Option<Action> {
        if self.nav_contains(x, y) {
            return self
                .nav
                .iter()
                .find(|(_, bounds)| inside(*bounds, x, y))
                .map(|(section, _)| Action::Section(*section));
        }
        if !inside(self.main, x, y) {
            return None;
        }
        let mut result = None;
        self.rows(|group, _, card| {
            let mut top = card.top;
            for tile in &group.1 {
                let area = rect(card.left, top, card.right, top + self.s(tile.height()));
                top = area.bottom;
                if !inside(area, x, y) {
                    continue;
                }
                result = match tile.control {
                    Control::Link(action) | Control::Button(_, action) => Some(action),
                    Control::Entry(_, open, button) => Some(
                        if x >= area.right - self.s(100) && x <= area.right - self.s(20) {
                            button
                        } else {
                            open
                        },
                    ),
                    Control::SearchChoice => Some(Action::SearchEngine),
                    Control::ImportSource => Some(Action::ImportSource),
                    Control::Toggle(field) => Some(Action::Toggle(field)),
                    Control::ImportCheck(item, true, _) => Some(Action::ImportItem(item)),
                    Control::ImportActions(enabled) => {
                        if x >= area.right - self.s(183) && x <= area.right - self.s(103) {
                            Some(Action::Section(Section::Profiles))
                        } else if enabled
                            && x >= area.right - self.s(100)
                            && x <= area.right - self.s(20)
                        {
                            Some(Action::Import)
                        } else {
                            None
                        }
                    }
                    Control::Layouts => self
                        .layout_cards(area)
                        .into_iter()
                        .zip(BrowserLayout::ALL)
                        .find(|(bounds, _)| inside(*bounds, x, y))
                        .map(|(_, mode)| Action::Layout(mode)),
                    Control::Text | Control::ImportCheck(_, false, _) => None,
                };
            }
        });
        result
    }

    pub fn first_result(&self) -> Option<Action> {
        if self.query.is_empty() {
            return None;
        }
        match self.groups.first()?.1.first()?.control {
            Control::Link(action) => Some(action),
            _ => None,
        }
    }

    fn layout_cards(&self, area: RECT) -> [RECT; 4] {
        let s = |n| self.s(n);
        let available = area.right - area.left - s(36);
        let gap = if available >= s(480) { s(22) } else { s(7) };
        let width = (available - 3 * gap) / 4;
        std::array::from_fn(|i| {
            let x = area.left + s(18) + i as i32 * (width + gap);
            rect(x, area.top + s(18), x + width, area.top + s(170))
        })
    }

    pub fn draw(&self, dc: HDC, app: &App) {
        let theme = &app.theme;
        theme.text(
            dc,
            if app.settings_section == Section::History {
                "History"
            } else {
                "Settings"
            },
            self.title,
            TEXT,
            theme.settings_title,
            DT_LEFT,
        );
        rounded(
            dc,
            self.search,
            self.s(14),
            SEARCH_FIELD,
            super::paint::search_focus_outline(SEARCH_FIELD, app.settings_focus_opacity),
        );
        glyph::draw(
            dc,
            Glyph::Find,
            self.search.left + self.s(20),
            (self.search.top + self.search.bottom) / 2,
            self.s(12),
            SUBTEXT,
        );
        if app.settings_query.is_empty() {
            theme.text(
                dc,
                if app.settings_section == Section::History {
                    "Search history"
                } else {
                    "Search settings"
                },
                self.edit,
                SUBTEXT,
                theme.tab,
                DT_LEFT,
            );
        }

        unsafe {
            let old = SaveDC(dc);
            IntersectClipRect(
                dc,
                self.nav_clip.left,
                self.nav_clip.top,
                self.nav_clip.right,
                self.nav_clip.bottom,
            );
            for y in self.separators {
                fill(
                    dc,
                    rect(self.nav_clip.left, y, self.nav_clip.right, y + 1),
                    LINE,
                );
            }
            for &(section, area) in &self.nav {
                let selected = section == app.settings_section.sidebar();
                let tint = if selected { ACCENT } else { TEXT };
                if selected {
                    rounded(dc, area, self.s(14), CARD, CARD);
                }
                let y = (area.top + area.bottom) / 2;
                glyph::draw(
                    dc,
                    section.info().2,
                    area.left + self.s(27),
                    y,
                    self.s(17),
                    tint,
                );
                theme.text(
                    dc,
                    section.title(),
                    rect(
                        area.left + self.s(54),
                        area.top,
                        area.right - self.s(6),
                        area.bottom,
                    ),
                    tint,
                    theme.tab,
                    DT_LEFT,
                );
            }
            RestoreDC(dc, old);
            let old = SaveDC(dc);
            IntersectClipRect(
                dc,
                self.main.left - 1,
                self.main.top,
                self.main.right + 1,
                self.main.bottom - self.s(7),
            );
            self.rows(|group, heading, card| self.draw_group(dc, app, group, heading, card));
            RestoreDC(dc, old);
        }
        self.scrollbar(
            dc,
            self.body.right - self.s(7),
            self.main,
            self.scroll,
            self.max_scroll,
        );
        self.scrollbar(
            dc,
            self.nav_clip.right - self.s(4),
            self.nav_clip,
            self.nav_scroll,
            self.max_nav_scroll,
        );
    }

    fn scrollbar(&self, dc: HDC, x: i32, area: RECT, scroll: i32, max: i32) {
        if max == 0 {
            return;
        }
        let track = (area.bottom - area.top - self.s(8)).max(1);
        let height = (track * track / (track + max)).max(self.s(22));
        let top = area.top + (track - height) * scroll / max;
        rounded(
            dc,
            rect(x, top, x + self.s(4), top + height),
            self.s(4),
            0x007e7e7e,
            0x007e7e7e,
        );
    }

    fn draw_group(&self, dc: HDC, app: &App, group: &Group, heading: RECT, card: RECT) {
        let s = |n| self.s(n);
        let theme = &app.theme;
        theme.text(dc, &group.0, heading, TEXT, theme.tab, DT_LEFT);
        rounded(dc, card, s(17), CARD, 0x00161616);
        let mut top = card.top;
        for (index, row) in group.1.iter().enumerate() {
            let height = s(row.height());
            let area = rect(card.left, top, card.right, top + height);
            top = area.bottom;
            if index > 0 {
                fill(
                    dc,
                    rect(card.left + 1, area.top, card.right - 1, area.top + 1),
                    LINE,
                );
            }
            if matches!(row.control, Control::Layouts) {
                self.draw_layouts(dc, app, area);
                continue;
            }
            let left = card.left
                + s(
                    if row.icon.is_some() || matches!(row.control, Control::ImportCheck(..)) {
                        56
                    } else {
                        20
                    },
                );
            let left_controls = matches!(
                row.control,
                Control::Button(..) | Control::Toggle(_) | Control::Link(_) | Control::Entry(..)
            );
            let right = card.right - s(if left_controls { 98 } else { 21 });
            if let Some(icon) = row.icon {
                glyph::draw(
                    dc,
                    icon,
                    card.left + s(30),
                    area.top + height / 2,
                    s(16),
                    SUBTEXT,
                );
            }
            if matches!(row.control, Control::ImportSource) {
                let picker = self.import_source_rect(area);
                rounded(dc, picker, s(8), SEARCH_FIELD, LINE);
                theme.text(
                    dc,
                    &row.label,
                    rect(
                        picker.left + s(12),
                        picker.top,
                        picker.right - s(34),
                        picker.bottom,
                    ),
                    TEXT,
                    theme.tab,
                    DT_LEFT,
                );
                glyph::draw(
                    dc,
                    Glyph::ChevronDown,
                    picker.right - s(17),
                    area.top + height / 2,
                    s(15),
                    SUBTEXT,
                );
            } else if row.detail.is_empty() {
                let color = if matches!(row.control, Control::ImportCheck(_, false, _)) {
                    0x0085807e
                } else {
                    TEXT
                };
                theme.text(
                    dc,
                    &row.label,
                    rect(left, area.top, right, area.bottom),
                    color,
                    theme.tab,
                    DT_LEFT,
                );
            } else {
                theme.text(
                    dc,
                    &row.label,
                    rect(left, area.top + s(11), right, area.top + s(34)),
                    TEXT,
                    theme.tab,
                    DT_LEFT,
                );
                theme.text(
                    dc,
                    &row.detail,
                    rect(left, area.top + s(33), right, area.top + s(53)),
                    SUBTEXT,
                    theme.tab,
                    DT_LEFT,
                );
            }
            match row.control {
                Control::Toggle(field) => {
                    let enabled = if matches!(field, Switch::Shortcuts) {
                        app.shortcuts.visible
                    } else {
                        app.preferences.options.enabled(field)
                    };
                    let x = card.right - s(33);
                    let y = area.top + height / 2;
                    let base = if enabled { ACCENT } else { 0x00636261 };
                    rounded(
                        dc,
                        rect(x - s(13), y - s(8), x + s(13), y + s(8)),
                        s(16),
                        base,
                        if enabled { base } else { 0x00808080 },
                    );
                    let (knob, tint, radius) = if enabled {
                        (x + s(5), BLUE, s(6))
                    } else {
                        (x - s(5), 0x00999898, s(4))
                    };
                    rounded(
                        dc,
                        rect(knob - radius, y - radius, knob + radius, y + radius),
                        radius * 2,
                        tint,
                        tint,
                    );
                }
                Control::Link(_) => glyph::draw(
                    dc,
                    Glyph::Arrow,
                    card.right - s(28),
                    area.top + height / 2,
                    s(16),
                    SUBTEXT,
                ),
                Control::Button(label, _) => {
                    self.button(dc, theme, label, area, area.top + height / 2)
                }
                Control::Entry(label, ..) => {
                    self.button(dc, theme, label, area, area.top + height / 2)
                }
                Control::ImportCheck(_, available, checked) => {
                    let x = card.left + s(29);
                    let y = area.top + height / 2;
                    let border = if available { ACCENT } else { LINE };
                    rounded(
                        dc,
                        rect(x - s(8), y - s(8), x + s(8), y + s(8)),
                        s(4),
                        if checked { ACCENT } else { CARD },
                        border,
                    );
                    if checked {
                        glyph::draw(dc, Glyph::Check, x, y, s(13), BLUE);
                    }
                }
                Control::ImportActions(enabled) => {
                    let y = area.top + height / 2;
                    let cancel = rect(area.left, area.top, area.right - s(83), area.bottom);
                    self.button(dc, theme, "Cancel", cancel, y);
                    if enabled {
                        let button = rect(
                            area.right - s(100),
                            y - s(18),
                            area.right - s(20),
                            y + s(18),
                        );
                        rounded(dc, button, s(12), ACCENT, ACCENT);
                        theme.text(dc, "Import", button, BLUE, theme.tab, DT_CENTER);
                    } else {
                        theme.text(
                            dc,
                            "Import",
                            rect(
                                area.right - s(95),
                                area.top,
                                area.right - s(12),
                                area.bottom,
                            ),
                            0x0085807e,
                            theme.tab,
                            DT_CENTER,
                        );
                    }
                }
                Control::SearchChoice => {
                    let y = area.bottom - s(28);
                    glyph::draw(dc, Glyph::Find, left + s(8), y, s(15), ACCENT);
                    theme.text(
                        dc,
                        app.search.engine.name(),
                        rect(left + s(27), y - s(18), right, y + s(18)),
                        TEXT,
                        theme.tab,
                        DT_LEFT,
                    );
                    self.button(dc, theme, "Change", area, y);
                }
                _ => {}
            }
        }
    }

    fn button(&self, dc: HDC, theme: &Theme, label: &str, area: RECT, y: i32) {
        let s = |n| self.s(n);
        let button = rect(
            area.right - s(100),
            y - s(18),
            area.right - s(20),
            y + s(18),
        );
        rounded(dc, button, s(14), CARD, 0x00787471);
        theme.text(dc, label, button, ACCENT, theme.tab, DT_CENTER);
    }

    fn draw_layouts(&self, dc: HDC, app: &App, area: RECT) {
        let s = |n| self.s(n);
        for (tile, mode) in self.layout_cards(area).into_iter().zip(BrowserLayout::ALL) {
            let selected = app.preferences.options.layout == mode;
            let preview = rect(tile.left, tile.top, tile.right, tile.top + s(91));
            rounded(
                dc,
                preview,
                s(11),
                0x0021201f,
                if selected { ACCENT } else { LINE },
            );
            let width = (preview.right - preview.left - s(7)).max(8);
            let x = preview.left + s(4);
            let y = preview.top + s(4);
            let bar = |x, y, width| {
                rounded(
                    dc,
                    rect(x, y, x + width, y + s(8)),
                    s(6),
                    0x00797979,
                    0x00797979,
                )
            };
            match mode {
                BrowserLayout::Classic => {
                    for i in 0..3 {
                        bar(x + i * width / 4, y, width / 4 - s(2));
                    }
                    bar(x, y + s(10), width);
                }
                BrowserLayout::Dynamic => {
                    bar(x, y, width);
                    for i in 0..3 {
                        bar(x + i * width / 4, y + s(10), width / 4 - s(2));
                    }
                }
                BrowserLayout::Compact => {
                    bar(x, y, width / 3);
                    for i in 0..3 {
                        bar(x + width / 3 + s(3) + i * width / 6, y, width / 6 - s(2));
                    }
                }
                BrowserLayout::Vertical => {
                    bar(x, y, width);
                    for i in 1..4 {
                        bar(x, y + s(i * 10), width / 4);
                    }
                }
            }
            app.theme.text(
                dc,
                mode.name(),
                rect(tile.left, tile.top + s(96), tile.right, tile.top + s(123)),
                TEXT,
                app.theme.tab,
                DT_CENTER,
            );
            let center = (tile.left + tile.right) / 2;
            let y = tile.top + s(135);
            rounded(
                dc,
                rect(center - s(8), y - s(8), center + s(8), y + s(8)),
                s(16),
                CARD,
                if selected { ACCENT } else { 0x00909090 },
            );
            if selected {
                rounded(
                    dc,
                    rect(center - s(4), y - s(4), center + s(4), y + s(4)),
                    s(8),
                    ACCENT,
                    ACCENT,
                );
            }
        }
    }
}
