use anyhow::{Result, ensure};
use windows_sys::Win32::{
    Foundation::{GlobalFree, RECT},
    System::{DataExchange::*, Memory::*},
    UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE},
};

use super::{
    App, KeyCommand, SettingsSection,
    glyph::Glyph,
    paint,
    popup::{self, Choice, Row},
    wide,
};
#[cfg(not(feature = "embedded-chromium"))]
use crate::browser::{ContextEntry, PageMenu};

const NEW_TAB: u32 = 1;
const NEW_WINDOW: u32 = 2;
const PRIVATE: u32 = 3;
const HISTORY: u32 = 4;
const DOWNLOADS: u32 = 5;
const ADD_BOOKMARK: u32 = 6;
const EXTENSIONS: u32 = 7;
const CLEAR: u32 = 8;
const PRINT: u32 = 9;
const ADDRESS: u32 = 10;
const COPY: u32 = 11;
const PERFORMANCE: u32 = 12;
const EXIT: u32 = 13;
const ABOUT: u32 = 14;
const APPEARANCE: u32 = 15;
const SETTINGS: u32 = 16;
const PROFILE: u32 = 17;
const PROTECTION: u32 = 18;
const TOGGLE_BLOCK: u32 = 19;
const RELOAD: u32 = 20;
const IMPORTED_BOOKMARKS: u32 = 21;
const WORKSPACES: u32 = 22;
const OPEN_SPLIT: u32 = 23;
const CLOSE_SPLIT: u32 = 24;
#[cfg(feature = "embedded-chromium")]
const MEMORY_PANEL: u32 = 25;
const REOPEN_TAB: u32 = 26;
const BOOKMARKS_BAR: u32 = 28;
const MANAGE_BOOKMARKS: u32 = 29;
const READER: u32 = 30;
const PICTURE_IN_PICTURE: u32 = 31;
const SEARCH_TABS: u32 = 32;
const UPDATE: u32 = 33;
const PASSWORDS: u32 = 34;
const SYNC: u32 = 35;
#[cfg(feature = "embedded-chromium")]
/// Site commands from the shield menu, see App::run_site_action.
const SITE_ACTIONS: std::ops::RangeInclusive<u32> = 40..=42;
#[cfg(feature = "embedded-chromium")]
const DEV_TOOLS: u32 = 27;
const HISTORY_ENTRY: u32 = 100;
const BOOKMARK_ENTRY: u32 = 200;
const CLIPBOARD_UNICODE_TEXT: u32 = 13;

