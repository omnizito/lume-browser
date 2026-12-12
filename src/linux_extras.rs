//! GTK controls for Chromium features shared with the Windows shell.
use super::*;
use crate::{chromium, passwords, site_settings, sync, updates, workspaces::LastSession};
use gtk::ResponseType as Response;
use std::time::Duration;

impl Tab {
    fn audible(&self) -> bool {
        self.web_view().is_some_and(|v| v.page.audible())
            || self
                .split
                .borrow()
                .as_ref()
                .is_some_and(|v| v.page.audible())
    }
    pub(super) fn update_badge(&self) {
        let view = self.web_view();
        let muted = view.as_ref().is_some_and(|v| v.page.muted());
        let sound = self.audible();
        let text = match (muted, sound, self.pinned.get()) {
            (true, _, _) => "Muted",
            (_, true, _) => "Audio",
            (_, _, true) => "Pinned",
            _ => "",
        };
        if self.badge.label().as_deref() != Some(text) {
            self.badge.set_label(text);
        }
        self.badge.set_visible(!text.is_empty());
        self.badge.set_tooltip_text(Some(if muted {
            "Unmute tab"
        } else if sound {
            "Mute tab"
        } else {
            "Unpin tab"
        }));
    }
}

impl Browser {
    fn pin(&self, tab: &Rc<Tab>) {
        let Some(from) = self.tabs.borrow().iter().position(|t| Rc::ptr_eq(t, tab)) else {
            return;
        };
        tab.pinned.set(!tab.pinned.get());
        let to = self
            .tabs
            .borrow()
            .iter()
            .filter(|t| t.pinned.get() && !Rc::ptr_eq(t, tab))
            .count();
        self.move_tab_position(tab, from, to);
        tab.update_badge();
    }
    fn mute(&self, tab: &Tab) {
        if let Some(view) = tab.web_view() {
            let mute = !view.page.muted();
            view.page.set_muted(mute);
            if let Some(split) = tab.split.borrow().as_ref() {
                split.page.set_muted(mute);
            }
            tab.update_badge();
        }
    }
    pub(super) fn connect_tab_menu(self: &Rc<Self>, tab: &Rc<Tab>, grab: &gtk::EventBox) {
        tab.update_badge();
        let weak = Rc::downgrade(self);
        let target = Rc::downgrade(tab);
        tab.badge.connect_clicked(move |_| {
            if let (Some(b), Some(t)) = (weak.upgrade(), target.upgrade()) {
                if t.web_view().is_some_and(|v| v.page.muted() || t.audible()) {
                    b.mute(&t)
                } else {
                    b.pin(&t)
                }
            }
        });
        let weak = Rc::downgrade(self);
        let target = Rc::downgrade(tab);
        grab.connect_button_press_event(move |_, e| {
            if e.button() != 3 {
                return glib::Propagation::Proceed;
            }
            let Some(t) = target.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let menu = gtk::Menu::new();
            for (title, pin) in [
                (
                    if t.pinned.get() {
                        "Unpin tab"
                    } else {
                        "Pin tab"
                    },
                    true,
                ),
                (
                    if t.web_view().is_some_and(|v| v.page.muted()) {
                        "Unmute tab"
                    } else {
                        "Mute tab"
                    },
                    false,
                ),
            ] {
                let item = gtk::MenuItem::with_label(title);
                item.set_sensitive(pin || t.web_view().is_some());
                let (weak, target) = (weak.clone(), target.clone());
                item.connect_activate(move |_| {
                    if let (Some(b), Some(t)) = (weak.upgrade(), target.upgrade()) {
                        if pin { b.pin(&t) } else { b.mute(&t) }
                    }
                });
                menu.append(&item);
            }
            menu.show_all();
            menu.popup_at_pointer(Some(e));
            glib::Propagation::Stop
        });
    }

