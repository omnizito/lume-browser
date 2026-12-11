mod branding;
mod corners;
mod customize_panel;
#[cfg(feature = "embedded-chromium")]
mod downloads_panel;
#[cfg(feature = "embedded-chromium")]
mod drag;
mod extras;
mod glyph;
#[cfg(feature = "embedded-chromium")]
mod memory_panel;
mod menus;
mod paint;
#[cfg(feature = "embedded-chromium")]
mod permissions;
mod popup;
mod prompt;
mod settings;
mod spaces;
mod suggestions;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
#[cfg(not(feature = "embedded-chromium"))]
use std::rc::Rc;
use std::time::{Duration, Instant};

#[cfg(not(feature = "embedded-chromium"))]
use adblock::Engine;
use anyhow::{Context, Result, ensure};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{
        Dwm::{
            DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            DwmSetWindowAttribute,
        },
        Gdi::*,
    },
    System::{Com::CoTaskMemFree, LibraryLoader::GetModuleHandleW},
    UI::{
        Controls::*, HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, Shell::*,
        WindowsAndMessaging::*,
    },
};
#[cfg(not(feature = "embedded-chromium"))]
use wry::{
    Rect, WebContext,
    dpi::{PhysicalPosition, PhysicalSize},
};

#[cfg(feature = "embedded-chromium")]
use crate::chromium_windows::{Page, Rect, navigate};
use crate::{
    address::{interpret_address, web_url},
    address_suggestions::{Kind as SuggestionKind, add_open_tabs, has_matches},
    import_data::{self, Collections, Selection, Source, SourceKind, Store},
    preferences::{BrowserLayout, Options, Preferences, Switch},
    search::{SearchEngine, SearchPreference},
    shortcuts::{Shortcut, Shortcuts},
};
#[cfg(not(feature = "embedded-chromium"))]
use crate::{
    blocking::filter_engine,
    browser::{Page, PageMenu, navigate},
};
use settings::Section as SettingsSection;

const APP_EVENT: u32 = WM_APP + 1;
const DEFERRED_EVENTS_TIMER: usize = 1;
const CAPTION_HOVER_TIMER: usize = 2;
const SEARCH_FOCUS_TIMER: usize = 3;
const TAB_OPEN_TIMER: usize = 4;
#[cfg(feature = "embedded-chromium")]
const CHROMIUM_TIMER: usize = 5;
#[cfg(feature = "embedded-chromium")]
const MEMORY_TIMER: usize = 6;
#[cfg(feature = "embedded-chromium")]
const DOWNLOADS_TIMER: usize = 7;
#[cfg(feature = "embedded-chromium")]
const SUSPEND_TIMER: usize = 8;
const CLOSED_TAB_LIMIT: usize = 25;
const TAB_OPEN_DURATION: Duration = Duration::from_millis(150);
const SETTINGS_URL: &str = "lume://settings";
const ADDRESS_EDIT: usize = 1;
const SHORTCUT_NAME_EDIT: usize = 2;
const SHORTCUT_URL_EDIT: usize = 3;
const SETTINGS_SEARCH_EDIT: usize = 4;
const FIND_EDIT: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KeyCommand {
    Address,
    New,
    Close,
    Next,
    Previous,
    Back,
    Forward,
    Reload,
    Go,
    NextSuggestion,
    PreviousSuggestion,
    SaveShortcut,
    NextShortcutField,
    Settings,
    SearchSettings,
    Menu,
    FullScreen,
    Downloads,
    Print,
    NewWindow,
    PrivateWindow,
    History,
    ClearData,
    FocusContent,
    Escape,
    Find,
    FindNext,
    FindPrevious,
    ReopenTab,
    DevTools,
    Bookmark,
    Bookmarks,
    TabSearch,
}

pub enum Event {
    Key(KeyCommand),
    #[cfg(not(feature = "embedded-chromium"))]
    Refresh(u64),
    Open(String),
    Navigate(String),
    AddressFocus(bool),
    AddressChanged,
    FindChanged,
    PickSuggestion(usize),
    SettingsFocus,
    Resize,
    SettingsQuery,
    DataCleared(Result<(), String>),
    #[cfg(not(feature = "embedded-chromium"))]
    PageMenu(u64, PageMenu),
}

thread_local! {
    static UPDATING_ADDRESS: Cell<bool> = const { Cell::new(false) };
    static EVENTS: RefCell<BTreeMap<usize, VecDeque<Event>>> = const { RefCell::new(BTreeMap::new()) };
    static WINDOWS: RefCell<BTreeMap<usize, Box<RefCell<App>>>> = const { RefCell::new(BTreeMap::new()) };
}

pub fn post(hwnd: HWND, event: Event) {
    EVENTS.with_borrow_mut(|events| {
        let queue = events.entry(hwnd as usize).or_default();
        if matches!(event, Event::AddressChanged)
            && matches!(queue.back(), Some(Event::AddressChanged))
        {
            return;
        }
        #[cfg(not(feature = "embedded-chromium"))]
        if let Event::Refresh(id) = event
            && queue
                .iter()
                .any(|item| matches!(item, Event::Refresh(queued) if *queued == id))
        {
            return;
        }
        let notify = queue.is_empty();
        queue.push_back(event);
        if notify {
            unsafe { PostMessageW(hwnd, APP_EVENT, 0, 0) };
        }
    });
}

pub fn shortcut(key: u32) -> Option<KeyCommand> {
    let down = |key| unsafe { GetKeyState(i32::from(key)) < 0 };
    key_command(key as u16, down(VK_CONTROL), down(VK_MENU), down(VK_SHIFT))
}

fn key_command(key: u16, control: bool, alt: bool, shift: bool) -> Option<KeyCommand> {
    match (control, alt, key) {
        (true, false, 0x4C) => Some(KeyCommand::Address),
        (true, false, 0x54) if shift => Some(KeyCommand::ReopenTab),
        (true, false, 0x44) => Some(KeyCommand::Bookmark),
        (true, false, 0x4F) if shift => Some(KeyCommand::Bookmarks),
        (true, false, 0x41) if shift => Some(KeyCommand::TabSearch),
        (true, false, 0x54) => Some(KeyCommand::New),
        (false, false, VK_F12) => Some(KeyCommand::DevTools),
        (true, false, 0x4E) if shift => Some(KeyCommand::PrivateWindow),
        (true, false, 0x4E) => Some(KeyCommand::NewWindow),
        (true, false, 0x4A) => Some(KeyCommand::Downloads),
        (true, false, 0x48) => Some(KeyCommand::History),
        (true, false, 0x50) => Some(KeyCommand::Print),
        (true, false, 0x46) => Some(KeyCommand::Find),
        (false, false, 0x72) if shift => Some(KeyCommand::FindPrevious),
        (false, false, 0x72) => Some(KeyCommand::FindNext),
        (true, false, VK_DELETE) if shift => Some(KeyCommand::ClearData),
        (false, true, 0x46) => Some(KeyCommand::Menu),
        (false, false, VK_F11) => Some(KeyCommand::FullScreen),
        (true, false, 0x57) => Some(KeyCommand::Close),
        (true, false, VK_OEM_COMMA) => Some(KeyCommand::Settings),
        (true, false, 0x52) | (false, false, VK_F5) => Some(KeyCommand::Reload),
        (true, false, VK_TAB) if shift => Some(KeyCommand::Previous),
        (true, false, VK_TAB) => Some(KeyCommand::Next),
        (false, true, VK_LEFT) => Some(KeyCommand::Back),
        (false, true, VK_RIGHT) => Some(KeyCommand::Forward),
        _ => None,
    }
}

struct HistoryEntry {
    name: String,
    url: String,
}

struct Tab {
    id: u64,
    title: String,
    url: String,
    page: Option<Page>,
    split: Option<Page>,
    split_url: Option<String>,
    protection: bool,
    settings: bool,
    address_draft: String,
    pinned: bool,
    /// When the tab was last selected, for automatic suspension.
    last_active: Instant,
}

impl Tab {
    fn new(id: u64) -> Self {
        Self {
            id,
            title: "New tab".into(),
            url: String::new(),
            page: None,
            split: None,
            split_url: None,
            protection: true,
            settings: false,
            address_draft: String::new(),
            pinned: false,
            last_active: Instant::now(),
        }
    }

    fn is_blank(&self) -> bool {
        !self.settings && self.page.is_none() && self.url.is_empty()
    }
}

struct App {
    #[cfg(feature = "embedded-chromium")]
    memory_request: Option<memory_panel::Request>,
    #[cfg(feature = "embedded-chromium")]
    tab_drag: Option<drag::TabDrag>,
    caption_hover: Option<usize>,
    hovered_tab: Option<u64>,
    hovered_toolbar_button: Option<usize>,
    hovered_bookmark: Option<usize>,
    opening_tab: Option<(u64, Instant)>,
    caption_opacity: [u8; 3],
    settings_focus_opacity: u8,
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    workspaces: crate::workspaces::Store,
    workspace: Option<String>,
    address_action: Option<crate::workspaces::AddressAction>,
    window: HWND,
    address: HWND,
    shortcut_name: HWND,
    shortcut_url: HWND,
    settings_search: HWND,
    find_edit: HWND,
    /// Id of the tab whose page currently shows the find bar.
    find_tab: Option<u64>,
    /// `(total matches, active match)` of the current in-page search.
    find_result: (u32, u32),
    search: SearchPreference,
    preferences: Preferences,
    shortcuts: Shortcuts,
    popular_shortcuts: Vec<Shortcut>,
    customization_open: bool,
    customization_scroll: i32,
    customization_focus: Option<usize>,
    wallpaper: Option<paint::Raster>,
    editing_shortcut: bool,
    settings_section: SettingsSection,
    settings_scroll: i32,
    settings_nav_scroll: i32,
    settings_query: String,
    history: Vec<HistoryEntry>,
    /// Addresses of recently closed tabs, newest last.
    closed_tabs: Vec<String>,
    import_store: Store,
    recent_store: Store,
    /// Lume's saved visits, newest first, as the history page lists them.
    saved_history: Vec<import_data::Entry>,
    /// Lume's own bookmarks, oldest first.
    bookmarks: Vec<import_data::Entry>,
    /// Measured label widths for the bookmarks bar, with the DPI they were measured at.
    bookmark_widths: RefCell<(i32, Vec<i32>)>,
    suggestion_sources: Option<crate::address_suggestions::Sources>,
    inline_address: crate::address_suggestions::InlineEdit,
    suggestions: suggestions::Panel,
    imported: Collections,
    import_page: usize,
    import_sources: Vec<Source>,
    import_source: usize,
    import_selection: Selection,
    data_clear_pending: bool,
    data_clear_page: Option<Page>,
    private: bool,
    fullscreen: bool,
    restore_after_fullscreen: bool,
    #[cfg(not(feature = "embedded-chromium"))]
    context: WebContext,
    #[cfg(not(feature = "embedded-chromium"))]
    engine: Option<Rc<Engine>>,
    page_corners: Option<corners::Corners>,
    edit_positions: Cell<[[i32; 4]; 5]>,
    theme: paint::Theme,
    active_address: String,
    /// Lume's data folder.
    directory: PathBuf,
    #[cfg(feature = "embedded-chromium")]
    update_fetch: Option<crate::chromium::Fetch>,
    #[cfg(feature = "embedded-chromium")]
    update_forced: bool,
    /// A newer Lume release, when a check found one.
    update_version: Option<String>,
    /// Zoom shown in the address bar, so a change can make room for it.
    zoom_shown: Cell<Option<u32>>,
}