impl App {
    pub(super) fn show_main_menu(&mut self, area: RECT) -> Result<()> {
        use Glyph::*;
        let current = &self.tabs[self.active];
        let can_use_page = current.page.is_some();
        let zoom = current
            .page
            .as_ref()
            .map_or(100, |page| (page.zoom() * 100.0).round() as u16);
        let mut history = vec![
            Row::item(HISTORY, "History", History, "Ctrl+H"),
            Row::item(REOPEN_TAB, "Reopen closed tab", Tab, "Ctrl+Shift+T")
                .disabled(self.closed_tabs.is_empty()),
        ];
        history.extend(
            self.history
                .iter()
                .enumerate()
                .rev()
                .take(6)
                .map(|(index, page)| {
                    Row::item(HISTORY_ENTRY + index as u32, &page.name, History, "")
                }),
        );
        let bookmarked = self.is_bookmarked(&current.url);
        let can_bookmark = can_use_page && !self.private && !current.settings;
        let mut bookmarks = vec![
            Row::item(
                ADD_BOOKMARK,
                if bookmarked {
                    "Remove bookmark"
                } else {
                    "Bookmark this page"
                },
                Star,
                "Ctrl+D",
            )
            .disabled(!can_bookmark),
            Row::Item {
                label: "Show bookmarks bar".into(),
                hint: String::new(),
                icon: self
                    .preferences
                    .options
                    .enabled(crate::preferences::Switch::BookmarksBar)
                    .then_some(Check),
                action: BOOKMARKS_BAR,
                enabled: !self.private,
                submenu: Vec::new(),
            },
            Row::item(MANAGE_BOOKMARKS, "Manage bookmarks", Star, "Ctrl+Shift+O"),
        ];
        if !self.private {
            bookmarks.push(Row::item(
                IMPORTED_BOOKMARKS,
                "Imported bookmarks",
                Star,
                "",
            ));
        }
        if !self.bookmarks.is_empty() {
            bookmarks.push(Row::Divider);
        }
        bookmarks.extend(self.bar_rows(0, 30));
        let rows = vec![
            Row::item(NEW_TAB, "New tab", Tab, "Ctrl+T"),
            Row::item(NEW_WINDOW, "New window", Window, "Ctrl+N"),
            Row::item(PRIVATE, "New private window", Private, "Ctrl+Shift+N"),
            Row::Divider,
            Row::submenu("History", History, history),
            Row::item(DOWNLOADS, "Downloads", Download, "Ctrl+J"),
            Row::submenu("Bookmarks", Star, bookmarks),
            Row::item(WORKSPACES, "Workspaces", Groups, "").disabled(self.private),
            Row::item(
                OPEN_SPLIT,
                if current.split.is_some() {
                    "Change split page…"
                } else {
                    "Open split view…"
                },
                Window,
                "",
            )
            .disabled(!can_use_page),
            Row::item(CLOSE_SPLIT, "Close split view", Close, "").disabled(current.split.is_none()),
            Row::item(SEARCH_TABS, "Search tabs…", Find, "Ctrl+Shift+A"),
            Row::item(EXTENSIONS, "Extensions", Extensions, ""),
            Row::item(CLEAR, "Clear browsing data…", Trash, "Ctrl+Shift+Del"),
            Row::Divider,
            Row::Zoom(zoom),
            Row::Divider,
            Row::item(PRINT, "Print…", Print, "Ctrl+P").disabled(!can_use_page),
            Row::submenu(
                "Find and edit",
                Find,
                vec![
                    Row::item(ADDRESS, "Search from the address bar", Find, "Ctrl+L"),
                    Row::item(COPY, "Copy page address", Share, "").disabled(!can_use_page),
                ],
            ),
            Row::submenu(
                "Save and share",
                Share,
                vec![
                    Row::item(COPY, "Copy link", Share, "").disabled(!can_use_page),
                    Row::item(
                        ADD_BOOKMARK,
                        if bookmarked {
                            "Remove bookmark"
                        } else {
                            "Bookmark this page"
                        },
                        Star,
                        "Ctrl+D",
                    )
                    .disabled(!can_bookmark),
                ],
            ),
            Row::submenu(
                "More tools",
                Tools,
                vec![
                    Row::item(READER, "Reader mode", Book, "").disabled(!can_use_page),
                    Row::item(
                        PICTURE_IN_PICTURE,
                        "Picture in picture",
                        PictureInPicture,
                        "",
                    )
                    .disabled(!can_use_page),
                    Row::item(PASSWORDS, "Passwords", Key, "").disabled(self.private),
                    Row::item(SYNC, "Sync", Sync, "").disabled(self.private),
                    Row::Divider,
                    Row::item(PERFORMANCE, "Performance", Speed, ""),
                    #[cfg(feature = "embedded-chromium")]
                    Row::item(MEMORY_PANEL, "Memory panel", Speed, ""),
                    Row::item(RELOAD, "Reload page", Reset, "Ctrl+R").disabled(!can_use_page),
                    #[cfg(feature = "embedded-chromium")]
                    Row::item(DEV_TOOLS, "Developer tools", Tools, "F12").disabled(!can_use_page),
                    Row::Divider,
                    Row::item(EXIT, "Exit", Power, ""),
                ],
            ),
            Row::Divider,
            Row::item(
                UPDATE,
                format!(
                    "Update available: {}",
                    self.update_version.as_deref().unwrap_or_default()
                ),
                Download,
                "",
            ),
            Row::item(ABOUT, "About Lume", Info, ""),
            Row::item(APPEARANCE, "Customize Lume", Edit, ""),
            Row::item(SETTINGS, "Settings", Settings, ""),
        ];
        let mut rows = rows;
        if self.update_version.is_none() {
            rows.retain(|row| !matches!(row, Row::Item { action: UPDATE, .. }));
        }
        self.run_menu_choice(popup::show(self.window, area, rows, 318))
    }

