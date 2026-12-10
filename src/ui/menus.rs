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
use crate::{
    address::web_url,
    shortcuts::{Shortcut, Shortcuts},
};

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
        let mut history = vec![Row::item(HISTORY, "Session history", History, "Ctrl+H")];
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
        let mut bookmarks = vec![
            Row::item(ADD_BOOKMARK, "Bookmark this page", Star, "")
                .disabled(!can_use_page || self.private),
        ];
        if !self.private {
            bookmarks.push(Row::item(
                IMPORTED_BOOKMARKS,
                "Imported bookmarks",
                Star,
                "",
            ));
        }
        bookmarks.extend(
            self.shortcuts
                .entries
                .iter()
                .enumerate()
                .map(|(index, link)| {
                    Row::item(BOOKMARK_ENTRY + index as u32, &link.name, Star, "")
                }),
        );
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
                    Row::item(ADD_BOOKMARK, "Bookmark this page", Star, "")
                        .disabled(!can_use_page || self.private),
                ],
            ),
            Row::submenu(
                "More tools",
                Tools,
                vec![
                    Row::item(PERFORMANCE, "Performance", Speed, ""),
                    #[cfg(feature = "embedded-chromium")]
                    Row::item(MEMORY_PANEL, "Memory panel", Speed, ""),
                    Row::item(RELOAD, "Reload page", Reset, "Ctrl+R").disabled(!can_use_page),
                    Row::Divider,
                    Row::item(EXIT, "Exit", Power, ""),
                ],
            ),
            Row::Divider,
            Row::item(ABOUT, "About Lume", Info, ""),
            Row::item(APPEARANCE, "Customize Lume", Edit, ""),
            Row::item(SETTINGS, "Settings", Settings, ""),
        ];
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
        let choice = popup::show(self.window, area, items, 282);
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
        let rows = vec![
            Row::item(1, "New tab", Glyph::Tab, "Ctrl+T"),
            Row::item(2, "Reload", Glyph::Reset, "Ctrl+R")
                .disabled(self.tabs[index].page.is_none()),
            Row::Divider,
            Row::item(3, "Close tab", Glyph::Tab, "Ctrl+W"),
            Row::item(4, "Close other tabs", Glyph::Tab, "").disabled(self.tabs.len() == 1),
        ];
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
                DOWNLOADS => self.show_downloads()?,
                CLEAR => self.clear_browsing_data()?,
                PRINT => self.key(KeyCommand::Print)?,
                ADDRESS => self.focus_address(),
                COPY => self.copy_current_address()?,
                ADD_BOOKMARK => self.bookmark_current_page()?,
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
                n if n >= BOOKMARK_ENTRY => {
                    if let Some(entry) = self.shortcuts.entries.get((n - BOOKMARK_ENTRY) as usize) {
                        let url = entry.url.clone();
                        self.load(url.as_str())?;
                    }
                }
                _ => {}
            },
            _ => {}
        }
        Ok(())
    }

    fn bookmark_current_page(&mut self) -> Result<()> {
        if self.private {
            return Ok(());
        }
        let tab = &self.tabs[self.active];
        if let Some(url) = web_url(&tab.url)
            && !self.shortcuts.entries.iter().any(|entry| entry.url == url)
        {
            ensure!(
                self.shortcuts.entries.len() < Shortcuts::LIMIT,
                "Remove a shortcut before saving another bookmark"
            );
            let mut entries = self.shortcuts.entries.clone();
            entries.push(Shortcut {
                name: tab.title.clone(),
                url,
            });
            self.shortcuts.update(true, entries)?;
        }
        Ok(())
    }

    fn copy_current_address(&self) -> Result<()> {
        let text = wide(&self.tabs[self.active].url);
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