impl App {
    fn new(window: HWND) -> Result<Self> {
        let profile =
            std::env::var_os("LOCALAPPDATA").context("The LocalAppData folder is unavailable")?;
        let directory = std::path::PathBuf::from(profile).join("LumeBrowser");
        let profile = directory.join("Profile");
        std::fs::create_dir_all(&profile).context("Could not create the Lume profile")?;
        let theme = paint::Theme::new(window);
        let address = create_edit(
            window,
            ADDRESS_EDIT,
            theme.search,
            "Search or enter an address",
        )?;
        let shortcut_name = create_edit(window, SHORTCUT_NAME_EDIT, theme.normal, "Name")?;
        let shortcut_url = create_edit(window, SHORTCUT_URL_EDIT, theme.normal, "URL")?;
        let settings_search =
            create_edit(window, SETTINGS_SEARCH_EDIT, theme.tab, "Search settings")?;
        let find_edit = create_edit(window, FIND_EDIT, theme.tab, "Find in page")?;
        let preferences = Preferences::load(&directory);
        let private = std::env::args().skip(1).any(|arg| arg == "--private");
        if !private {
            // Private windows remember no site permissions: every request asks again.
            crate::site_permissions::configure(&directory);
            crate::site_settings::configure(&directory);
            crate::passwords::configure(&directory);
        }
        // Extensions need Chromium's Chrome style, chosen before the first tab exists.
        #[cfg(feature = "embedded-chromium")]
        crate::chromium::set_extensions(preferences.options.enabled(Switch::Extensions));
        let recent_store = Store::recent(&directory);
        let popular_shortcuts = if !private && preferences.options.new_tab.most_visited {
            Shortcuts::most_visited(&recent_store)
        } else {
            Vec::new()
        };
        let wallpaper = if private {
            None
        } else {
            crate::customize::read_wallpaper(&preferences.wallpaper_path())
                .ok()
                .and_then(|bytes| paint::Raster::from_bytes(&bytes))
        };
        if let Some(image) = &wallpaper {
            let color = crate::customize::wallpaper_color(&preferences.wallpaper_path(), || {
                image.dominant_color()
            });
            paint::set_wallpaper_color(window, color);
        }
        let mut tab = Tab::new(1);
        tab.protection = preferences.options.enabled(Switch::Blocking);
        Ok(Self {
            #[cfg(feature = "embedded-chromium")]
            memory_request: None,
            #[cfg(feature = "embedded-chromium")]
            tab_drag: None,
            caption_hover: None,
            hovered_tab: None,
            hovered_toolbar_button: None,
            hovered_bookmark: None,
            opening_tab: None,
            caption_opacity: [0; 3],
            settings_focus_opacity: 0,
            tabs: vec![tab],
            active: 0,
            next_id: 2,
            workspaces: crate::workspaces::Store::new(&directory),
            workspace: None,
            address_action: None,
            window,
            address,
            shortcut_name,
            shortcut_url,
            settings_search,
            find_edit,
            find_tab: None,
            find_result: (0, 0),
            search: SearchPreference::load(&directory),
            preferences,
            shortcuts: Shortcuts::load(&directory),
            popular_shortcuts,
            customization_open: false,
            customization_scroll: 0,
            customization_focus: None,
            wallpaper,
            editing_shortcut: false,
            settings_section: SettingsSection::Appearance,
            settings_scroll: 0,
            settings_nav_scroll: 0,
            settings_query: String::new(),
            history: Vec::new(),
            closed_tabs: Vec::new(),
            page_corners: corners::Corners::new(window),
            edit_positions: Cell::new([[0; 4]; 5]),
            import_store: Store::new(&directory),
            saved_history: if private {
                Vec::new()
            } else {
                recent_store
                    .load()
                    .map(|saved| saved.history)
                    .unwrap_or_default()
            },
            bookmarks: if private {
                Vec::new()
            } else {
                recent_store
                    .load()
                    .map(|saved| saved.bookmarks)
                    .unwrap_or_default()
            },
            bookmark_widths: RefCell::default(),
            recent_store,
            suggestion_sources: None,
            inline_address: crate::address_suggestions::InlineEdit::default(),
            suggestions: suggestions::Panel::new(window),
            imported: Collections::default(),
            import_page: 0,
            import_sources: Vec::new(),
            import_source: 0,
            import_selection: Selection::default(),
            data_clear_pending: false,
            data_clear_page: None,
            private,
            fullscreen: false,
            restore_after_fullscreen: false,
            #[cfg(not(feature = "embedded-chromium"))]
            context: WebContext::new(Some(profile)),
            #[cfg(not(feature = "embedded-chromium"))]
            engine: None,
            theme,
            active_address: String::new(),
            #[cfg(feature = "embedded-chromium")]
            update_fetch: None,
            #[cfg(feature = "embedded-chromium")]
            update_forced: false,
            update_version: if private {
                None
            } else {
                crate::updates::known(&directory)
            },
            zoom_shown: Cell::new(None),
            directory,
        })
    }

    fn layout(&self) -> paint::Layout {
        paint::Layout::new(
            self.window,
            self.theme.dpi,
            self.tabs.len(),
            self.pinned_count(),
            self.active,
            if self.shortcuts.visible && !self.private {
                let count = self.home_shortcuts().len();
                count
                    + usize::from(
                        !self.preferences.options.new_tab.most_visited && count < Shortcuts::LIMIT,
                    )
            } else {
                0
            },
            &self.preferences.options,
            self.fullscreen && self.tabs[self.active].page.is_some(),
            self.customization_open && self.tabs[self.active].is_blank() && !self.private,
            self.find_visible(),
            (self.preferences.options.enabled(Switch::BookmarksBar) && !self.private)
                .then(|| self.bookmark_widths())
                .as_deref(),
        )
    }

    fn bookmark_widths(&self) -> Vec<i32> {
        let mut cache = self.bookmark_widths.borrow_mut();
        let items = self.bar_items();
        if cache.0 != self.theme.dpi || cache.1.len() != items.len() {
            *cache = (
                self.theme.dpi,
                items
                    .iter()
                    .map(|(label, _)| self.theme.text_width(label))
                    .collect(),
            );
        }
        cache.1.clone()
    }

    fn is_bookmarked(&self, url: &str) -> bool {
        web_url(url).is_some_and(|url| self.bookmarks.iter().any(|entry| entry.url == url.as_str()))
    }

    /// Bookmarks the current page, or removes its bookmark.
    fn toggle_bookmark(&mut self) -> Result<()> {
        let tab = &self.tabs[self.active];
        if self.private || tab.settings || web_url(&tab.url).is_none() {
            return Ok(());
        }
        let url = tab.url.clone();
        let (saved, bookmarked) = self.recent_store.toggle_bookmark(&url, &tab.title)?;
        if !bookmarked && let Some(url) = web_url(&url) {
            crate::sync::record_removal(&self.directory, url.as_str());
        }
        self.bookmarks_changed(saved.bookmarks);
        Ok(())
    }

    fn set_bookmarks(&mut self, bookmarks: Vec<import_data::Entry>) {
        self.bookmarks = bookmarks;
        self.bookmark_widths.take();
        self.hovered_bookmark = None;
        self.suggestion_sources = None;
        self.resize();
        self.repaint();
    }

    fn open_bookmark(&mut self, index: usize) -> Result<()> {
        if let Some(entry) = self.bookmarks.get(index) {
            let url = entry.url.clone();
            self.load(&url)?;
        }
        Ok(())
    }

    fn set_bookmark_hover(&mut self, bookmark: Option<usize>) {
        if self.hovered_bookmark != bookmark {
            self.hovered_bookmark = bookmark;
            let bar = self.layout().bookmarks_bar;
            unsafe { InvalidateRect(self.window, &bar, 0) };
        }
    }

    fn find_visible(&self) -> bool {
        let tab = &self.tabs[self.active];
        self.find_tab == Some(tab.id) && tab.page.is_some() && !self.fullscreen
    }

    fn home_shortcuts(&self) -> &[Shortcut] {
        if self.preferences.options.new_tab.most_visited {
            &self.popular_shortcuts
        } else {
            &self.shortcuts.entries
        }
    }

    fn refresh_popular_shortcuts(&mut self) {
        if !self.private && self.preferences.options.new_tab.most_visited {
            self.popular_shortcuts = Shortcuts::most_visited(&self.recent_store);
        }
    }

    fn resize(&self) {
        let layout = self.layout();
        let zoom = self.zoom_percent();
        self.zoom_shown.set(zoom);
        let mut address_field = layout.address;
        if zoom.is_some() {
            address_field.right -= self.theme.s(54);
        }
        self.suggestions.place(layout.address);
        let settings = self.tabs[self.active].settings;
        let search_area = if settings {
            settings::View::new(self, layout.body).edit
        } else {
            RECT::default()
        };
        unsafe {
            let positions = [
                self.theme.address_edit_rect(address_field),
                layout.dialog_name,
                layout.dialog_url,
                search_area,
                self.theme.find_edit_rect(layout.find_field),
            ]
            .map(|area| {
                [
                    area.left,
                    area.top,
                    (area.right - area.left).max(0),
                    (area.bottom - area.top).max(0),
                ]
            });
            let old_positions = self.edit_positions.replace(positions);
            for ((control, position), previous) in [
                self.address,
                self.shortcut_name,
                self.shortcut_url,
                self.settings_search,
                self.find_edit,
            ]
            .into_iter()
            .zip(positions)
            .zip(old_positions)
            {
                if position != previous {
                    let [x, y, width, height] = position;
                    MoveWindow(control, x, y, width, height, 1);
                }
            }
            ShowWindow(
                self.address,
                if layout.fullscreen {
                    SW_HIDE
                } else {
                    SW_SHOWNA
                },
            );
            let query_visible =
                settings && (!self.settings_query.is_empty() || GetFocus() == self.settings_search);
            ShowWindow(
                self.settings_search,
                if query_visible { SW_SHOWNA } else { SW_HIDE },
            );
            ShowWindow(
                self.find_edit,
                if self.find_visible() {
                    SW_SHOWNA
                } else {
                    SW_HIDE
                },
            );
            for field in [self.shortcut_name, self.shortcut_url] {
                ShowWindow(
                    field,
                    if self.editing_shortcut && self.tabs[self.active].is_blank() {
                        SW_SHOWNA
                    } else {
                        SW_HIDE
                    },
                );
            }
        }
        self.place_active_page(&layout);
        self.repaint();
    }

    fn place_active_page(&self, layout: &paint::Layout) {
        let radius = (self.theme.frame_radius(self, layout) - 1).max(0);
        let tab = &self.tabs[self.active];
        let page = tab.page.as_ref();
        if let Some(side) = &tab.split {
            if layout.fullscreen {
                side.set_visible(false);
            } else {
                if let Some(corners) = &self.page_corners {
                    corners.hide();
                }
                let area = layout.content;
                let middle = area.left + (area.right - area.left) / 2;
                let gap = self.theme.s(3);
                let (left, left_size) =
                    web_rect(paint::rect(area.left, area.top, middle - gap, area.bottom));
                let (right, right_size) =
                    web_rect(paint::rect(middle + gap, area.top, area.right, area.bottom));
                if let Some(page) = page {
                    page.place(left, left_size, 0);
                }
                side.place(right, right_size, 0);
                if side.state.ready.get() && !side.is_visible() {
                    side.set_visible(true);
                }
                return;
            }
        }
        let ready = page.is_some_and(|page| page.state.ready.get());
        let mut fallback_radius = radius;
        if let Some(corners) = &self.page_corners {
            if radius > 0 && ready {
                if corners.show(layout.content, radius) {
                    fallback_radius = 0;
                }
            } else {
                corners.hide();
            }
        }
        if let Some(page) = page {
            let bounds = layout.content;
            page.place(
                layout.web_bounds(),
                (
                    (bounds.right - bounds.left).max(1),
                    (bounds.bottom - bounds.top).max(1),
                ),
                fallback_radius,
            );
        }
    }

    fn reveal_active_page(&self) -> bool {
        let Some(page) = self.tabs[self.active].page.as_ref() else {
            return false;
        };
        if !page.state.ready.get() || page.is_visible() {
            return false;
        }
        self.place_active_page(&self.layout());
        page.restore_memory_target();
        page.set_visible(true);
        if let Some(corners) = &self.page_corners {
            corners.raise();
        }
        page.is_visible()
    }

    fn repaint(&self) {
        unsafe { InvalidateRect(self.window, null(), 0) };
    }