    pub(super) fn show_blocking_menu(&mut self, area: RECT) {
        let tab = &self.tabs[self.active];
        let count = tab.page.as_ref().map_or(0, |page| page.state.blocked.get());
        let toggle = if tab.protection {
            "Turn off for this tab"
        } else {
            "Turn on for this tab"
        };
        let items = vec![
            Row::item(0, "Brave ad blocker", Glyph::Shield, "").disabled(true),
            Row::Divider,
            Row::item(TOGGLE_BLOCK, toggle, Glyph::Power, ""),
            Row::item(0, format!("Requests blocked: {count}"), Glyph::Info, "").disabled(true),
            Row::Divider,
            Row::item(PROTECTION, "Protection settings", Glyph::Settings, ""),
        ];
        #[cfg(feature = "embedded-chromium")]
        let items = {
            let mut items = items;
            items.extend(self.site_rows());
            items
        };
        let choice = popup::show(self.window, area, items, 300);
        if let Err(error) = self.run_menu_choice(choice) {
            super::show_error(&format!("{error:#}"));
        }
    }

    pub(super) fn show_extensions_menu(&mut self, area: RECT) {
        let items = vec![
            Row::item(TOGGLE_BLOCK, "Brave ad blocker", Glyph::Shield, ""),
            Row::Divider,
            Row::item(EXTENSIONS, "Manage extensions", Glyph::Extensions, ""),
        ];
        let choice = popup::show(self.window, area, items, 282);
        if let Err(error) = self.run_menu_choice(choice) {
            super::show_error(&format!("{error:#}"));
        }
    }

    pub(super) fn show_profile_menu(&mut self, area: RECT) -> Result<()> {
        let title = if self.private {
            "Private browsing"
        } else {
            "Local profile"
        };
        let items = vec![
            Row::item(0, title, Glyph::Profile, "").disabled(true),
            Row::Divider,
            Row::item(PROFILE, "Manage profiles", Glyph::Settings, ""),
            Row::item(
                PRIVATE,
                "New private window",
                Glyph::Private,
                "Ctrl+Shift+N",
            ),
        ];
        self.run_menu_choice(popup::show(self.window, area, items, 282))
    }

    #[cfg(not(feature = "embedded-chromium"))]
    pub(super) fn show_page_menu(&self, menu: &mut PageMenu, left: i32, top: i32) {
        let rows = page_context_rows(std::mem::take(&mut menu.entries));
        let x = left + menu.x;
        let y = top + menu.y;
        let width = 266;
        if let Some(Choice::Item(id)) = popup::show(
            self.window,
            paint::rect(x, y, x + self.theme.s(width), y),
            rows,
            width,
        ) {
            menu.select(id);
        }
    }

    pub(super) fn tab_context_menu(&mut self, x: i32, y: i32) -> Result<bool> {
        let layout = self.layout();
        if layout.fullscreen {
            return Ok(false);
        }
        let Some(tab) = layout.tab_at(x, y) else {
            return Ok(false);
        };
        let index = tab.index;
        let mut rows = vec![
            Row::item(1, "New tab", Glyph::Tab, "Ctrl+T"),
            Row::item(2, "Reload", Glyph::Reset, "Ctrl+R")
                .disabled(self.tabs[index].page.is_none()),
            Row::Divider,
        ];
        rows.extend(self.tab_menu_rows(index));
        rows.extend([
            Row::Divider,
            Row::item(3, "Close tab", Glyph::Tab, "Ctrl+W"),
            Row::item(4, "Close other tabs", Glyph::Tab, "").disabled(self.tabs.len() == 1),
        ]);
        match popup::show(
            self.window,
            paint::rect(x, y, x + self.theme.s(260), y + 3),
            rows,
            260,
        ) {
            Some(Choice::Item(1)) => self.add_tab(),
            Some(Choice::Item(2)) => {
                self.switch(index);
                self.key(KeyCommand::Reload)?;
            }
            Some(Choice::Item(3)) => self.close_tab(index),
            Some(Choice::Item(action @ 10..=11)) => self.run_tab_menu(index, action),
            Some(Choice::Item(4)) => {
                self.switch(index);
                let keep = self.tabs.remove(self.active);
                self.tabs.clear();
                self.tabs.push(keep);
                self.active = 0;
                self.resize();
            }
            _ => {}
        }
        Ok(true)
    }

