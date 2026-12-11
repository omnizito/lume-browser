//! Pinned and muted tabs, tab search, bookmark folders, session restore, automatic suspension,
//! privacy options, passwords, update checks and folder sync for the Windows window.

use std::path::PathBuf;
#[cfg(feature = "embedded-chromium")]
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows_sys::Win32::{
    Foundation::RECT,
    UI::{Controls::EM_SETSEL, WindowsAndMessaging::*},
};

use super::{
    App, Tab,
    glyph::Glyph,
    paint,
    popup::{self, Choice, Row},
    prompt, show_error, wide, window_text,
};
use crate::{
    address::web_url,
    address_suggestions::{Suggestion, TAB_SEARCH, tab_search},
    import_data::Entry,
    preferences::Switch,
    workspaces::{LastSession, SavedTab, Session},
};

/// Background tabs unused this long are suspended when automatic suspension is on.
#[cfg(feature = "embedded-chromium")]
const SUSPEND_AFTER: Duration = Duration::from_secs(30 * 60);

/// An item on the bookmarks bar: one of Lume's bookmarks, or a folder of them.
pub(super) enum BarItem {
    Bookmark(usize),
    Folder(String),
}

impl App {
    pub(super) fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|tab| tab.pinned).count()
    }

    fn reselect(&mut self, id: u64) {
        self.active = self.tabs.iter().position(|tab| tab.id == id).unwrap_or(0);
    }

    /// Keeps pinned tabs at the start of the strip, in their current order.
    pub(super) fn keep_pinned_first(&mut self) {
        let active = self.tabs[self.active].id;
        self.tabs.sort_by_key(|tab| !tab.pinned);
        self.reselect(active);
    }

    pub(super) fn set_pinned(&mut self, index: usize, pinned: bool) {
        if index >= self.tabs.len() {
            return;
        }
        let active = self.tabs[self.active].id;
        let mut tab = self.tabs.remove(index);
        tab.pinned = pinned;
        let boundary = self.pinned_count();
        self.tabs.insert(boundary, tab);
        self.reselect(active);
        self.resize();
        self.repaint();
    }

    pub(super) fn toggle_mute(&mut self, index: usize) {
        if let Some(tab) = self.tabs.get(index) {
            let muted = !tab.page.as_ref().is_some_and(|page| page.muted());
            for page in [tab.page.as_ref(), tab.split.as_ref()]
                .into_iter()
                .flatten()
            {
                page.set_muted(muted);
            }
            self.repaint();
        }
    }

    /// Shows the speaker on tabs that play sound or were muted.
    pub(super) fn tab_sound(tab: &Tab) -> Option<bool> {
        let pages = [tab.page.as_ref(), tab.split.as_ref()];
        let muted = tab.page.as_ref().is_some_and(|page| page.muted());
        let audible = pages.into_iter().flatten().any(|page| page.audible());
        (muted || audible).then_some(muted)
    }

    /// Puts the address bar in tab search mode: typing filters open and workspace tabs.
    pub(super) fn start_tab_search(&mut self) {
        self.finish_address_action();
        self.focus_address();
        // The focus event arrives later and would put the full address back unless it
        // finds the focused value already recorded.
        if !self.tabs[self.active].is_blank() {
            self.active_address = self.address_value(true);
        }
        let end = TAB_SEARCH.len();
        unsafe {
            SetWindowTextW(self.address, wide(TAB_SEARCH).as_ptr());
            SendMessageW(self.address, EM_SETSEL, end, end as isize);
        }
        self.suggest_address();
    }

    pub(super) fn tab_search_rows(&self, input: &str) -> Option<Vec<Suggestion>> {
        let open = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != self.active)
            .map(|(_, tab)| (tab.title.clone(), tab.url.clone()));
        let saved: Vec<_> = if self.private || !input.starts_with(TAB_SEARCH.trim_end()) {
            Vec::new()
        } else {
            self.workspaces
                .load()
                .unwrap_or_default()
                .into_iter()
                .filter(|space| self.workspace.as_deref() != Some(&space.name))
                .flat_map(|space| {
                    let name = space.name;
                    space
                        .session
                        .tabs
                        .into_iter()
                        .map(move |tab| (name.clone(), tab.title, tab.url))
                })
                .collect()
        };
        tab_search(input, open, saved)
    }

    pub(super) fn in_tab_search(&self) -> bool {
        window_text(self.address).starts_with(TAB_SEARCH.trim_end())
    }

    // Bookmarks: folders, editing and sync.

    pub(super) fn bar_items(&self) -> Vec<(String, BarItem)> {
        let mut items = Vec::new();
        let mut folders = Vec::<&str>::new();
        for (index, entry) in self.bookmarks.iter().enumerate() {
            if entry.folder.is_empty() {
                items.push((entry.name.clone(), BarItem::Bookmark(index)));
            } else if !folders.contains(&entry.folder.as_str()) {
                folders.push(&entry.folder);
                items.push((entry.folder.clone(), BarItem::Folder(entry.folder.clone())));
            }
        }
        items
    }

    pub(super) fn folder_rows(&self, folder: &str, first_action: u32) -> Vec<Row> {
        self.bookmarks
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.folder == folder)
            .take(60)
            .map(|(index, entry)| {
                Row::item(first_action + index as u32, &entry.name, Glyph::Globe, "")
            })
            .collect()
    }

    pub(super) fn open_bar_item(&mut self, index: usize, area: RECT) -> Result<()> {
        match self.bar_items().into_iter().nth(index) {
            Some((_, BarItem::Bookmark(bookmark))) => self.open_bookmark(bookmark),
            Some((_, BarItem::Folder(folder))) => {
                let rows = self.folder_rows(&folder, 1);
                if let Some(Choice::Item(id)) = popup::show(self.window, area, rows, 282) {
                    self.open_bookmark(id as usize - 1)?;
                }
                Ok(())
            }
            None => Ok(()),
        }
    }

    pub(super) fn bookmarks_changed(&mut self, bookmarks: Vec<Entry>) {
        self.set_bookmarks(bookmarks);
        self.sync_quietly();
    }

    pub(super) fn remove_bookmark_at(&mut self, index: usize) -> Result<()> {
        if let Some(entry) = self.bookmarks.get(index) {
            let url = entry.url.clone();
            crate::sync::record_removal(&self.directory, &url);
            let saved = self.recent_store.remove_bookmark(&url)?;
            self.bookmarks_changed(saved.bookmarks);
        }
        Ok(())
    }

    pub(super) fn edit_bookmark(&mut self, index: usize) -> Result<()> {
        let Some(entry) = self.bookmarks.get(index).cloned() else {
            return Ok(());
        };
        let Some(values) = prompt::ask(
            self.window,
            "Edit bookmark",
            &[
                ("Name", entry.name.clone()),
                ("Address", entry.url.clone()),
                (
                    "Folder (empty: show on the bookmarks bar)",
                    entry.folder.clone(),
                ),
            ],
        ) else {
            return Ok(());
        };
        let saved = self
            .recent_store
            .edit_bookmark(&entry.url, &values[0], &values[1], &values[2])?;
        if saved
            .bookmarks
            .iter()
            .all(|bookmark| bookmark.url != entry.url)
        {
            crate::sync::record_removal(&self.directory, &entry.url);
        }
        self.bookmarks_changed(saved.bookmarks);
        Ok(())
    }

    /// Edit or remove a bookmark from a small menu at `area`.
    pub(super) fn bookmark_menu(&mut self, index: usize, area: RECT, open: bool) -> Result<()> {
        let mut rows = Vec::new();
        if open {
            rows.push(Row::item(3, "Open in new tab", Glyph::Tab, ""));
        }
        rows.extend([
            Row::item(1, "Edit bookmark…", Glyph::Edit, ""),
            Row::item(2, "Remove bookmark", Glyph::Trash, ""),
        ]);
        match popup::show(self.window, area, rows, 240) {
            Some(Choice::Item(1)) => self.edit_bookmark(index)?,
            Some(Choice::Item(2)) => self.remove_bookmark_at(index)?,
            Some(Choice::Item(3)) => {
                if let Some(entry) = self.bookmarks.get(index) {
                    let url = entry.url.clone();
                    self.add_tab();
                    self.load(&url)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The star: adds a bookmark, or offers to edit or remove the existing one.
    pub(super) fn star_clicked(&mut self, area: RECT) -> Result<()> {
        let url = self.tabs[self.active].url.clone();
        match web_url(&url).and_then(|url| {
            self.bookmarks
                .iter()
                .position(|entry| entry.url == url.as_str())
        }) {
            Some(index) => self.bookmark_menu(index, area, false),
            None => self.toggle_bookmark(),
        }
    }

    /// Right-click on the bookmarks bar.
    pub(super) fn bookmark_context_menu(&mut self, x: i32, y: i32) -> Result<bool> {
        let layout = self.layout();
        let Some(position) = layout
            .bookmark_items
            .iter()
            .position(|area| paint::inside(*area, x, y))
        else {
            return Ok(false);
        };
        let area = paint::rect(x, y, x + self.theme.s(240), y + 3);
        match self.bar_items().into_iter().nth(position) {
            Some((_, BarItem::Bookmark(index))) => self.bookmark_menu(index, area, true)?,
            Some((_, BarItem::Folder(folder))) => {
                let rows = vec![Row::item(1, "Rename folder…", Glyph::Edit, "")];
                if let Some(Choice::Item(1)) = popup::show(self.window, area, rows, 240)
                    && let Some(values) = prompt::ask(
                        self.window,
                        "Rename folder",
                        &[("Folder name", folder.clone())],
                    )
                {
                    let mut saved = None;
                    for entry in self
                        .bookmarks
                        .clone()
                        .iter()
                        .filter(|entry| entry.folder == folder)
                    {
                        saved = Some(self.recent_store.edit_bookmark(
                            &entry.url,
                            &entry.name,
                            &entry.url,
                            &values[0],
                        )?);
                    }
                    if let Some(saved) = saved {
                        self.bookmarks_changed(saved.bookmarks);
                    }
                }
            }
            None => {}
        }
        Ok(true)
    }

    // Sync through a folder.

    pub(super) fn sync_now(&mut self) -> Result<()> {
        if self.private {
            return Ok(());
        }
        if let Some(saved) = crate::sync::run(&self.directory, &self.recent_store)? {
            self.saved_history = saved.history;
            self.set_bookmarks(saved.bookmarks);
            self.suggestion_sources = None;
        }
        Ok(())
    }

    /// Syncs after a change; a sync folder that is briefly unavailable is not worth an error.
    pub(super) fn sync_quietly(&mut self) {
        let _ = self.sync_now();
    }

    pub(super) fn choose_sync_folder(&mut self) -> Result<()> {
        let Some(folder) = self.choose_folder(
            "Choose the folder Lume syncs through, such as one in OneDrive, Dropbox or Syncthing.",
        )?
        else {
            return Ok(());
        };
        crate::sync::set_folder(&self.directory, Some(folder))?;
        self.sync_now()?;
        self.repaint();
        Ok(())
    }

    pub(super) fn stop_sync(&mut self) -> Result<()> {
        crate::sync::set_folder(&self.directory, None::<PathBuf>)?;
        self.repaint();
        Ok(())
    }

    // Session restore.

    fn session(&self) -> Session {
        let tabs = self
            .tabs
            .iter()
            .filter(|tab| !tab.settings)
            .map(|tab| SavedTab {
                url: tab
                    .page
                    .as_ref()
                    .and_then(|page| web_url(&page.source()))
                    .map_or_else(|| tab.url.clone(), Into::into),
                title: tab.title.clone(),
                split: tab
                    .split
                    .as_ref()
                    .and_then(|page| web_url(&page.source()))
                    .map(Into::into)
                    .or_else(|| tab.split_url.clone()),
                pinned: tab.pinned,
            })
            .collect();
        let active = self.tabs[..self.active]
            .iter()
            .filter(|tab| !tab.settings)
            .count();
        Session {
            tabs,
            active,
            workspace: self.workspace.clone(),
        }
    }

    /// Remembers this window's tabs when it is the last one to close.
    pub(super) fn save_session(&self, last_window: bool) {
        if self.private || !last_window {
            return;
        }
        let windows = if self.preferences.options.enabled(Switch::RestoreSession) {
            vec![self.session()]
        } else {
            Vec::new()
        };
        if let Err(error) = (LastSession { windows }).save(&self.directory) {
            show_error(&format!("Could not save the open tabs. {error:#}"));
        }
    }

    pub(super) fn tabs_from_session(&mut self, session: &Session) -> Vec<Tab> {
        let mut tabs = Vec::new();
        for saved in &session.tabs {
            let mut tab = Tab::new(self.next_id);
            self.next_id += 1;
            tab.protection = self.preferences.options.enabled(Switch::Blocking);
            tab.url.clone_from(&saved.url);
            if !saved.title.is_empty() {
                tab.title.clone_from(&saved.title);
            }
            tab.split_url.clone_from(&saved.split);
            tab.pinned = saved.pinned;
            tabs.push(tab);
        }
        tabs
    }

    /// Reopens the tabs of the last closed window; only the selected tab loads now.
    pub(super) fn restore_session(&mut self) -> Result<()> {
        if self.private || !self.preferences.options.enabled(Switch::RestoreSession) {
            return Ok(());
        }
        let Some(session) = LastSession::load(&self.directory)
            .windows
            .into_iter()
            .next()
        else {
            return Ok(());
        };
        let tabs = self.tabs_from_session(&session);
        if tabs.is_empty() {
            return Ok(());
        }
        self.tabs = tabs;
        self.active = session.active.min(self.tabs.len() - 1);
        let active = self.tabs[self.active].id;
        self.keep_pinned_first();
        self.reselect(active);
        self.workspace = session.workspace.filter(|name| {
            self.workspaces
                .load()
                .is_ok_and(|spaces| spaces.iter().any(|space| &space.name == name))
        });
        let result = self.load_saved_tab();
        self.show_active();
        result
    }

    // Startup options shared by every window of this process.

    pub(super) fn apply_engine_options(&self) {
        #[cfg(feature = "embedded-chromium")]
        {
            use crate::chromium;
            let options = &self.preferences.options;
            chromium::set_https_only(options.enabled(Switch::HttpsOnly));
            chromium::set_passwords(
                !self.private
                    && options.enabled(Switch::Passwords)
                    && crate::passwords::available(),
            );
            if !self.private {
                chromium::set_clear_on_exit(options.enabled(Switch::ClearOnExit));
                for host in crate::site_settings::hosts(|site| site.keep_data) {
                    chromium::keep_site_data(&host, true);
                }
            }
        }
    }

    /// Sets the window's message about a newer release, from a previous check or a new one.
    pub(super) fn notice(&self, text: &str) {
        let rows = vec![
            Row::item(0, text, Glyph::Info, "").disabled(true),
            Row::Divider,
            Row::item(1, "OK", Glyph::Check, ""),
        ];
        popup::show(self.window, self.layout().address, rows, 420);
    }

    pub(super) fn copy_password(&self, index: usize) -> Result<()> {
        let login = crate::passwords::logins()
            .into_iter()
            .nth(index)
            .context("This password is no longer saved")?;
        let password = crate::passwords::password(&login.origin, &login.username)?;
        self.copy_text(&password)
    }

    pub(super) fn remove_password(&mut self, index: usize) -> Result<()> {
        if let Some(login) = crate::passwords::logins().into_iter().nth(index)
            && self.confirm(&format!("Remove the saved password for {}?", login.origin))
        {
            crate::passwords::remove(&login.origin, &login.username)?;
            self.resize();
            self.repaint();
        }
        Ok(())
    }

    pub(super) fn allow_password_offers(&mut self, index: usize) -> Result<()> {
        if let Some(origin) = crate::passwords::never_sites().get(index) {
            crate::passwords::allow_offers(origin)?;
            self.resize();
            self.repaint();
        }
        Ok(())
    }

    pub(super) fn choose_folder(&self, title: &str) -> Result<Option<PathBuf>> {
        super::choose_folder(self.window, title)
    }

    /// Commands for tabs the context menu offers.
    pub(super) fn tab_menu_rows(&self, index: usize) -> Vec<Row> {
        let tab = &self.tabs[index];
        let muted = tab.page.as_ref().is_some_and(|page| page.muted());
        vec![
            Row::item(
                10,
                if tab.pinned { "Unpin tab" } else { "Pin tab" },
                Glyph::Pin,
                "",
            ),
            Row::item(
                11,
                if muted { "Unmute site" } else { "Mute site" },
                if muted { Glyph::Volume } else { Glyph::Muted },
                "",
            )
            .disabled(tab.page.is_none()),
        ]
    }

    pub(super) fn run_tab_menu(&mut self, index: usize, action: u32) {
        match action {
            10 => self.set_pinned(index, !self.tabs[index].pinned),
            11 => self.toggle_mute(index),
            _ => {}
        }
    }

    pub(super) fn reset_zoom(&mut self) -> Result<()> {
        if let Some(page) = &self.tabs[self.active].page {
            page.set_zoom(1.0)?;
        }
        self.resize();
        self.repaint();
        Ok(())
    }

    /// Zoom of the active page in percent, when it is not 100%.
    pub(super) fn zoom_percent(&self) -> Option<u32> {
        let tab = &self.tabs[self.active];
        let zoom = tab.page.as_ref().filter(|_| !tab.settings)?.zoom();
        let percent = (zoom * 100.0).round() as u32;
        (percent != 100).then_some(percent)
    }
}

#[cfg(feature = "embedded-chromium")]
impl App {
    /// Unloads background tabs nobody used for a while, when the user turned that on.
    pub(super) fn auto_suspend(&mut self) {
        if !self.preferences.options.enabled(Switch::AutoSuspend) {
            return;
        }
        let now = Instant::now();
        let idle: Vec<u64> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(index, tab)| {
                *index != self.active
                    && tab.page.is_some()
                    && !tab.pinned
                    && tab.split.is_none()
                    && now.duration_since(tab.last_active) >= SUSPEND_AFTER
                    && Self::tab_sound(tab).is_none()
                    && !crate::site_settings::host_of(&tab.url)
                        .is_some_and(|host| crate::site_settings::get(&host).never_suspend)
            })
            .map(|(_, tab)| tab.id)
            .collect();
        for id in idle {
            self.suspend_tab(id);
        }
    }

    pub(super) fn insecure_fallback(&mut self, id: u64, split: bool, url: String) -> Result<()> {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return Ok(());
        };
        if index != self.active {
            return Ok(());
        }
        let host = web_url(&url)
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        let rows = vec![
            Row::item(
                0,
                format!("No secure connection to {host}"),
                Glyph::Shield,
                "",
            )
            .disabled(true),
            Row::Divider,
            Row::item(1, "Continue to the site (not secure)", Glyph::Globe, ""),
            Row::item(2, "Go back", Glyph::Back, ""),
        ];
        let choice = popup::show(self.window, self.layout().address, rows, 440);
        let tab = &self.tabs[index];
        let Some(page) = (if split {
            tab.split.as_ref()
        } else {
            tab.page.as_ref()
        }) else {
            return Ok(());
        };
        match choice {
            Some(Choice::Item(1)) => {
                crate::chromium::allow_http(&url);
                super::navigate(page, &url)?;
            }
            Some(Choice::Item(2)) if page.can_go_back() => page.back(),
            _ => {}
        }
        Ok(())
    }

    pub(super) fn offer_password(
        &mut self,
        origin: String,
        username: String,
        password: String,
    ) -> Result<()> {
        if self.private || !crate::passwords::should_offer(&origin, &username, &password) {
            return Ok(());
        }
        let who = if username.is_empty() {
            String::new()
        } else {
            format!(" for {username}")
        };
        let rows = vec![
            Row::item(
                0,
                format!("Save password{who} on {origin}?"),
                Glyph::Key,
                "",
            )
            .disabled(true),
            Row::Divider,
            Row::item(1, "Save", Glyph::Check, ""),
            Row::item(2, "Never for this site", Glyph::Close, ""),
            Row::item(3, "Not now", Glyph::Back, ""),
        ];
        match popup::show(self.window, self.layout().address, rows, 440) {
            Some(Choice::Item(1)) => crate::passwords::save(&origin, &username, &password)?,
            Some(Choice::Item(2)) => crate::passwords::never_save(&origin)?,
            _ => {}
        }
        Ok(())
    }

    /// Starts a check of GitHub's latest release: once a day, or now when `forced`.
    pub(super) fn check_for_updates(&mut self, forced: bool) {
        if self.private || self.update_fetch.is_some() {
            return;
        }
        if forced
            || (self.preferences.options.enabled(Switch::CheckUpdates)
                && crate::updates::due(&self.directory))
        {
            self.update_fetch = crate::chromium::fetch(crate::updates::LATEST_RELEASE_API);
            self.update_forced = forced;
        }
    }

    pub(super) fn poll_update(&mut self) {
        let Some(result) = self.update_fetch.as_ref().and_then(|fetch| fetch.result()) else {
            return;
        };
        self.update_fetch = None;
        let forced = std::mem::take(&mut self.update_forced);
        match result.and_then(|body| {
            let newer = crate::updates::finish(&self.directory, &body);
            Some(newer)
        }) {
            Some(Some(version)) => {
                self.update_version = Some(version.clone());
                if forced {
                    self.open_release_page();
                }
            }
            Some(None) if forced => self.notice(&format!(
                "Lume {} is the latest version.",
                env!("CARGO_PKG_VERSION")
            )),
            None if forced => self.notice("Lume could not reach GitHub to check for updates."),
            _ => {}
        }
        self.repaint();
    }

    pub(super) fn open_release_page(&mut self) {
        self.add_tab();
        if let Err(error) = self.load(crate::updates::RELEASES_PAGE) {
            show_error(&format!("{error:#}"));
        }
    }

    pub(super) fn update_clicked(&mut self) {
        if self.update_version.is_some() {
            self.open_release_page();
        } else {
            self.check_for_updates(true);
        }
    }

    pub(super) fn open_extensions_page(&mut self) -> Result<()> {
        self.add_tab();
        self.navigate_primary(crate::chromium::EXTENSIONS_PAGE)?;
        self.show_active();
        Ok(())
    }

    /// Rows the shield menu adds for the current site.
    pub(super) fn site_rows(&self) -> Vec<Row> {
        let tab = &self.tabs[self.active];
        let Some(host) = crate::site_settings::host_of(&tab.url).filter(|_| tab.page.is_some())
        else {
            return Vec::new();
        };
        let site = crate::site_settings::get(&host);
        let cookies = tab.page.as_ref().map_or(0, |page| page.cookies());
        let check = |on: bool| on.then_some(Glyph::Check);
        let mut rows = vec![
            Row::Divider,
            Row::item(
                0,
                format!(
                    "{host}: {cookies} cookie{}",
                    if cookies == 1 { "" } else { "s" }
                ),
                Glyph::Globe,
                "",
            )
            .disabled(true),
            Row::item(40, "Clear cookies and data for this site", Glyph::Trash, "")
                .disabled(self.private),
        ];
        if !self.private && self.preferences.options.enabled(Switch::ClearOnExit) {
            rows.push(Row::Item {
                label: "Keep data when Lume closes".into(),
                hint: String::new(),
                icon: check(site.keep_data),
                action: 41,
                enabled: true,
                submenu: Vec::new(),
            });
        }
        if self.preferences.options.enabled(Switch::AutoSuspend) {
            rows.push(Row::Item {
                label: "Never suspend this site".into(),
                hint: String::new(),
                icon: check(site.never_suspend),
                action: 42,
                enabled: !self.private,
                submenu: Vec::new(),
            });
        }
        rows
    }

    pub(super) fn run_site_action(&mut self, action: u32) -> Result<()> {
        let tab = &self.tabs[self.active];
        let Some(host) = crate::site_settings::host_of(&tab.url) else {
            return Ok(());
        };
        match action {
            40 => {
                if self.confirm(&format!(
                    "Delete cookies and stored data of {host}? You may be signed out."
                )) {
                    if let Some(page) = &self.tabs[self.active].page {
                        page.clear_site_data()?;
                    }
                }
            }
            41 => {
                let mut keep = false;
                crate::site_settings::update(&host, |site| {
                    site.keep_data = !site.keep_data;
                    keep = site.keep_data;
                });
                crate::chromium::keep_site_data(&host, keep);
            }
            42 => {
                crate::site_settings::update(&host, |site| site.never_suspend = !site.never_suspend)
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(not(feature = "embedded-chromium"))]
impl App {
    pub(super) fn update_clicked(&mut self) {}
    pub(super) fn open_extensions_page(&mut self) -> Result<()> {
        Ok(())
    }
}