    fn update_chrome_hover(&mut self, packed: LPARAM) {
        let x = packed as i16 as i32;
        let y = (packed >> 16) as i16 as i32;
        let bookmark = if self.preferences.options.enabled(Switch::BookmarksBar) {
            self.layout()
                .bookmark_items
                .iter()
                .position(|area| paint::inside(*area, x, y))
        } else {
            None
        };
        if bookmark.is_some() && self.hovered_bookmark.is_none() {
            let mut tracking = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.window,
                dwHoverTime: 0,
            };
            unsafe { TrackMouseEvent(&mut tracking) };
        }
        self.set_bookmark_hover(bookmark);
        if y >= self.theme.s(66)
            && (self.preferences.options.layout != BrowserLayout::Vertical
                || x >= self.theme.s(184))
        {
            self.set_caption_hover(None);
            self.set_tab_hover(None);
            self.set_toolbar_hover(None);
            return;
        }
        let layout = self.layout();
        let hovered = if !layout.fullscreen && y >= 0 && y < self.theme.s(33) {
            layout
                .caption
                .iter()
                .position(|area| paint::inside(*area, x, y))
        } else {
            None
        };
        let tab = if layout.fullscreen {
            None
        } else {
            layout.tab_at(x, y).map(|tab| self.tabs[tab.index].id)
        };
        let toolbar_button = (!layout.fullscreen)
            .then(|| {
                layout
                    .toolbar_buttons()
                    .iter()
                    .position(|area| paint::inside(*area, x, y))
            })
            .flatten();
        if (hovered.is_some() || tab.is_some() || toolbar_button.is_some())
            && self.caption_hover.is_none()
            && self.hovered_tab.is_none()
            && self.hovered_toolbar_button.is_none()
        {
            let mut tracking = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.window,
                dwHoverTime: 0,
            };
            unsafe { TrackMouseEvent(&mut tracking) };
        }
        self.set_caption_hover(hovered);
        self.set_tab_hover(tab);
        self.set_toolbar_hover(toolbar_button);
    }

    fn set_toolbar_hover(&mut self, button: Option<usize>) {
        if self.hovered_toolbar_button != button {
            self.hovered_toolbar_button = button;
            self.repaint();
        }
    }

    fn set_tab_hover(&mut self, tab: Option<u64>) {
        if self.hovered_tab != tab {
            self.hovered_tab = tab;
            self.repaint();
        }
    }

    fn set_caption_hover(&mut self, hovered: Option<usize>) {
        if self.caption_hover == hovered {
            return;
        }
        self.caption_hover = hovered;
        self.animate_caption();
        if unsafe { SetTimer(self.window, CAPTION_HOVER_TIMER, 15, None) } == 0 {
            for (index, opacity) in self.caption_opacity.iter_mut().enumerate() {
                *opacity = if hovered == Some(index) { 255 } else { 0 };
            }
            self.repaint();
        }
    }

    fn animate_caption(&mut self) {
        let captions = self.layout().caption;
        let mut animating = false;
        for (index, opacity) in self.caption_opacity.iter_mut().enumerate() {
            let before = *opacity;
            let hovered = self.caption_hover == Some(index);
            *opacity = if hovered {
                opacity.saturating_add(40)
            } else {
                opacity.saturating_sub(40)
            };
            if *opacity != before {
                unsafe { InvalidateRect(self.window, &captions[index], 0) };
            }
            animating |= *opacity != if hovered { 255 } else { 0 };
        }
        if !animating {
            unsafe { KillTimer(self.window, CAPTION_HOVER_TIMER) };
        }
    }

    fn client_animations_enabled() -> bool {
        let mut enabled = 0i32;
        unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut enabled as *mut i32).cast(),
                0,
            ) != 0
                && enabled != 0
        }
    }

    fn start_search_focus_transition(&mut self) {
        if !Self::client_animations_enabled()
            || unsafe { SetTimer(self.window, SEARCH_FOCUS_TIMER, 15, None) } == 0
        {
            self.animate_search_focus(true);
        }
    }

    fn tab_open_opacity(&self, id: u64) -> u8 {
        match self.opening_tab {
            Some((opening_id, start)) if opening_id == id => {
                let progress =
                    (start.elapsed().as_secs_f32() / TAB_OPEN_DURATION.as_secs_f32()).min(1.0);
                ((1.0 - (1.0 - progress).powi(3)) * 255.0).round() as u8
            }
            _ => 255,
        }
    }

    fn animate_tab_open(&mut self) {
        if self
            .opening_tab
            .is_some_and(|(_, start)| start.elapsed() >= TAB_OPEN_DURATION)
        {
            self.opening_tab = None;
            unsafe { KillTimer(self.window, TAB_OPEN_TIMER) };
        }
        self.repaint();
    }

    fn animate_search_focus(&mut self, immediate: bool) {
        let target = if unsafe { GetFocus() } == self.settings_search {
            255
        } else {
            0
        };
        self.settings_focus_opacity = if immediate {
            target
        } else if target == 255 {
            self.settings_focus_opacity.saturating_add(32)
        } else {
            self.settings_focus_opacity.saturating_sub(32)
        };
        self.repaint();
        if self.settings_focus_opacity == target {
            unsafe { KillTimer(self.window, SEARCH_FOCUS_TIMER) };
        }
    }

    fn focus_address(&self) {
        unsafe {
            SetFocus(self.address);
            SendMessageW(self.address, EM_SETSEL, 0, -1);
        }
    }

    fn focus_content(&self) {
        let tab = &self.tabs[self.active];
        if let Some(page) = tab.page.as_ref().filter(|page| page.is_visible()) {
            page.focus();
        } else if self.editing_shortcut && tab.is_blank() {
            unsafe { SetFocus(self.shortcut_name) };
        } else if tab.is_blank() {
            self.focus_address();
        } else {
            unsafe { SetFocus(self.window) };
        }
    }

    fn address_value(&self, focused: bool) -> String {
        let tab = &self.tabs[self.active];
        if tab.is_blank() {
            return tab.address_draft.clone();
        }
        if !focused
            && self.preferences.options.enabled(Switch::MinimalAddress)
            && let Some(url) = web_url(&tab.url)
        {
            let host = url.host_str().unwrap_or_default();
            let host = host.strip_prefix("www.").unwrap_or(host);
            return if let Some(port) = url.port() {
                format!("{host}:{port}")
            } else {
                host.into()
            };
        }
        tab.url.clone()
    }

    fn update_address(&mut self, force: bool) {
        if self.address_action.is_some() {
            return;
        }
        let focused = unsafe { GetFocus() == self.address };
        let value = self.address_value(focused);
        if force || (!focused && self.active_address != value) {
            edit_address_silently(|| unsafe {
                SetWindowTextW(self.address, wide(&value).as_ptr())
            });
            self.active_address = value;
        }
    }

    fn leave_active(&mut self) {
        if self.finish_address_action().is_some() {
            self.update_address(true);
        }
        self.dismiss_suggestions();
        self.editing_shortcut = false;
        let tab = &mut self.tabs[self.active];
        if tab.is_blank() {
            tab.address_draft = window_text(self.address);
        }
    }

    fn hide_page(&self, index: usize) {
        if let Some(page) = &self.tabs[index].split {
            page.set_visible(false);
        }
        if let Some(page) = &self.tabs[index].page {
            page.set_visible(false);
            #[cfg(not(feature = "embedded-chromium"))]
            if self.preferences.options.enabled(Switch::SaveMemory) {
                page.trim_if_hidden();
            }
        }
    }

    fn show_active(&mut self) {
        self.finish_address_action();
        self.dismiss_suggestions();
        self.update_address(true);
        self.update_window_title();
        self.resize();
        self.reveal_active_page();
        self.focus_content();
    }

    fn switch(&mut self, index: usize) {
        if self.active != index {
            self.end_find();
            self.leave_active();
            let previous = self.active;
            self.tabs[previous].last_active = Instant::now();
            self.active = index;
            self.tabs[index].last_active = Instant::now();
            if let Err(error) = self.load_saved_tab() {
                show_error(&format!("{error:#}"));
            }
            self.show_active();
            self.hide_page(previous);
        }
    }

    fn add_tab(&mut self) {
        self.open_tab(false);
    }

    fn show_settings(&mut self) {
        self.settings_section = SettingsSection::Appearance;
        self.open_settings_tab();
    }

    fn open_settings_tab(&mut self) {
        self.import_page = 0;
        if self.settings_section == SettingsSection::Import && !self.private {
            self.import_sources = import_data::sources();
            self.import_source = 0;
            self.import_selection = Selection::default();
        }
        if !self.private
            && matches!(
                self.settings_section,
                SettingsSection::ImportedBookmarks | SettingsSection::ImportedHistory
            )
        {
            match self.import_store.load() {
                Ok(data) => self.imported = data,
                Err(error) => show_error(&format!("{error:#}")),
            }
        }
        self.settings_scroll = 0;
        self.settings_query.clear();
        unsafe { SetWindowTextW(self.settings_search, wide("").as_ptr()) };
        if let Some(index) = self.tabs.iter().position(|tab| tab.settings) {
            self.switch(index);
            self.focus_content();
            self.repaint();
        } else {
            self.open_tab(true);
        }
        self.sync_settings_address();
        self.resize();
    }

    fn sync_settings_address(&mut self) {
        let tab = &mut self.tabs[self.active];
        if !tab.settings {
            return;
        }
        tab.url = if self.settings_section == SettingsSection::Appearance {
            SETTINGS_URL.into()
        } else {
            format!("{SETTINGS_URL}/{}", self.settings_section.path())
        };
        tab.title = if self.settings_section == SettingsSection::Appearance {
            "Settings".into()
        } else if self.settings_section == SettingsSection::History {
            "History".into()
        } else {
            format!("Settings – {}", self.settings_section.title())
        };
        self.update_address(true);
        self.update_window_title();
    }

    fn open_tab(&mut self, settings: bool) {
        self.leave_active();
        let previous = self.active;
        self.active = self.tabs.len();
        let mut tab = Tab::new(self.next_id);
        tab.protection = self.preferences.options.enabled(Switch::Blocking);
        if settings {
            tab.settings = true;
            tab.title = "Settings".into();
            tab.url = SETTINGS_URL.into();
        }
        if Self::client_animations_enabled()
            && unsafe { SetTimer(self.window, TAB_OPEN_TIMER, 15, None) } != 0
        {
            self.opening_tab = Some((tab.id, Instant::now()));
        }
        self.tabs.push(tab);
        self.next_id += 1;
        self.show_active();
        self.hide_page(previous);
    }

    fn close_tab(&mut self, index: usize) {
        if self.tabs.len() == 1 {
            unsafe { PostMessageW(self.window, WM_CLOSE, 0, 0) };
            return;
        }
        self.remember_closed_tab(index);
        if index == self.active {
            self.end_find();
            self.editing_shortcut = false;
            let previous = self.tabs.remove(index);
            self.active = self.active.min(self.tabs.len() - 1);
            if let Err(error) = self.load_saved_tab() {
                show_error(&format!("{error:#}"));
            }
            self.show_active();
            drop(previous);
        } else {
            self.tabs.remove(index);
            if index < self.active {
                self.active -= 1;
            }
            self.repaint();
        }
    }

    /// Keeps the address of a web page being closed so Ctrl+Shift+T can bring it back.
    fn remember_closed_tab(&mut self, index: usize) {
        let tab = &self.tabs[index];
        let address = tab
            .page
            .as_ref()
            .map_or_else(|| tab.url.clone(), |page| page.source());
        if let Some(url) = web_url(&address) {
            self.closed_tabs.push(url.into());
            if self.closed_tabs.len() > CLOSED_TAB_LIMIT {
                self.closed_tabs.remove(0);
            }
        }
    }

    fn reopen_closed_tab(&mut self) -> Result<()> {
        let Some(url) = self.closed_tabs.pop() else {
            return Ok(());
        };
        self.add_tab();
        self.load(&url)
    }

    fn load(&mut self, url: &str) -> Result<()> {
        self.editing_shortcut = false;
        if self.tabs[self.active].settings {
            self.add_tab();
        }
        self.navigate_primary(url)?;
        self.show_active();
        Ok(())
    }

    fn navigate_primary(&mut self, url: &str) -> Result<()> {
        let bounds = self.layout().web_bounds();
        if self.tabs[self.active].page.is_none() {
            let tab = &self.tabs[self.active];
            let page = self.new_page(tab.id, bounds, tab.protection)?;
            self.tabs[self.active].page = Some(page);
        }
        let tab = &mut self.tabs[self.active];
        if let Some(page) = &tab.page {
            navigate(page, url)?;
            tab.url = url.to_owned();
            if let Some(url) = web_url(url) {
                tab.title = url.host_str().unwrap_or("Lume").to_owned();
            }
        }
        Ok(())
    }

    fn new_page(&mut self, id: u64, bounds: Rect, protection: bool) -> Result<Page> {
        #[cfg(not(feature = "embedded-chromium"))]
        {
            let engine = Rc::clone(self.engine.get_or_insert_with(|| Rc::new(filter_engine())));
            Page::create(
                self.window,
                id,
                bounds,
                &mut self.context,
                engine,
                protection,
                self.private,
            )
        }
        #[cfg(feature = "embedded-chromium")]
        {
            let _ = id;
            Page::create(self.window, bounds, protection)
        }
    }

    #[cfg(feature = "embedded-chromium")]
    fn poll_chromium(&mut self) -> Result<()> {
        use crate::chromium::Event;
        use cef::sys::cef_event_flags_t as Flags;
        if let Some(url) = crate::chromium::take_relaunch() {
            unsafe {
                if IsIconic(self.window) != 0 {
                    ShowWindow(self.window, SW_RESTORE);
                }
                SetForegroundWindow(self.window);
            }
            if let Some(url) = url {
                self.event(self::Event::Open(url))?;
            }
        }
        self.poll_find();
        self.poll_update();
        let active = self.tabs[self.active].id;
        let events: Vec<_> = self
            .tabs
            .iter()
            .flat_map(|tab| {
                [(false, tab.page.as_ref()), (true, tab.split.as_ref())]
                    .into_iter()
                    .filter_map(move |(split, page)| page.map(|page| (tab.id, split, page.poll())))
            })
            .collect();
        for (id, split, items) in events {
            for item in items {
                match item {
                    Event::Changed if split => {
                        if id == self.tabs[self.active].id {
                            self.place_active_page(&self.layout());
                        }
                    }
                    Event::Changed => self.refresh(id),
                    Event::SiteIconChanged => {
                        self.suggestions.invalidate();
                        unsafe { InvalidateRect(self.window, &self.layout().address, 0) };
                    }
                    Event::Open(url) => self.event(self::Event::Open(url))?,
                    Event::Permission(request) => self.ask_permission(request),
                    Event::ContextMenu(menu) => {
                        let page = self.tabs.iter().find(|tab| tab.id == id).and_then(|tab| {
                            if split {
                                tab.split.as_ref()
                            } else {
                                tab.page.as_ref()
                            }
                        });
                        match page {
                            Some(page) => self.show_context_menu(menu, page),
                            None => crate::chromium::answer_context_menu(menu, None),
                        }
                    }
                    Event::Copy(text) => self.copy_text(&text)?,
                    Event::Search(text) => {
                        let url = self.search.engine.url(&text);
                        self.add_tab();
                        self.load(url.as_str())?;
                    }
                    Event::Shortcut { key, modifiers } if id == active => {
                        if let Some(command) = key_command(
                            key as u16,
                            modifiers & Flags::EVENTFLAG_CONTROL_DOWN.0 as u32 != 0,
                            modifiers & Flags::EVENTFLAG_ALT_DOWN.0 as u32 != 0,
                            modifiers & Flags::EVENTFLAG_SHIFT_DOWN.0 as u32 != 0,
                        ) {
                            if split
                                && matches!(
                                    command,
                                    KeyCommand::Back | KeyCommand::Forward | KeyCommand::Reload
                                )
                            {
                                if let Some(page) = &self.tabs[self.active].split {
                                    match command {
                                        KeyCommand::Back => page.back(),
                                        KeyCommand::Forward => page.forward(),
                                        _ => page.reload(),
                                    }
                                }
                            } else {
                                self.key(command)?;
                            }
                        }
                    }
                    Event::Shortcut { .. } => {}
                    Event::InsecureFallback(url) => self.insecure_fallback(id, split, url)?,
                    Event::Notice(text) => self.notice(&text),
                    Event::Password {
                        origin,
                        username,
                        password,
                    } => self.offer_password(origin, username, password)?,
                }
            }
        }
        Ok(())
    }

    fn refresh(&mut self, id: u64) {
        if id == 0 {
            self.place_active_page(&self.layout());
            return;
        }
        let mut recorded_visit = false;
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id)
            && let Some(page) = &tab.page
        {
            let source = page.source();
            if let Some(url) = web_url(&source) {
                tab.url = source;
                let title = page.title();
                tab.title = if title.trim().is_empty() {
                    url.host_str().unwrap_or("Lume").into()
                } else {
                    title
                };
                if !self.private && !page.state.loading.get() {
                    if let Some(last) = self.history.last_mut().filter(|last| last.url == tab.url) {
                        if last.name != tab.title {
                            last.name.clone_from(&tab.title);
                            let _ = self.recent_store.rename_visit(&tab.url, &tab.title);
                            if let Some(saved) = self
                                .saved_history
                                .iter_mut()
                                .find(|entry| entry.url == tab.url)
                            {
                                saved.name.clone_from(&tab.title);
                            }
                        }
                    } else {
                        if let Ok(Some(saved)) =
                            self.recent_store.record_visit(&tab.url, &tab.title)
                        {
                            self.saved_history = saved.history;
                            recorded_visit = true;
                        }
                        self.history.push(HistoryEntry {
                            name: tab.title.clone(),
                            url: tab.url.clone(),
                        });
                        if self.history.len() > 40 {
                            self.history.remove(0);
                        }
                    }
                }
            }
        }
        if recorded_visit {
            self.refresh_popular_shortcuts();
        }
        self.update_address(false);
        self.update_window_title();
        if self.tabs[self.active].id == id && self.zoom_percent() != self.zoom_shown.get() {
            self.resize();
        }
        if self.tabs[self.active].id == id
            && self.reveal_active_page()
            && unsafe { GetFocus() } == self.window
        {
            self.focus_content();
        }
        self.repaint();
    }

    fn update_window_title(&self) {
        let tab = &self.tabs[self.active];
        let title = if !tab.is_blank() {
            format!("{} — Lume", tab.title)
        } else {
            if self.private {
                "Lume — Private browsing".into()
            } else {
                "Lume".into()
            }
        };
        let title = self
            .workspace
            .as_ref()
            .map_or_else(|| title.clone(), |name| format!("{title} — {name}"));
        if window_text(self.window) != title {
            unsafe { SetWindowTextW(self.window, wide(&title).as_ptr()) };
        }
    }

    fn toggle_protection(&mut self) {
        let tab = &mut self.tabs[self.active];
        tab.protection = !tab.protection;
        if let Some(page) = &tab.page {
            page.set_protection(tab.protection);
            page.reload();
        }
        if let Some(page) = &tab.split {
            page.set_protection(tab.protection);
            page.reload();
        }
        self.repaint();
    }

    fn key(&mut self, command: KeyCommand) -> Result<()> {
        let tab = &self.tabs[self.active];
        match command {
            KeyCommand::Address => self.focus_address(),
            KeyCommand::New => self.add_tab(),
            KeyCommand::Settings => self.show_settings(),
            KeyCommand::SearchSettings => {
                if let Some(action) = settings::View::new(self, self.layout().body).first_result() {
                    self.settings_action(action, self.layout().body)?;
                }
            }
            KeyCommand::Menu => self.show_main_menu(self.layout().menu)?,
            KeyCommand::FullScreen => self.toggle_fullscreen(),
            KeyCommand::Downloads => self.show_downloads()?,
            KeyCommand::Print => {
                if let Some(page) = &tab.page {
                    page.print()?;
                }
            }
            KeyCommand::Find => self.open_find(),
            KeyCommand::FindNext => self.find_step(true),
            KeyCommand::FindPrevious => self.find_step(false),
            KeyCommand::NewWindow => self.new_window(self.private)?,
            KeyCommand::PrivateWindow => self.new_window(true)?,
            KeyCommand::History => {
                self.settings_section = SettingsSection::History;
                self.open_settings_tab();
            }
            KeyCommand::ClearData => self.clear_browsing_data()?,
            KeyCommand::ReopenTab => self.reopen_closed_tab()?,
            KeyCommand::Bookmark => self.toggle_bookmark()?,
            KeyCommand::TabSearch => self.start_tab_search(),
            KeyCommand::Bookmarks => {
                self.settings_section = SettingsSection::Bookmarks;
                self.open_settings_tab();
            }
            KeyCommand::DevTools => {
                if let Some(page) = &tab.page {
                    page.toggle_dev_tools();
                }
            }
            KeyCommand::FocusContent => {
                if self.inline_suffix_selected() {
                    let (_, end) = edit_selection(self.address);
                    unsafe { SendMessageW(self.address, EM_SETSEL, end, end as LPARAM) };
                } else {
                    self.focus_content();
                }
            }
            KeyCommand::Close => self.close_tab(self.active),
            KeyCommand::Next => self.switch((self.active + 1) % self.tabs.len()),
            KeyCommand::Previous => {
                self.switch((self.active + self.tabs.len() - 1) % self.tabs.len())
            }
            KeyCommand::Back | KeyCommand::Forward | KeyCommand::Reload => {
                if let Some(page) = &tab.page {
                    match command {
                        KeyCommand::Back => page.back(),
                        KeyCommand::Forward => page.forward(),
                        _ => page.reload(),
                    }
                }
            }
            KeyCommand::Go => {
                let input = window_text(self.address);
                if let Some(action) = self.finish_address_action() {
                    self.update_address(true);
                    return self.submit_address_action(action, &input);
                }
                if let Some((kind, url)) = self.suggestions.target(None) {
                    self.open_address_suggestion(kind, &url)?;
                } else if self.in_tab_search() {
                    // Enter in tab search takes the best match, never a web search.
                    if let Some((kind, url)) = self.suggestions.target(Some(0)) {
                        self.open_address_suggestion(kind, &url)?;
                    }
                } else if let Some(url) = self.inline_address.target(&input) {
                    self.load(&url)?;
                } else {
                    self.dismiss_suggestions();
                    self.submit(input)?;
                }
            }
            KeyCommand::NextSuggestion => self.suggestions.step(true),
            KeyCommand::PreviousSuggestion => self.suggestions.step(false),
            KeyCommand::SaveShortcut => self.save_shortcut()?,
            KeyCommand::NextShortcutField => unsafe {
                SetFocus(if GetFocus() == self.shortcut_name {
                    self.shortcut_url
                } else {
                    self.shortcut_name
                });
            },
            KeyCommand::Escape => {
                if self.find_visible() && unsafe { GetFocus() == self.find_edit } {
                    self.close_find();
                    return Ok(());
                }
                if self.finish_address_action().is_some() {
                    self.update_address(true);
                    return Ok(());
                }
                if self.suggestions.is_open() {
                    self.dismiss_suggestions();
                    self.inline_address
                        .update(&window_text(self.address), &[], false);
                    return Ok(());
                }
                if self.fullscreen {
                    self.toggle_fullscreen();
                    return Ok(());
                }
                self.editing_shortcut = false;
                self.tabs[self.active].address_draft.clear();
                self.show_active();
            }
        }
        Ok(())
    }

    /// Shows the find bar for the active page and focuses its field.
    fn open_find(&mut self) {
        let tab = &self.tabs[self.active];
        if tab.page.is_none() || self.fullscreen {
            return;
        }
        let id = tab.id;
        let reopening = self.find_tab != Some(id);
        if reopening {
            self.end_find();
            self.find_tab = Some(id);
        }
        self.dismiss_suggestions();
        self.resize();
        unsafe {
            SetFocus(self.find_edit);
            SendMessageW(self.find_edit, EM_SETSEL, 0, -1);
        }
        if !window_text(self.find_edit).is_empty() {
            self.find_changed();
        }
    }

    /// Clears the highlights and forgets the find bar state without touching layout or focus.
    fn end_find(&mut self) {
        if self.find_tab.take().is_some() {
            for tab in &self.tabs {
                for page in [tab.page.as_ref(), tab.split.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    page.stop_find();
                }
            }
            self.find_result = (0, 0);
            unsafe { ShowWindow(self.find_edit, SW_HIDE) };
        }
    }

    fn close_find(&mut self) {
        if self.find_tab.is_some() {
            self.end_find();
            self.resize();
            self.focus_content();
        }
    }

    /// The query text changed: restart the search from the first match.
    fn find_changed(&mut self) {
        if !self.find_visible() {
            return;
        }
        let text = window_text(self.find_edit);
        if let Some(page) = &self.tabs[self.active].page {
            if text.is_empty() {
                page.stop_find();
            } else {
                page.find(&text, true, false);
            }
        }
        self.find_result = (0, 0);
        self.repaint();
    }

    fn find_step(&mut self, forward: bool) {
        if !self.find_visible() {
            if self.tabs[self.active].page.is_some() {
                self.open_find();
            }
            return;
        }
        let text = window_text(self.find_edit);
        if !text.is_empty()
            && let Some(page) = &self.tabs[self.active].page
        {
            page.find(&text, forward, true);
        }
    }

    /// Mirrors the match counter reported by Chromium into the find bar.
    fn poll_find(&mut self) {
        if !self.find_visible() {
            return;
        }
        if let Some(page) = &self.tabs[self.active].page {
            let result = page.find_result();
            if result != self.find_result {
                self.find_result = result;
                unsafe { InvalidateRect(self.window, &self.layout().find, 0) };
            }
        }
    }

    fn submit(&mut self, input: String) -> Result<()> {
        if let Some(section) = SettingsSection::from_address(&input) {
            self.settings_section = section;
            self.open_settings_tab();
        } else if let Some(url) = interpret_address(&input, self.search.engine) {
            self.load(url.as_str())?;
        }
        Ok(())
    }

    fn dismiss_suggestions(&mut self) {
        if self.inline_suffix_selected() {
            edit_address_silently(|| unsafe {
                SendMessageW(self.address, EM_REPLACESEL, 0, wide("").as_ptr() as LPARAM)
            });
        }
        self.inline_address = crate::address_suggestions::InlineEdit::default();
        self.close_suggestion_panel();
        self.suggestion_sources = None;
    }

    fn close_suggestion_panel(&self) {
        if self.suggestions.is_open() {
            self.suggestions.close();
            unsafe { InvalidateRect(self.window, &self.layout().address, 0) };
        }
    }

    fn inline_suffix_selected(&self) -> bool {
        if self.inline_address.completion.is_none() {
            return false;
        }
        let (start, end) = edit_selection(self.address);
        self.inline_address
            .selected_suffix(&window_text(self.address), start, end)
    }

    fn suggest_address(&mut self) {
        if self.address_action.is_some() {
            return;
        }
        let input = window_text(self.address);
        if unsafe { GetFocus() != self.address }
            || input == self.active_address
            || input.trim().is_empty()
        {
            self.inline_address.update(&input, &[], false);
            self.close_suggestion_panel();
            return;
        }
        let sources = self.suggestion_sources.get_or_insert_with(|| {
            if self.private {
                crate::address_suggestions::Sources::default()
            } else {
                crate::address_suggestions::Sources::load(&self.import_store, &self.recent_store)
            }
        });
        let shortcuts = if self.private {
            &[][..]
        } else {
            &self.shortcuts.entries
        };
        let mut items = sources.suggest(&input, self.search.engine, shortcuts);
        add_open_tabs(
            &mut items,
            &input,
            self.tabs
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != self.active)
                .map(|(_, tab)| (tab.title.clone(), tab.url.clone())),
        );
        let tab_search = self.tab_search_rows(&input);
        let searching_tabs = tab_search.is_some();
        if let Some(rows) = tab_search {
            items = rows;
        }
        let end = input.encode_utf16().count();
        self.inline_address.update(
            &input,
            if searching_tabs { &[] } else { &items },
            edit_selection(self.address) == (end, end),
        );
        if !has_matches(&items) {
            self.close_suggestion_panel();
            return;
        }
        if let Some(completion) = &self.inline_address.completion {
            completion.prioritize(&mut items);
            let suffix = wide(&completion.text[completion.prefix_len..]);
            edit_address_silently(|| unsafe {
                SendMessageW(self.address, EM_REPLACESEL, 0, suffix.as_ptr() as LPARAM);
                SendMessageW(
                    self.address,
                    EM_SETSEL,
                    completion.prefix_len,
                    completion.text.len() as LPARAM,
                );
            });
        }
        let anchor = self.layout().address;
        self.suggestions.show(
            anchor,
            &self.theme,
            items,
            self.inline_address.completion.is_some(),
            paint::address_surface(self.window, true),
        );
        unsafe { InvalidateRect(self.window, &anchor, 0) };
    }

    fn open_address_suggestion(&mut self, kind: SuggestionKind, url: &str) -> Result<()> {
        if kind == SuggestionKind::OpenTab
            && let Some(index) =
                self.tabs.iter().enumerate().find_map(|(index, tab)| {
                    (index != self.active && tab.url == url).then_some(index)
                })
        {
            self.switch(index);
            return Ok(());
        }
        if self.in_tab_search() {
            self.dismiss_suggestions();
            self.add_tab();
        }
        self.load(url)
    }

    fn select_engine(&mut self, engine: SearchEngine) -> Result<()> {
        self.search
            .set(engine)
            .context("Could not save the search engine")?;
        self.repaint();
        Ok(())
    }

    fn content_key(&mut self, key: u16) -> Result<bool> {
        let area = self.layout().customization;
        if area.right > area.left && !self.editing_shortcut {
            let panel = customize_panel::Panel::new(self, area);
            match key {
                VK_ESCAPE => self.change_customization(false),
                VK_TAB | VK_UP | VK_DOWN => {
                    let reverse = key == VK_UP
                        || (key == VK_TAB && unsafe { GetKeyState(VK_SHIFT as i32) } < 0);
                    let (index, scroll) = panel.step(self.customization_focus, reverse);
                    self.customization_focus = Some(index);
                    self.customization_scroll = scroll;
                    self.repaint();
                }
                VK_SPACE | VK_RETURN => {
                    if let Some((action, anchor)) =
                        panel.focused(self.customization_focus.unwrap_or(0))
                    {
                        self.customize(action, anchor)?;
                    }
                }
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if key == VK_TAB {
            self.focus_address();
            return Ok(true);
        }
        if !self.tabs[self.active].settings {
            return Ok(false);
        }
        if key == VK_RETURN || key == VK_SPACE {
            if self.settings_section == SettingsSection::Search {
                self.show_search_menu(self.layout().body)?;
            } else if self.settings_section == SettingsSection::Import
                && self.settings_query.is_empty()
            {
                self.settings_action(settings::Action::ImportSource, self.layout().body)?;
            } else {
                self.focus_settings_search();
            }
            return Ok(true);
        }
        if matches!(key, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END) {
            let view = settings::View::new(self, self.layout().body);
            let value = match key {
                VK_UP => self.settings_scroll - self.theme.s(45),
                VK_DOWN => self.settings_scroll + self.theme.s(45),
                VK_PRIOR => self.settings_scroll - self.theme.s(300),
                VK_NEXT => self.settings_scroll + self.theme.s(300),
                VK_HOME => 0,
                _ => view.max_scroll,
            };
            self.settings_scroll = value.clamp(0, view.max_scroll);
            self.repaint();
            return Ok(true);
        }
        Ok(false)
    }

    fn focus_settings_search(&self) {
        unsafe {
            ShowWindow(self.settings_search, SW_SHOWNA);
            SetFocus(self.settings_search);
        }
    }

    fn scroll_settings(&mut self, packed: LPARAM, delta: i32) {
        let layout = self.layout();
        let mut point = POINT {
            x: packed as i16 as i32,
            y: (packed >> 16) as i16 as i32,
        };
        unsafe { ScreenToClient(self.window, &mut point) };
        let step = delta * self.theme.s(105) / 120;
        if paint::inside(layout.customization, point.x, point.y) {
            let panel = customize_panel::Panel::new(self, layout.customization);
            self.customization_scroll = (panel.scroll - step).clamp(0, panel.max_scroll);
            self.repaint();
            return;
        }
        if !self.tabs[self.active].settings {
            return;
        }
        let view = settings::View::new(self, layout.body);
        if view.nav_contains(point.x, point.y) {
            self.settings_nav_scroll = (self.settings_nav_scroll.min(view.max_nav_scroll) - step)
                .clamp(0, view.max_nav_scroll);
        } else {
            self.settings_scroll =
                (self.settings_scroll.min(view.max_scroll) - step).clamp(0, view.max_scroll);
        }
        self.repaint();
    }

    fn settings_action(&mut self, action: settings::Action, anchor: RECT) -> Result<()> {
        use settings::Action;
        match action {
            Action::Section(section) => {
                self.settings_section = section;
                self.open_settings_tab();
            }
            Action::Layout(mode) => {
                let mut next = self.preferences.options.clone();
                next.layout = mode;
                self.preferences.save(next)?;
                self.resize();
            }
            Action::Toggle(Switch::Shortcuts) => self.toggle_shortcuts()?,
            Action::Toggle(option) => {
                let mut next = self.preferences.options.clone();
                next.toggle(option);
                self.preferences.save(next)?;
                if matches!(
                    option,
                    Switch::HttpsOnly | Switch::ClearOnExit | Switch::Passwords
                ) {
                    self.apply_engine_options();
                }
                if matches!(option, Switch::Extensions) {
                    self.notice("Restart Lume to turn Chrome extensions on or off.");
                }
                self.resize();
            }
            Action::SearchEngine => self.show_search_menu(anchor)?,
            Action::Engine(index) => self.select_engine(SearchEngine::ALL[index])?,
            Action::ClearData => self.clear_browsing_data()?,
            Action::ImportSource => {
                let rows = self
                    .import_sources
                    .iter()
                    .enumerate()
                    .map(|(index, source)| {
                        let glyph = if index == self.import_source {
                            glyph::Glyph::Check
                        } else {
                            glyph::Glyph::Profile
                        };
                        popup::Row::item(index as u32 + 1, &source.label, glyph, "")
                    })
                    .collect();
                let anchor = settings::View::new(self, self.layout().body).import_source_anchor();
                if let Some(popup::Choice::Item(id)) = popup::show(self.window, anchor, rows, 320) {
                    self.import_source = (id - 1) as usize;
                    self.repaint();
                }
            }
            Action::ImportItem(item) => {
                self.import_selection
                    .set(item, !self.import_selection.enabled(item));
                self.repaint();
            }
            Action::Import => self.import_browser_data()?,
            Action::ImportedPage(page) => {
                self.import_page = page;
                self.settings_scroll = 0;
                self.resize();
            }
            Action::OpenImported(bookmarks, index) => {
                let entries = if bookmarks {
                    &self.imported.bookmarks
                } else {
                    &self.imported.history
                };
                if !self.private
                    && let Some(entry) = entries.get(index)
                    && let Some(url) = web_url(&entry.url)
                {
                    self.load(url.as_str())?;
                }
            }
            Action::Downloads => self.open_target("shell:Downloads")?,
            Action::DefaultApps => self.open_target("ms-settings:defaultapps")?,
            Action::Reset => {
                if self.confirm("Reset appearance settings and the default search engine?") {
                    self.preferences.save(Options::default())?;
                    self.select_engine(SearchEngine::default())?;
                    self.resize();
                }
            }
            Action::OpenBookmark(index) => self.open_bookmark(index)?,
            Action::BookmarkMenu(index) => self.bookmark_menu(index, anchor, false)?,
            Action::CopyPassword(index) => self.copy_password(index)?,
            Action::RemovePassword(index) => self.remove_password(index)?,
            Action::AllowPasswordOffers(index) => self.allow_password_offers(index)?,
            Action::SyncFolder => self.choose_sync_folder()?,
            Action::SyncNow => {
                self.sync_now()?;
                self.repaint();
            }
            Action::SyncStop => self.stop_sync()?,
            Action::CheckUpdates => self.update_clicked(),
            Action::OpenExtensions => self.open_extensions_page()?,
            Action::ResetPermissions(index) => {
                if let Some((origin, _)) = crate::site_permissions::sites().get(index) {
                    crate::site_permissions::reset(origin)?;
                    self.resize();
                }
            }
            Action::OpenSaved(index) => {
                if let Some(entry) = self.saved_history.get(index) {
                    let url = entry.url.clone();
                    self.load(&url)?;
                }
            }
            Action::OpenHistory(index) => {
                if let Some(entry) = self.history.get(index) {
                    let url = entry.url.clone();
                    self.load(&url)?;
                }
            }
        }
        Ok(())
    }

    fn import_browser_data(&mut self) -> Result<()> {
        let Some(source) = self.import_sources.get(self.import_source) else {
            return Ok(());
        };
        let kind = source.kind;
        if self.private || !self.import_selection.any(kind) {
            return Ok(());
        }
        let source_path = match kind {
            SourceKind::Folder => self.choose_import_profile()?,
            SourceKind::Html => self.choose_bookmarks_file()?,
            _ => source.path.clone(),
        };
        let Some(path) = source_path else {
            return Ok(());
        };
        let mut selection = self.import_selection;
        if !kind.supports(import_data::Item::Search) {
            selection.set(import_data::Item::Search, false);
        }
        let (data, message) = if kind == SourceKind::Html {
            self.import_store.import_html(&path)?
        } else {
            self.import_store
                .import(&path, &mut self.search, selection)?
        };
        self.imported = data;
        self.repaint();
        unsafe {
            MessageBoxW(
                self.window,
                wide(&message).as_ptr(),
                wide("Import browser data").as_ptr(),
                MB_OK | MB_ICONINFORMATION,
            );
        }
        Ok(())
    }

    fn choose_import_profile(&self) -> Result<Option<PathBuf>> {
        choose_folder(self.window, crate::import_data::PICK_PROFILE)
    }
}

fn choose_folder(window: HWND, title: &str) -> Result<Option<PathBuf>> {
    {
        let title = wide(title);
        let mut display_name = [0; MAX_PATH as usize];
        let browse = BROWSEINFOW {
            hwndOwner: window,
            pszDisplayName: display_name.as_mut_ptr(),
            lpszTitle: title.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_EDITBOX,
            ..Default::default()
        };
        let selection = unsafe { SHBrowseForFolderW(&browse) };
        if selection.is_null() {
            return Ok(None);
        }
        let mut path = [0; MAX_PATH as usize];
        let valid = unsafe { SHGetPathFromIDListW(selection, path.as_mut_ptr()) };
        unsafe { CoTaskMemFree(selection.cast()) };
        ensure!(valid != 0, "Select a local folder");
        let end = path
            .iter()
            .position(|&value| value == 0)
            .unwrap_or(path.len());
        Ok(Some(PathBuf::from(std::ffi::OsString::from_wide(
            &path[..end],
        ))))
    }
}

impl App {
    fn choose_bookmarks_file(&self) -> Result<Option<PathBuf>> {
        self.choose_file(
            "Select a bookmarks file",
            "Bookmarks HTML files\0*.html;*.htm\0",
        )
    }

    fn choose_file(&self, title: &str, filter: &str) -> Result<Option<PathBuf>> {
        let mut path = vec![0; 32768];
        let filter = wide(filter);
        let title = wide(title);
        let mut picker = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.window,
            lpstrFile: path.as_mut_ptr(),
            nMaxFile: path.len() as u32,
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrTitle: title.as_ptr(),
            Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        if unsafe { GetOpenFileNameW(&mut picker) } == 0 {
            let error = unsafe { CommDlgExtendedError() };
            ensure!(error == 0, "Could not open the file picker ({error})");
            return Ok(None);
        }
        let end = path
            .iter()
            .position(|&value| value == 0)
            .unwrap_or(path.len());
        Ok(Some(PathBuf::from(std::ffi::OsString::from_wide(
            &path[..end],
        ))))
    }

    fn open_target(&self, target: &str) -> Result<()> {
        let result = unsafe {
            ShellExecuteW(
                self.window,
                wide("open").as_ptr(),
                wide(target).as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        ensure!(
            result as isize > 32,
            "Could not open this location in Windows"
        );
        Ok(())
    }

    fn show_downloads(&self) -> Result<()> {
        #[cfg(not(feature = "embedded-chromium"))]
        if let Some(page) = &self.tabs[self.active].page {
            return page.show_downloads();
        }
        #[cfg(feature = "embedded-chromium")]
        return self.show_downloads_panel();
        #[cfg(not(feature = "embedded-chromium"))]
        self.open_target("shell:Downloads")
    }

    fn new_window(&self, private: bool) -> Result<()> {
        #[cfg(feature = "embedded-chromium")]
        if !private {
            create_browser_window()?;
            return Ok(());
        }
        let mut command = std::process::Command::new(std::env::current_exe()?);
        if private {
            command.arg("--private");
        }
        command.spawn().context("Could not open a new window")?;
        Ok(())
    }

    fn toggle_fullscreen(&mut self) {
        if self.tabs[self.active].page.is_none() && !self.fullscreen {
            return;
        }
        self.fullscreen = !self.fullscreen;
        unsafe {
            if self.fullscreen {
                self.restore_after_fullscreen = IsZoomed(self.window) == 0;
                ShowWindow(self.window, SW_MAXIMIZE);
            } else if self.restore_after_fullscreen {
                ShowWindow(self.window, SW_RESTORE);
            }
        }
        self.resize();
        self.focus_content();
    }

    fn confirm(&self, question: &str) -> bool {
        unsafe {
            MessageBoxW(
                self.window,
                wide(question).as_ptr(),
                wide("Lume").as_ptr(),
                MB_OKCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2,
            ) == IDOK
        }
    }

    fn clear_browsing_data(&mut self) -> Result<()> {
        if self.data_clear_pending {
            return Ok(());
        }
        let question = if self.private {
            "Clear this session's history and the current profile's cookies and site data?"
        } else {
            "Clear session history, imported history, cookies, and site data?"
        };
        if !self.confirm(question) {
            return Ok(());
        }
        #[cfg(feature = "embedded-chromium")]
        crate::site_icons::clear();
        if let Some(page) = self.tabs.iter().find_map(|tab| tab.page.as_ref()) {
            page.clear_browsing_data(self.window)?;
        } else {
            let page = self.new_page(0, self.layout().web_bounds(), true)?;
            page.clear_browsing_data(self.window)?;
            self.data_clear_page = Some(page);
        }
        self.data_clear_pending = true;
        Ok(())
    }

    fn show_search_menu(&mut self, area: RECT) -> Result<()> {
        let engines = SearchEngine::ALL;
        let options: Vec<_> = engines
            .iter()
            .enumerate()
            .map(|(index, engine)| {
                let icon = if self.search.engine == *engine {
                    glyph::Glyph::Check
                } else {
                    glyph::Glyph::Find
                };
                popup::Row::item(index as u32, engine.name(), icon, "")
            })
            .collect();
        let font = self.tabs[self.active].settings.then_some(self.theme.tab);
        if let Some(popup::Choice::Item(index)) =
            popup::show_with_font(self.window, area, options, 260, font)
        {
            self.select_engine(engines[index as usize])?;
            self.focus_content();
        }
        Ok(())
    }

    fn open_shortcut_editor(&mut self) {
        if self.shortcuts.entries.len() >= Shortcuts::LIMIT {
            return;
        }
        self.editing_shortcut = true;
        let empty = wide("");
        unsafe {
            SetWindowTextW(self.shortcut_name, empty.as_ptr());
            SetWindowTextW(self.shortcut_url, empty.as_ptr());
        }
        self.resize();
        self.focus_content();
    }

    fn save_shortcut(&mut self) -> Result<()> {
        if !self.editing_shortcut {
            return Ok(());
        }
        let input = window_text(self.shortcut_url);
        let input = input.trim();
        let url = web_url(input).or_else(|| {
            if input.contains('.')
                && !input.contains("://")
                && !input.chars().any(char::is_whitespace)
            {
                web_url(&format!("https://{input}"))
            } else {
                None
            }
        });
        let url = url.context("Enter a valid HTTP or HTTPS address")?;
        let title = window_text(self.shortcut_name);
        let name = if title.trim().is_empty() {
            url.host_str().unwrap_or("New shortcut").into()
        } else {
            title.trim().into()
        };
        let mut entries = self.shortcuts.entries.clone();
        entries.push(Shortcut { name, url });
        self.shortcuts.update(true, entries)?;
        self.editing_shortcut = false;
        self.resize();
        self.focus_content();
        Ok(())
    }

    fn toggle_shortcuts(&mut self) -> Result<()> {
        self.shortcuts
            .update(!self.shortcuts.visible, self.shortcuts.entries.clone())?;
        self.repaint();
        Ok(())
    }

    fn change_customization(&mut self, open: bool) {
        self.customization_open = open;
        self.customization_scroll = 0;
        self.customization_focus = open.then_some(0);
        if open {
            self.dismiss_suggestions();
            self.refresh_popular_shortcuts();
            unsafe { SetFocus(self.window) };
        } else {
            self.focus_content();
        }
        self.repaint();
    }

    fn customize(&mut self, action: customize_panel::Action, anchor: RECT) -> Result<()> {
        use customize_panel::Action;
        let mut options = self.preferences.options.clone();
        match action {
            Action::Close => {
                self.change_customization(false);
                return Ok(());
            }
            Action::Mode(mode) => options.new_tab.mode = mode,
            Action::Color(color) => options.new_tab.color = color,
            Action::MostVisited(enabled) => options.new_tab.most_visited = enabled,
            Action::Wallpaper => {
                if let Some(source) =
                    self.choose_file("Choose new tab wallpaper", "Images\0*.png;*.jpg;*.jpeg\0")?
                {
                    let bytes = crate::customize::read_wallpaper(&source)?;
                    let image = paint::Raster::from_bytes(&bytes).context(
                        "Choose a PNG or JPEG up to 8192 pixels per side and 32 megapixels.",
                    )?;
                    let path = self.preferences.wallpaper_path();
                    crate::customize::save_wallpaper(&path, &bytes)?;
                    paint::set_wallpaper_color(
                        self.window,
                        crate::customize::wallpaper_color(&path, || image.dominant_color()),
                    );
                    self.wallpaper = Some(image);
                    unsafe { InvalidateRect(self.address, null(), 1) };
                }
                self.repaint();
                return Ok(());
            }
            Action::RemoveWallpaper => {
                crate::customize::remove_wallpaper(&self.preferences.wallpaper_path())?;
                self.wallpaper = None;
                paint::set_wallpaper_color(self.window, None);
                unsafe { InvalidateRect(self.address, null(), 1) };
                self.customization_focus = None;
                self.repaint();
                return Ok(());
            }
            Action::Layout => {
                let labels = BrowserLayout::ALL.map(|layout| layout.name().to_owned());
                if let Some(index) = popup::choose(self.window, anchor, &labels) {
                    self.settings_action(
                        settings::Action::Layout(BrowserLayout::ALL[index]),
                        anchor,
                    )?;
                }
                return Ok(());
            }
            Action::Toggle(switch) => {
                return self.settings_action(settings::Action::Toggle(switch), anchor);
            }
        }
        self.preferences.save(options)?;
        self.refresh_popular_shortcuts();
        self.repaint();
        Ok(())
    }

    fn remove_shortcut(&mut self, x: i32, y: i32) -> Result<()> {
        if !self.tabs[self.active].is_blank()
            || self.editing_shortcut
            || self.preferences.options.new_tab.most_visited
        {
            return Ok(());
        }
        if let Some((index, area)) = self
            .layout()
            .shortcuts
            .into_iter()
            .take(self.shortcuts.entries.len())
            .enumerate()
            .find(|(_, area)| paint::inside(*area, x, y))
            && popup::choose(self.window, area, &["Remover atalho".into()]) == Some(0)
        {
            let mut entries = self.shortcuts.entries.clone();
            entries.remove(index);
            self.shortcuts.update(true, entries)?;
            self.repaint();
        }
        Ok(())
    }

    fn hit_test(&self, packed: LPARAM) -> LRESULT {
        let mut point = POINT {
            x: packed as i16 as i32,
            y: (packed >> 16) as i16 as i32,
        };
        unsafe { ScreenToClient(self.window, &mut point) };
        let layout = self.layout();
        let x = point.x;
        let y = point.y;
        if layout.fullscreen || layout.tab_at(x, y).is_some() {
            return HTCLIENT as isize;
        }
        if unsafe { IsZoomed(self.window) } == 0 {
            let edge = self.theme.s(6);
            let right = layout.client.right;
            let bottom = layout.client.bottom;
            match (
                x < edge,
                x >= right - edge,
                y < self.theme.s(3),
                y >= bottom - edge,
            ) {
                (true, _, true, _) => return HTTOPLEFT as isize,
                (_, true, true, _) => return HTTOPRIGHT as isize,
                (true, _, _, true) => return HTBOTTOMLEFT as isize,
                (_, true, _, true) => return HTBOTTOMRIGHT as isize,
                (true, _, _, _) => return HTLEFT as isize,
                (_, true, _, _) => return HTRIGHT as isize,
                (_, _, true, _) => return HTTOP as isize,
                (_, _, _, true) => return HTBOTTOM as isize,
                _ => {}
            }
        }
        let toolbar = layout.toolbar_buttons();
        if y < layout.caption[0].bottom
            && !layout.caption.iter().any(|area| paint::inside(*area, x, y))
            && !toolbar.iter().any(|area| paint::inside(*area, x, y))
            && !paint::inside(layout.address, x, y)
            && !paint::inside(layout.add, x, y)
        {
            return HTCAPTION as isize;
        }
        HTCLIENT as isize
    }

    fn event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Key(command) => self.key(command),
            #[cfg(not(feature = "embedded-chromium"))]
            Event::Refresh(id) => {
                self.refresh(id);
                Ok(())
            }
            Event::Open(url) => {
                self.add_tab();
                self.load(&url)
            }
            Event::Navigate(url) => self.load(&url),
            Event::Resize => {
                self.resize();
                Ok(())
            }
            #[cfg(not(feature = "embedded-chromium"))]
            Event::PageMenu(id, mut menu) => {
                if self.tabs[self.active].id == id {
                    let body = self.layout().content;
                    self.show_page_menu(&mut menu, body.left, body.top);
                }
                Ok(())
            }
            Event::SettingsQuery => {
                let query = window_text(self.settings_search);
                if self.settings_query != query {
                    self.settings_scroll = 0;
                    self.settings_query = query;
                }
                self.resize();
                Ok(())
            }
            Event::DataCleared(result) => {
                self.data_clear_pending = false;
                self.data_clear_page = None;
                result
                    .map_err(|error| anyhow::anyhow!("Could not clear browsing data. {error}"))?;
                self.history.clear();
                if !self.private {
                    self.saved_history = self.recent_store.clear_history()?.history;
                    self.imported = self.import_store.clear_history()?;
                }
                self.popular_shortcuts.clear();
                self.dismiss_suggestions();
                self.repaint();
                Ok(())
            }
            Event::AddressFocus(focused) => {
                if self.address_action.is_some() {
                    if !focused && unsafe { GetFocus() } != self.address {
                        self.finish_address_action();
                        self.update_address(true);
                    }
                    return Ok(());
                }
                if !focused {
                    self.dismiss_suggestions();
                }
                if (unsafe { GetFocus() == self.address }) == focused
                    && !self.tabs[self.active].is_blank()
                {
                    let next = self.address_value(focused);
                    if next != self.active_address {
                        edit_address_silently(|| unsafe {
                            SetWindowTextW(self.address, wide(&next).as_ptr());
                            if focused {
                                SendMessageW(self.address, EM_SETSEL, 0, -1);
                            }
                        });
                        self.active_address = next;
                    }
                }
                self.repaint();
                unsafe { InvalidateRect(self.address, null(), 1) };
                Ok(())
            }
            Event::SettingsFocus => {
                self.start_search_focus_transition();
                Ok(())
            }
            Event::AddressChanged => {
                self.suggest_address();
                Ok(())
            }
            Event::FindChanged => {
                self.find_changed();
                Ok(())
            }
            Event::PickSuggestion(index) => {
                if unsafe { GetFocus() == self.address }
                    && let Some((kind, url)) = self.suggestions.target(Some(index))
                {
                    self.open_address_suggestion(kind, &url)?;
                }
                Ok(())
            }
        }
    }

    fn click(&mut self, x: i32, y: i32) -> Result<()> {
        self.dismiss_suggestions();
        let layout = self.layout();
        if layout.fullscreen {
            return Ok(());
        }
        if self.find_visible() {
            for (area, command) in [
                (layout.find_next, KeyCommand::FindNext),
                (layout.find_prev, KeyCommand::FindPrevious),
            ] {
                if paint::inside(area, x, y) {
                    return self.key(command);
                }
            }
            if paint::inside(layout.find_close, x, y) {
                self.close_find();
                return Ok(());
            }
            if paint::inside(layout.find_field, x, y) {
                unsafe { SetFocus(self.find_edit) };
                return Ok(());
            }
        }
        for (area, command) in [
            (layout.back, KeyCommand::Back),
            (layout.forward, KeyCommand::Forward),
            (layout.reload, KeyCommand::Reload),
        ] {
            if paint::inside(area, x, y) {
                return self.key(command);
            }
        }
        if let Some(index) = layout
            .caption
            .iter()
            .position(|area| paint::inside(*area, x, y))
        {
            let command = [
                SC_MINIMIZE,
                if unsafe { IsZoomed(self.window) } != 0 {
                    SC_RESTORE
                } else {
                    SC_MAXIMIZE
                },
                SC_CLOSE,
            ][index];
            unsafe { PostMessageW(self.window, WM_SYSCOMMAND, command as usize, 0) };
        } else if paint::inside(layout.menu, x, y) {
            self.show_main_menu(layout.menu)?;
        } else if paint::inside(layout.shield, x, y) {
            self.show_blocking_menu(layout.shield);
        } else if paint::inside(layout.extensions, x, y) {
            self.show_extensions_menu(layout.extensions);
        } else if paint::inside(layout.profile, x, y) {
            self.show_profile_menu(layout.profile)?;
        } else if paint::inside(layout.add, x, y) {
            self.add_tab();
        } else if let Some(tab) = layout.tab_at(x, y) {
            if tab.index == self.active && paint::inside(tab.close, x, y) {
                self.close_tab(tab.index);
            } else if paint::inside(tab.sound, x, y)
                && Self::tab_sound(&self.tabs[tab.index]).is_some()
            {
                self.toggle_mute(tab.index);
            } else {
                self.switch(tab.index);
            }
        } else if paint::inside(layout.star, x, y)
            && !self.private
            && !self.tabs[self.active].settings
            && web_url(&self.tabs[self.active].url).is_some()
        {
            self.star_clicked(layout.star)?;
        } else if paint::inside(layout.zoom, x, y) && self.zoom_percent().is_some() {
            self.reset_zoom()?;
        } else if paint::inside(layout.address, x, y) {
            self.focus_address();
        } else if let Some(index) = layout
            .bookmark_items
            .iter()
            .position(|area| paint::inside(*area, x, y))
        {
            self.open_bar_item(index, layout.bookmark_items[index])?;
        } else if paint::inside(layout.bookmarks_more, x, y) {
            self.show_more_bookmarks(layout.bookmarks_more, layout.bookmark_items.len())?;
        } else if self.tabs[self.active].settings {
            let view = settings::View::new(self, layout.body);
            if view.search_contains(x, y) {
                self.focus_settings_search();
            } else if let Some(action) = view.click(x, y) {
                self.settings_action(
                    action,
                    paint::rect(x, y, x + self.theme.s(10), y + self.theme.s(16)),
                )?;
            }
        } else if self.tabs[self.active].is_blank() {
            if self.editing_shortcut {
                if paint::inside(layout.dialog_ok, x, y) {
                    return self.save_shortcut();
                }
                if paint::inside(layout.dialog_cancel, x, y) {
                    self.editing_shortcut = false;
                    self.resize();
                    self.focus_content();
                }
            } else if !self.private && paint::inside(layout.customize, x, y) {
                self.change_customization(!self.customization_open);
            } else if paint::inside(layout.customization, x, y) {
                if let Some((index, action, anchor)) =
                    customize_panel::Panel::new(self, layout.customization).click(x, y)
                {
                    self.customization_focus = Some(index);
                    unsafe { SetFocus(self.window) };
                    self.customize(action, anchor)?;
                }
            } else if let Some(index) = layout
                .shortcuts
                .into_iter()
                .position(|area| paint::inside(area, x, y))
            {
                if let Some(link) = self.home_shortcuts().get(index) {
                    let url = link.url.clone();
                    return self.load(url.as_str());
                }
                self.open_shortcut_editor();
            }
        }
        Ok(())
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn create_edit(window: HWND, id: usize, font: HFONT, cue: &str) -> Result<HWND> {
    unsafe {
        let control = CreateWindowExW(
            0,
            wide("EDIT").as_ptr(),
            null(),
            WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            0,
            0,
            0,
            0,
            window,
            id as HMENU,
            GetModuleHandleW(null()),
            null(),
        );
        ensure!(
            !control.is_null()
                && SetWindowSubclass(control, Some(address_proc), id, window as usize) != 0,
            "Could not create the search field"
        );
        SendMessageW(control, WM_SETFONT, font as usize, 0);
        SendMessageW(control, EM_SETLIMITTEXT, 8192, 0);
        SendMessageW(control, EM_SETCUEBANNER, 1, wide(cue).as_ptr() as isize);
        SendMessageW(control, EM_SETMARGINS, 3, 0);
        if id == ADDRESS_EDIT {
            ShowWindow(control, SW_SHOWNA);
        }
        Ok(control)
    }
}

fn window_text(hwnd: HWND) -> String {
    let count = unsafe { GetWindowTextLengthW(hwnd) };
    let mut buffer = vec![0u16; count as usize + 1];
    let written = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), count + 1) };
    String::from_utf16_lossy(&buffer[..written as usize])
}