    fn run_menu_choice(&mut self, choice: Option<Choice>) -> Result<()> {
        match choice {
            Some(Choice::FullScreen) => self.toggle_fullscreen(),
            Some(Choice::ZoomOut | Choice::ZoomIn | Choice::ZoomReset) => {
                if let Some(page) = &self.tabs[self.active].page {
                    let value = match choice {
                        Some(Choice::ZoomOut) => page.zoom() - 0.1,
                        Some(Choice::ZoomIn) => page.zoom() + 0.1,
                        _ => 1.0,
                    };
                    page.set_zoom(value)?;
                }
            }
            Some(Choice::Item(action)) => match action {
                NEW_TAB => self.add_tab(),
                NEW_WINDOW => self.new_window(self.private)?,
                PRIVATE => self.new_window(true)?,
                WORKSPACES => self.show_workspaces(self.layout().menu)?,
                OPEN_SPLIT => self.begin_address_action(crate::workspaces::AddressAction::Split),
                CLOSE_SPLIT => self.close_split(),
                #[cfg(feature = "embedded-chromium")]
                MEMORY_PANEL => self.request_memory_panel(0),
                HISTORY => self.key(KeyCommand::History)?,
                REOPEN_TAB => self.key(KeyCommand::ReopenTab)?,
                #[cfg(feature = "embedded-chromium")]
                DEV_TOOLS => self.key(KeyCommand::DevTools)?,
                DOWNLOADS => self.show_downloads()?,
                CLEAR => self.clear_browsing_data()?,
                PRINT => self.key(KeyCommand::Print)?,
                ADDRESS => self.focus_address(),
                COPY => self.copy_current_address()?,
                ADD_BOOKMARK => self.key(KeyCommand::Bookmark)?,
                BOOKMARKS_BAR => self.settings_action(
                    super::settings::Action::Toggle(crate::preferences::Switch::BookmarksBar),
                    self.layout().menu,
                )?,
                MANAGE_BOOKMARKS => self.key(KeyCommand::Bookmarks)?,
                SEARCH_TABS => self.start_tab_search(),
                READER | PICTURE_IN_PICTURE => {
                    if let Some(page) = &self.tabs[self.active].page {
                        if action == READER {
                            page.toggle_reader();
                        } else {
                            page.picture_in_picture();
                        }
                    }
                }
                UPDATE => self.update_clicked(),
                PASSWORDS | SYNC => {
                    self.settings_section = if action == PASSWORDS {
                        SettingsSection::Passwords
                    } else {
                        SettingsSection::Sync
                    };
                    self.open_settings_tab();
                }
                #[cfg(feature = "embedded-chromium")]
                n if SITE_ACTIONS.contains(&n) => self.run_site_action(n)?,
                RELOAD => self.key(KeyCommand::Reload)?,
                EXIT => {
                    unsafe { PostMessageW(self.window, WM_CLOSE, 0, 0) };
                }
                SETTINGS => self.show_settings(),
                TOGGLE_BLOCK => self.toggle_protection(),
                EXTENSIONS | PERFORMANCE | ABOUT | APPEARANCE | PROFILE | PROTECTION => {
                    self.settings_section = match action {
                        EXTENSIONS => SettingsSection::Extensions,
                        PERFORMANCE => SettingsSection::Performance,
                        ABOUT => SettingsSection::About,
                        PROFILE => SettingsSection::Profiles,
                        PROTECTION => SettingsSection::Privacy,
                        _ => SettingsSection::Appearance,
                    };
                    self.open_settings_tab();
                }
                IMPORTED_BOOKMARKS => {
                    self.settings_section = SettingsSection::ImportedBookmarks;
                    self.open_settings_tab();
                }
                n if (HISTORY_ENTRY..BOOKMARK_ENTRY).contains(&n) => {
                    if let Some(entry) = self.history.get((n - HISTORY_ENTRY) as usize) {
                        let url = entry.url.clone();
                        self.load(&url)?;
                    }
                }
                n if n >= BOOKMARK_ENTRY => self.open_bookmark((n - BOOKMARK_ENTRY) as usize)?,
                _ => {}
            },
            _ => {}
        }
        Ok(())
    }

    /// Lists the bookmarks that do not fit on the bookmarks bar.
    pub(super) fn show_more_bookmarks(&mut self, area: RECT, shown: usize) -> Result<()> {
        let rows = self.bar_rows(shown, 40);
        self.run_menu_choice(popup::show(self.window, area, rows, 282))
    }