    pub(super) fn search_tabs(&self) {
        self.focus_address();
        self.address
            .set_text(crate::address_suggestions::TAB_SEARCH);
        self.address.set_position(-1);
    }
    pub(super) fn start_session(self: &Rc<Self>) -> bool {
        if self.private {
            return false;
        }
        self.report(self.sync_now());
        self.check_updates(false);
        if self.enabled(Switch::RestoreSession)
            && let Some(session) = LastSession::load(&self.data).windows.into_iter().next()
        {
            self.restore_tabs(session.workspace.clone(), session);
            return true;
        }
        false
    }
    pub(super) fn finish_session(self: &Rc<Self>) -> Result<()> {
        if self.private {
            return Ok(());
        }
        let _ = self.sync_now();
        if self
            .window
            .application()
            .is_some_and(|a| a.windows().len() > 1)
        {
            return Ok(());
        }
        let mut last = LastSession::default();
        if self.enabled(Switch::RestoreSession) {
            let mut session = self.workspace_session();
            session.workspace = self.workspace.borrow().clone();
            last.windows.push(session);
        }
        last.save(&self.data)
    }
    fn enabled(&self, option: Switch) -> bool {
        self.preferences.borrow().options.enabled(option)
    }
    pub(super) fn apply_engine_options(&self) {
        chromium::set_https_only(self.enabled(Switch::HttpsOnly));
        chromium::set_passwords(
            !self.private && self.enabled(Switch::Passwords) && passwords::available(),
        );
        if !self.private {
            chromium::set_clear_on_exit(self.enabled(Switch::ClearOnExit));
            for host in site_settings::hosts(|s| s.keep_data) {
                chromium::keep_site_data(&host, true);
            }
        }
    }
    pub(super) fn connect_extras(self: &Rc<Self>) {
        self.apply_engine_options();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_secs(30), move || {
            let Some(b) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if b.enabled(Switch::AutoSuspend) {
                let tabs = b.tabs.borrow().clone();
                for tab in tabs {
                    if !tab.pinned.get()
                        && tab.split.borrow().is_none()
                        && tab.last_active.get().elapsed() >= Duration::from_secs(1800)
                        && tab.web_view().is_some_and(|v| {
                            !v.page.audible() && !v.page.muted() && !v.is_loading()
                        })
                        && !site_settings::host_of(&tab.snapshot().url)
                            .is_some_and(|h| site_settings::get(&h).never_suspend)
                    {
                        b.suspend_tab(&tab);
                    }
                }
            }
            glib::ControlFlow::Continue
        });
    }

    fn dialog(&self, title: &str) -> gtk::Dialog {
        let d = gtk::Dialog::with_buttons(
            Some(title),
            Some(&self.window),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            &[("Cancel", Response::Cancel)],
        );
        d.content_area().set_border_width(14);
        d.content_area().set_spacing(8);
        d
    }
    pub(super) fn insecure_fallback(&self, tab: &Tab, split: bool, url: &str) {
        let Some(host) = site_settings::host_of(url) else {
            return;
        };
        let active = || {
            self.current()
                .is_some_and(|t| std::ptr::eq(t.as_ref(), tab))
        };
        if !active() {
            return;
        }
        let yes = self.confirm(&format!(
            "Could not connect securely to {host}. Continue over unencrypted HTTP?"
        ));
        if !active() {
            return;
        }
        let respond = |v: &WebView| {
            if yes {
                chromium::allow_http(url);
                v.load_uri(url)
            } else if v.can_go_back() {
                v.go_back()
            }
        };
        if split {
            if let Some(v) = tab.split.borrow().as_ref() {
                respond(v)
            }
        } else if let Some(v) = tab.web_view() {
            respond(&v)
        }
    }

    pub(super) fn site_menu(self: &Rc<Self>) {
        let Some(tab) = self.current() else { return };
        let Some(view) = tab.web_view() else { return };
        let Some(host) = site_settings::host_of(&tab.snapshot().url) else {
            self.toggle();
            return;
        };
        let menu = gtk::Menu::new();
        let cookies = view
            .page
            .state
            .cookies
            .load(std::sync::atomic::Ordering::Relaxed);
        let info = gtk::MenuItem::with_label(&format!("{host}  ·  {cookies} cookies"));
        info.set_sensitive(false);
        menu.append(&info);
        let site = site_settings::get(&host);
        for (i, (text, on)) in [
            ("Block ads and trackers", tab.protection.get()),
            ("Keep data on exit", site.keep_data),
            ("Never suspend this site", site.never_suspend),
        ]
        .into_iter()
        .enumerate()
        {
            if self.private && i != 0 {
                continue;
            }
            let item = gtk::CheckMenuItem::with_label(text);
            item.set_active(on);
            let weak = Rc::downgrade(self);
            let host = host.clone();
            item.connect_activate(move |item| {
                let Some(b) = weak.upgrade() else { return };
                let active = item.is_active();
                match i {
                    0 => b.toggle(),
                    1 => {
                        site_settings::update(&host, |s| s.keep_data = active);
                        chromium::keep_site_data(&host, active);
                    }
                    _ => site_settings::update(&host, |s| s.never_suspend = active),
                }
            });
            menu.append(&item);
        }
        let zoom = view.zoom_level();
        let view = Rc::downgrade(&view);
        let clear = gtk::MenuItem::with_label("Clear site data");
        let weak = Rc::downgrade(self);
        clear.connect_activate(move |_| {
            if let Some(b) = weak.upgrade()
                && let Some(view) = view.upgrade()
                && b.confirm(&format!("Clear cookies and site data for {host}?"))
                && view
                    .uri()
                    .as_deref()
                    .and_then(|u| site_settings::host_of(u))
                    .as_ref()
                    == Some(&host)
            {
                b.report(view.page.clear_site_data());
            }
        });
        menu.append(&clear);
        let reset = gtk::MenuItem::with_label(&format!("Reset zoom  ·  {:.0}%", zoom * 100.0));
        let weak = Rc::downgrade(self);
        reset.connect_activate(move |_| {
            if let Some(b) = weak.upgrade() {
                b.zoom(0.0)
            }
        });
        menu.append(&reset);
        menu.show_all();
        menu.popup_at_widget(
            &self.shield,
            gdk::Gravity::SouthEast,
            gdk::Gravity::NorthEast,
            None::<&gdk::Event>,
        );
    }

    pub(super) fn extra_menu(self: &Rc<Self>, actions: &gtk::Box, pop: &gtk::Popover) {
        for (i, text) in [
            "Search tabs     Ctrl+Shift+A",
            "Reader mode",
            "Picture in picture",
            "Extensions",
        ]
        .into_iter()
        .enumerate()
        {
            if i == 3 && self.private {
                continue;
            }
            let button = gtk::Button::with_label(text);
            let weak = Rc::downgrade(self);
            let popup = pop.downgrade();
            button.connect_clicked(move |_| {
                if let Some(p) = popup.upgrade() {
                    p.popdown()
                }
                let Some(b) = weak.upgrade() else { return };
                match i {
                    0 => b.search_tabs(),
                    3 => b.extensions(),
                    _ => {
                        if let Some(v) = b.current().and_then(|t| t.web_view()) {
                            if i == 1 {
                                v.page.toggle_reader()
                            } else {
                                v.page.picture_in_picture()
                            }
                        }
                    }
                }
            });
            actions.add(&button);
        }
    }

    fn extensions(self: &Rc<Self>) {
        if chromium::extensions_enabled() {
            self.add_tab(false);
            self.navigate(chromium::EXTENSIONS_PAGE)
        } else {
            self.import_message(
                "Enable experimental Chrome extensions in Settings and restart Lume.",
                gtk::MessageType::Info,
            )
        }
    }
    pub(super) fn extra_settings(self: &Rc<Self>, panel: &gtk::Box) {
        for (title, option) in [
            ("Continue where you left off", Switch::RestoreSession),
            ("Always try HTTPS first", Switch::HttpsOnly),
            ("Clear cookies and site data on exit", Switch::ClearOnExit),
            (
                "Suspend inactive tabs after 30 minutes",
                Switch::AutoSuspend,
            ),
            (
                "Offer to save and autofill passwords on HTTPS sites",
                Switch::Passwords,
            ),
            ("Check GitHub for updates daily", Switch::CheckUpdates),
            (
                "Chrome extensions (experimental, restart required)",
                Switch::Extensions,
            ),
        ] {
            let switch = gtk::Switch::new();
            let available = !matches!(option, Switch::Passwords) || passwords::available();
            switch.set_sensitive(available);
            switch.set_active(available && self.enabled(option));
            let weak = Rc::downgrade(self);
            switch.connect_state_set(move |_, on| {
                let Some(b) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let mut next = b.preferences.borrow().options.clone();
                if next.enabled(option) != on {
                    next.toggle(option);
                    if let Err(e) = b.save_options(next) {
                        b.report(Err(e));
                        return glib::Propagation::Stop;
                    }
                    if matches!(option, Switch::CheckUpdates) && on {
                        b.check_updates(false);
                    }
                }
                glib::Propagation::Proceed
            });
            panel.add(&setting(
                if available {
                    title
                } else {
                    "Passwords require secret-tool and a desktop keyring"
                },
                &switch,
            ));
        }
        let update = updates::known(&self.data).map(|version| format!("Lume {version} available"));
        for (i, (title, action)) in [
            ("Passwords", "Manage"),
            ("Sync bookmarks and history", "Choose folder"),
            ("Folder sync", "Sync now"),
            ("Chrome extensions", "Manage"),
            (update.as_deref().unwrap_or("Lume updates"), "Check now"),
        ]
        .into_iter()
        .enumerate()
        {
            let button = gtk::Button::with_label(action);
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                let Some(b) = weak.upgrade() else { return };
                match i {
                    0 => b.report(b.manage_passwords()),
                    1 => b.report(b.choose_folder()),
                    2 => {
                        if sync::settings(&b.data).folder.is_none() {
                            b.report(b.choose_folder())
                        } else {
                            match b.sync_now() {
                                Ok(()) => {
                                    b.import_message("Sync complete.", gtk::MessageType::Info)
                                }
                                Err(e) => b.report(Err(e)),
                            }
                        }
                    }
                    3 => b.extensions(),
                    _ => b.check_updates(true),
                }
            });
            panel.add(&setting(title, &button));
        }
    }
    pub(super) fn sync_now(self: &Rc<Self>) -> Result<()> {
        if !self.private
            && let Some(saved) = sync::run(&self.data, &self.recent_store)?
        {
            self.set_bookmarks(saved.bookmarks);
            if self.current().is_some_and(|t| t.history) {
                self.refresh_history_tab();
            }
        }
        Ok(())
    }
    fn choose_folder(self: &Rc<Self>) -> Result<()> {
        let folder = sync::settings(&self.data).folder;
        let picker = gtk::FileChooserDialog::new(
            Some("Sync bookmarks and history"),
            Some(&self.window),
            gtk::FileChooserAction::SelectFolder,
        );
        picker.add_button("Cancel", Response::Cancel);
        if let Some(folder) = folder {
            picker.set_current_folder(folder);
            picker.add_button("Stop sync", Response::Reject);
        }
        picker.add_button("Select", Response::Accept);
        let response = picker.run();
        let path = picker.filename();
        picker.close();
        let notice = "Save bookmarks and browsing history as readable JSON in this folder and merge changes from other devices?";
        match response {
            Response::Reject => sync::set_folder(&self.data, None),
            Response::Accept if path.is_some() && self.confirm(notice) => {
                sync::set_folder(&self.data, path)?;
                self.sync_now()
            }
            _ => Ok(()),
        }
    }

    fn check_updates(self: &Rc<Self>, forced: bool) {
        if self.private
            || (!forced && (!self.enabled(Switch::CheckUpdates) || !updates::due(&self.data)))
        {
            return;
        }
        let fetch = chromium::fetch(updates::LATEST_RELEASE_API);
        let weak = Rc::downgrade(self);
        let start = std::time::Instant::now();
        glib::timeout_add_local(Duration::from_millis(300), move || {
            let Some(b) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let result = fetch.as_ref().and_then(|f| f.result());
            if fetch.is_some() && result.is_none() && start.elapsed() < Duration::from_secs(30) {
                return glib::ControlFlow::Continue;
            }
            if let Some(body) = result.flatten().filter(|s| {
                serde_json::from_str::<serde_json::Value>(s)
                    .is_ok_and(|v| v["tag_name"].is_string())
            }) {
                if let Some(version) = updates::finish(&b.data, &body) {
                    if b.confirm(&format!(
                        "Lume {version} is available. Open the release page?"
                    )) {
                        b.add_tab(false);
                        b.navigate(updates::RELEASES_PAGE);
                    }
                } else if forced {
                    b.import_message("Lume is up to date.", gtk::MessageType::Info);
                }
            } else if forced {
                b.import_message("Could not check for updates.", gtk::MessageType::Warning);
            }
            glib::ControlFlow::Break
        });
    }

    pub(super) fn offer_login(&self, origin: &str, user: &str, password: &str) -> Result<()> {
        if self.private
            || !self.enabled(Switch::Passwords)
            || !origin.starts_with("https://")
            || !passwords::should_offer(origin, user, password)
        {
            return Ok(());
        }
        let d = self.dialog("Save password?");
        d.content_area().add(&gtk::Label::new(Some(&format!(
            "Save sign-in for {origin} in the desktop keyring?"
        ))));
        d.add_button("Never for this site", Response::Reject);
        d.add_button("Save", Response::Accept);
        d.show_all();
        let answer = d.run();
        d.close();
        match answer {
            Response::Accept => passwords::save(origin, user, password),
            Response::Reject => passwords::never_save(origin),
            _ => Ok(()),
        }
    }
    fn manage_passwords(&self) -> Result<()> {
        let d = self.dialog("Passwords");
        let picker = gtk::ComboBoxText::new();
        let logins = passwords::logins();
        let never = passwords::never_sites();
        for l in &logins {
            picker.append_text(&format!("{}  ·  {}", l.origin, l.username));
        }
        for site in &never {
            picker.append_text(&format!("Never save  ·  {site}"));
        }
        if logins.is_empty() && never.is_empty() {
            self.import_message("No saved passwords or exceptions.", gtk::MessageType::Info);
            return Ok(());
        }
        picker.set_active(Some(0));
        d.content_area().add(&picker);
        let copy = d.add_button("Copy password", Response::Apply);
        let remove = d.add_button("Remove", Response::Reject);
        let count = logins.len();
        let update = move |p: &gtk::ComboBoxText| {
            let login = p.active().is_some_and(|i| (i as usize) < count);
            copy.set_sensitive(login);
            if let Some(button) = remove.downcast_ref::<gtk::Button>() {
                button.set_label(if login { "Remove" } else { "Allow offers" });
            }
        };
        update(&picker);
        picker.connect_changed(update);
        d.show_all();
        let response = d.run();
        d.close();
        let Some(i) = picker.active().map(|n| n as usize) else {
            return Ok(());
        };
        if let Some(l) = logins.get(i) {
            if response == Response::Apply {
                self.copy_text(&passwords::password(&l.origin, &l.username)?);
            } else if response == Response::Reject
                && self.confirm(&format!("Remove saved password for {}?", l.origin))
            {
                passwords::remove(&l.origin, &l.username)?;
            }
        } else if response == Response::Reject {
            passwords::allow_offers(&never[i - count])?;
        }
        Ok(())
    }
}