fn edit_address_silently<T>(edit: impl FnOnce() -> T) -> T {
    UPDATING_ADDRESS.with(|updating| {
        let previous = updating.replace(true);
        let result = edit();
        updating.set(previous);
        result
    })
}

fn edit_selection(hwnd: HWND) -> (usize, usize) {
    let (mut start, mut end) = (0u32, 0u32);
    unsafe {
        SendMessageW(
            hwnd,
            EM_GETSEL,
            (&mut start as *mut u32) as WPARAM,
            (&mut end as *mut u32) as LPARAM,
        );
    }
    (start as usize, end as usize)
}

pub fn show_error(message: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(message).as_ptr(),
            wide("Lume").as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

pub fn run() -> Result<()> {
    unsafe {
        SetProcessDPIAware();
        let _fonts = branding::Fonts::load();
        let instance = GetModuleHandleW(null());
        let class = wide("LumeBrowserWindow");
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: branding::icon(GetSystemMetrics(SM_CXICON)),
            ..Default::default()
        };
        ensure!(
            RegisterClassW(&window_class) != 0,
            "Could not register the Lume window"
        );
        let window = create_browser_window()?;
        if let Some(url) = std::env::args().nth(1).and_then(|arg| web_url(&arg)) {
            post(window, Event::Navigate(url.into()));
        } else {
            let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *const RefCell<App>;
            if let Some(state) = state.as_ref()
                && let Err(error) = state.borrow_mut().restore_session()
            {
                show_error(&format!("{error:#}"));
            }
        }

        let mut message = MSG::default();
        loop {
            match GetMessageW(&mut message, null_mut(), 0, 0) {
                -1 => return Err(std::io::Error::last_os_error().into()),
                0 => break,
                _ => {}
            }
            if matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN)
                && WINDOWS.with_borrow(|windows| windows.contains_key(&(message.hwnd as usize)))
                && let Some(command) = shortcut(message.wParam as u32)
            {
                post(message.hwnd, Event::Key(command));
                continue;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
            WINDOWS.with_borrow_mut(|windows| {
                windows.retain(|handle, _| IsWindow(*handle as HWND) != 0);
            });
        }
    }
    Ok(())
}