    /// Menu rows for the bookmarks bar items from `skip`: bookmarks, and folders as submenus.
    fn bar_rows(&self, skip: usize, limit: usize) -> Vec<Row> {
        self.bar_items()
            .into_iter()
            .skip(skip)
            .take(limit)
            .map(|(label, item)| match item {
                super::extras::BarItem::Bookmark(index) => {
                    Row::item(BOOKMARK_ENTRY + index as u32, label, Glyph::Globe, "")
                }
                super::extras::BarItem::Folder(folder) => Row::submenu(
                    label,
                    Glyph::Folder,
                    self.folder_rows(&folder, BOOKMARK_ENTRY),
                ),
            })
            .collect()
    }

    fn copy_current_address(&self) -> Result<()> {
        self.copy_text(&self.tabs[self.active].url)
    }

    pub(super) fn copy_text(&self, text: &str) -> Result<()> {
        let text = wide(text);
        let bytes = text.len() * size_of::<u16>();
        unsafe {
            let buffer = GlobalAlloc(GMEM_MOVEABLE, bytes);
            ensure!(!buffer.is_null(), "Could not copy the address");
            let data = GlobalLock(buffer).cast::<u16>();
            if data.is_null() || OpenClipboard(self.window) == 0 {
                if !data.is_null() {
                    GlobalUnlock(buffer);
                }
                GlobalFree(buffer);
                anyhow::bail!("Could not open the clipboard");
            }
            std::ptr::copy_nonoverlapping(text.as_ptr(), data, text.len());
            GlobalUnlock(buffer);
            let copied = EmptyClipboard() != 0
                && !SetClipboardData(CLIPBOARD_UNICODE_TEXT, buffer).is_null();
            CloseClipboard();
            if !copied {
                GlobalFree(buffer);
            }
            ensure!(copied, "Could not copy the address");
        }
        Ok(())
    }
}

#[cfg(feature = "embedded-chromium")]
impl App {
    /// Shows a page's context menu at the point it was opened and runs the chosen command.
    pub(super) fn show_context_menu(&self, menu_id: u64, page: &crate::chromium_windows::Page) {
        use crate::chromium::{self, MenuEntry};
        let Some(menu) = chromium::context_menu(menu_id) else {
            return;
        };
        let rows = menu
            .entries
            .into_iter()
            .map(|entry| match entry {
                MenuEntry::Divider => Row::Divider,
                MenuEntry::Item {
                    id,
                    label,
                    hint,
                    enabled,
                } => Row::Item {
                    label,
                    hint: hint.into(),
                    icon: context_glyph(&id),
                    action: id as u32,
                    enabled,
                    submenu: Vec::new(),
                },
            })
            .collect();
        let (x, y) = page.client_point(self.window, menu.x, menu.y);
        let width = 280;
        let choice = popup::show(
            self.window,
            paint::rect(x, y, x + self.theme.s(width), y),
            rows,
            width,
        );
        chromium::answer_context_menu(
            menu_id,
            match choice {
                Some(Choice::Item(id)) => Some(id as i32),
                _ => None,
            },
        );
    }
}

#[cfg(feature = "embedded-chromium")]
fn context_glyph(id: &i32) -> Option<Glyph> {
    use cef::sys::cef_menu_id_t as Id;
    Some(match *id {
        26501 | 26504 => Glyph::Tab,
        26503 | 26505 => Glyph::Download,
        26502 | 26506 | 26510 => Glyph::Share,
        26507 => Glyph::Find,
        26508 | 26509 => Glyph::Tools,
        id if id == Id::MENU_ID_RELOAD as i32 => Glyph::Reset,
        id if id == Id::MENU_ID_PRINT as i32 => Glyph::Print,
        _ => return None,
    })
}

#[cfg(not(feature = "embedded-chromium"))]
fn page_context_rows(entries: Vec<ContextEntry>) -> Vec<Row> {
    entries
        .into_iter()
        .map(|entry| match entry {
            ContextEntry::Divider => Row::Divider,
            ContextEntry::Command {
                id,
                label,
                hint,
                enabled,
                checked,
                children,
            } => Row::Item {
                label,
                hint: hint.replace("Left arrow", "←").replace("Right arrow", "→"),
                icon: checked.then_some(Glyph::Check),
                action: id,
                enabled,
                submenu: page_context_rows(children),
            },
        })
        .collect()
}