fn create_browser_window() -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = wide("LumeBrowserWindow");
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            wide("Lume").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1180,
            780,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        ensure!(!window.is_null(), "Could not create the Lume window");
        let small_icon = branding::icon(GetSystemMetrics(SM_CXSMICON));
        SendMessageW(window, WM_SETICON, ICON_SMALL as usize, small_icon as isize);
        let dark: i32 = 1;
        DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const i32).cast(),
            size_of::<i32>() as u32,
        );
        DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&DWMWCP_ROUND as *const i32).cast(),
            size_of::<i32>() as u32,
        );
        let app = match App::new(window) {
            Ok(app) => Box::new(RefCell::new(app)),
            Err(error) => {
                DestroyWindow(window);
                return Err(error);
            }
        };
        SetWindowLongPtrW(
            window,
            GWLP_USERDATA,
            (&*app as *const RefCell<App>) as isize,
        );
        let state = &*app as *const RefCell<App>;
        WINDOWS.with_borrow_mut(|windows| windows.insert(window as usize, app));
        SetWindowPos(
            window,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        {
            let mut app = (*state).borrow_mut();
            app.apply_engine_options();
            app.sync_quietly();
            #[cfg(feature = "embedded-chromium")]
            app.check_for_updates(false);
        }
        (*state).borrow().resize();
        (*state).borrow().update_window_title();
        #[cfg(feature = "embedded-chromium")]
        SetTimer(window, CHROMIUM_TIMER, 12, None);
        #[cfg(feature = "embedded-chromium")]
        SetTimer(window, SUSPEND_TIMER, 60_000, None);
        ShowWindow(window, SW_SHOW);
        (*state).borrow().focus_content();
        Ok(window)
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if message == WM_NCCALCSIZE {
            if wp != 0 && IsZoomed(hwnd) != 0 {
                let info = &mut *(lp as *mut NCCALCSIZE_PARAMS);
                let monitor = MonitorFromRect(&info.rgrc[0], MONITOR_DEFAULTTONEAREST);
                let mut bounds = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(monitor, &mut bounds) != 0 {
                    info.rgrc[0] = bounds.rcWork;
                }
            }
            return 0;
        }
        if message == WM_COMMAND
            && wp as u16 as usize == ADDRESS_EDIT
            && (wp >> 16) as u16 == EN_CHANGE as u16
        {
            if !UPDATING_ADDRESS.get() {
                post(hwnd, Event::AddressChanged);
            }
            return 0;
        }
        if message == WM_COMMAND
            && wp as u16 as usize == SETTINGS_SEARCH_EDIT
            && (wp >> 16) as u16 == EN_CHANGE as u16
        {
            post(hwnd, Event::SettingsQuery);
            return 0;
        }
        if message == WM_COMMAND
            && wp as u16 as usize == FIND_EDIT
            && (wp >> 16) as u16 == EN_CHANGE as u16
        {
            post(hwnd, Event::FindChanged);
            return 0;
        }
        if message == WM_TIMER && wp == DEFERRED_EVENTS_TIMER {
            KillTimer(hwnd, DEFERRED_EVENTS_TIMER);
            PostMessageW(hwnd, APP_EVENT, 0, 0);
            return 0;
        }
        if matches!(message, WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT) {
            let control = lp as HWND;
            let id = GetDlgCtrlID(control) as usize;
            if matches!(
                id,
                ADDRESS_EDIT
                    | SETTINGS_SEARCH_EDIT
                    | SHORTCUT_NAME_EDIT
                    | SHORTCUT_URL_EDIT
                    | FIND_EDIT
            ) {
                // Edit controls also request their color synchronously during MoveWindow and SetFocus.
                return paint::edit_color(
                    wp as HDC,
                    hwnd,
                    matches!(id, SETTINGS_SEARCH_EDIT | FIND_EDIT),
                    id == ADDRESS_EDIT,
                    id == ADDRESS_EDIT && GetFocus() == control,
                ) as isize;
            }
        }
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<App>;
        if let Some(state) = state.as_ref() {
            if message == WM_NCHITTEST {
                if let Ok(app) = state.try_borrow() {
                    return app.hit_test(lp);
                }
            } else if message == WM_PAINT {
                if let Ok(app) = state.try_borrow() {
                    app.theme.paint(&app);
                    return 0;
                }
            } else if let Ok(mut app) = state.try_borrow_mut() {
                let result = match message {
                    #[cfg(feature = "embedded-chromium")]
                    WM_TIMER if wp == CHROMIUM_TIMER => {
                        cef::do_message_loop_work();
                        app.poll_chromium()
                    }
                    #[cfg(feature = "embedded-chromium")]
                    WM_TIMER if wp == MEMORY_TIMER => {
                        KillTimer(hwnd, MEMORY_TIMER);
                        app.show_memory_panel();
                        Ok(())
                    }
                    #[cfg(feature = "embedded-chromium")]
                    WM_TIMER if wp == SUSPEND_TIMER => {
                        app.auto_suspend();
                        Ok(())
                    }
                    #[cfg(feature = "embedded-chromium")]
                    WM_TIMER if wp == DOWNLOADS_TIMER => {
                        KillTimer(hwnd, DOWNLOADS_TIMER);
                        app.show_downloads_panel()
                    }
                    WM_MOUSEMOVE => {
                        #[cfg(feature = "embedded-chromium")]
                        if app.update_tab_drag(lp) {
                            return 0;
                        }
                        app.update_chrome_hover(lp);
                        Ok(())
                    }
                    WM_MOUSELEAVE => {
                        app.set_bookmark_hover(None);
                        app.set_caption_hover(None);
                        app.set_tab_hover(None);
                        app.set_toolbar_hover(None);
                        Ok(())
                    }
                    WM_NCMOUSEMOVE => {
                        app.set_caption_hover(None);
                        app.set_tab_hover(None);
                        app.set_toolbar_hover(None);
                        return DefWindowProcW(hwnd, message, wp, lp);
                    }
                    WM_TIMER if wp == CAPTION_HOVER_TIMER => {
                        app.animate_caption();
                        Ok(())
                    }
                    WM_TIMER if wp == SEARCH_FOCUS_TIMER => {
                        app.animate_search_focus(false);
                        Ok(())
                    }
                    WM_TIMER if wp == TAB_OPEN_TIMER => {
                        app.animate_tab_open();
                        Ok(())
                    }
                    WM_SIZE => {
                        app.resize();
                        Ok(())
                    }
                    WM_MOVE => {
                        app.suggestions.place(app.layout().address);
                        return DefWindowProcW(hwnd, message, wp, lp);
                    }
                    WM_ACTIVATE if wp as u16 == WA_INACTIVE as u16 => {
                        app.dismiss_suggestions();
                        return DefWindowProcW(hwnd, message, wp, lp);
                    }
                    WM_ERASEBKGND => return 1,
                    WM_SETTINGCHANGE => {
                        app.repaint();
                        return DefWindowProcW(hwnd, message, wp, lp);
                    }
                    #[cfg(feature = "embedded-chromium")]
                    WM_KEYDOWN if wp as u16 == VK_ESCAPE && app.tab_drag.is_some() => {
                        app.cancel_tab_drag();
                        Ok(())
                    }
                    #[cfg(feature = "embedded-chromium")]
                    WM_CAPTURECHANGED | WM_CANCELMODE if app.tab_drag.is_some() => {
                        app.cancel_tab_drag();
                        Ok(())
                    }
                    WM_KEYDOWN => match app.content_key(wp as u16) {
                        Ok(false) => return DefWindowProcW(hwnd, message, wp, lp),
                        Ok(true) => Ok(()),
                        Err(error) => Err(error),
                    },
                    #[cfg(feature = "embedded-chromium")]
                    WM_LBUTTONDOWN => {
                        app.begin_tab_drag(lp);
                        Ok(())
                    }
                    WM_LBUTTONUP => {
                        #[cfg(feature = "embedded-chromium")]
                        if let Some(result) = app.end_tab_drag(lp) {
                            if let Err(error) = result {
                                show_error(&format!("{error:#}"));
                            }
                            return 0;
                        }
                        app.click(lp as i16 as i32, (lp >> 16) as i16 as i32)
                    }
                    WM_RBUTTONUP => {
                        let x = lp as i16 as i32;
                        let y = (lp >> 16) as i16 as i32;
                        match app.tab_context_menu(x, y) {
                            Ok(false) => match app.bookmark_context_menu(x, y) {
                                Ok(false) => app.remove_shortcut(x, y),
                                other => other.map(|_| ()),
                            },
                            Ok(true) => Ok(()),
                            Err(error) => Err(error),
                        }
                    }
                    WM_MOUSEWHEEL => {
                        app.scroll_settings(lp, (wp >> 16) as i16 as i32);
                        Ok(())
                    }
                    WM_CLOSE => {
                        if let Err(error) = app.save_current_workspace() {
                            show_error(&format!("{error:#}"));
                            return 0;
                        }
                        let last = WINDOWS.with_borrow(|windows| {
                            !windows.keys().any(|handle| {
                                *handle != hwnd as usize && IsWindow(*handle as HWND) != 0
                            })
                        });
                        app.save_session(last);
                        app.sync_quietly();
                        paint::set_wallpaper_color(hwnd, None);
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        app.tabs.clear();
                        app.data_clear_page = None;
                        EVENTS.with_borrow_mut(|events| events.remove(&(hwnd as usize)));
                        DestroyWindow(hwnd);
                        return 0;
                    }
                    APP_EVENT => {
                        let queue = EVENTS
                            .with_borrow_mut(|events| events.remove(&(hwnd as usize)))
                            .unwrap_or_default();
                        for event in queue {
                            if let Err(error) = app.event(event) {
                                show_error(&format!("{error:#}"));
                            }
                        }
                        Ok(())
                    }
                    _ => return DefWindowProcW(hwnd, message, wp, lp),
                };
                if let Err(error) = result {
                    show_error(&format!("{error:#}"));
                }
                return 0;
            } else {
                match message {
                    APP_EVENT => {
                        SetTimer(hwnd, DEFERRED_EVENTS_TIMER, 60, None);
                        return 0;
                    }
                    WM_SIZE => {
                        post(hwnd, Event::Resize);
                        return 0;
                    }
                    WM_CLOSE => {
                        popup::dismiss(hwnd);
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                        return 0;
                    }
                    _ => {}
                }
            }
        }
        if message == WM_DESTROY {
            if WINDOWS.with_borrow(|windows| {
                windows.contains_key(&(hwnd as usize))
                    && !windows
                        .keys()
                        .any(|handle| *handle != hwnd as usize && IsWindow(*handle as HWND) != 0)
            }) {
                PostQuitMessage(0);
            }
            return 0;
        }
        if message == WM_GETMINMAXINFO {
            let info = &mut *(lp as *mut MINMAXINFO);
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            info.ptMinTrackSize.x = 560 * dpi / 96;
            info.ptMinTrackSize.y = 400 * dpi / 96;
            return 0;
        }
        DefWindowProcW(hwnd, message, wp, lp)
    }
}

unsafe extern "system" fn address_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    window: usize,
) -> LRESULT {
    unsafe {
        let parent = window as HWND;
        if message == WM_ERASEBKGND {
            let mut bounds = RECT::default();
            GetClientRect(hwnd, &mut bounds);
            let dc = wp as HDC;
            let brush = paint::edit_color(
                dc,
                parent,
                matches!(id, SETTINGS_SEARCH_EDIT | FIND_EDIT),
                id == ADDRESS_EDIT,
                id == ADDRESS_EDIT && GetFocus() == hwnd,
            );
            FillRect(dc, &bounds, brush);
            return 1;
        }
        if matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN) {
            let command = match wp as u16 {
                VK_DOWN if id == ADDRESS_EDIT => Some(KeyCommand::NextSuggestion),
                VK_UP if id == ADDRESS_EDIT => Some(KeyCommand::PreviousSuggestion),
                VK_RETURN if id == FIND_EDIT => Some(if GetKeyState(i32::from(VK_SHIFT)) < 0 {
                    KeyCommand::FindPrevious
                } else {
                    KeyCommand::FindNext
                }),
                VK_RETURN => Some(match id {
                    ADDRESS_EDIT => KeyCommand::Go,
                    SETTINGS_SEARCH_EDIT => KeyCommand::SearchSettings,
                    _ => KeyCommand::SaveShortcut,
                }),
                VK_ESCAPE => Some(KeyCommand::Escape),
                0x41 if GetKeyState(i32::from(VK_CONTROL)) < 0
                    && GetKeyState(i32::from(VK_SHIFT)) >= 0 =>
                {
                    SendMessageW(hwnd, EM_SETSEL, 0, -1);
                    return 0;
                }
                VK_TAB => shortcut(wp as u32).or(Some(match id {
                    ADDRESS_EDIT | FIND_EDIT => KeyCommand::FocusContent,
                    SETTINGS_SEARCH_EDIT => KeyCommand::Address,
                    _ => KeyCommand::NextShortcutField,
                })),
                _ => shortcut(wp as u32),
            };
            if let Some(command) = command {
                post(parent, Event::Key(command));
                return 0;
            }
        }
        if message == WM_CHAR && matches!(wp, 13 | 27 | 1 | 6 | 9 | 12 | 18 | 20 | 23) {
            return 0;
        }
        if id == ADDRESS_EDIT && matches!(message, WM_SETFOCUS | WM_KILLFOCUS) {
            post(parent, Event::AddressFocus(message == WM_SETFOCUS));
        }
        if id == SETTINGS_SEARCH_EDIT && matches!(message, WM_SETFOCUS | WM_KILLFOCUS) {
            post(parent, Event::SettingsFocus);
            if message == WM_KILLFOCUS {
                post(parent, Event::SettingsQuery);
            }
        }
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(address_proc), id);
        }
        DefSubclassProc(hwnd, message, wp, lp)
    }
}

impl paint::Layout {
    fn web_bounds(&self) -> Rect {
        web_rect(self.content).0
    }
}

fn web_rect(area: RECT) -> (Rect, (i32, i32)) {
    let width = (area.right - area.left).max(1);
    let height = (area.bottom - area.top).max(1);
    #[cfg(feature = "embedded-chromium")]
    let bounds = Rect {
        x: area.left,
        y: area.top,
        width,
        height,
    };
    #[cfg(not(feature = "embedded-chromium"))]
    let bounds = Rect {
        position: PhysicalPosition::new(area.left, area.top).into(),
        size: PhysicalSize::new(width as u32, height as u32).into(),
    };
    (bounds, (width, height))
}
