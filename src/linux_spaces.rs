use std::rc::Rc;

use anyhow::{Context, Result, ensure};
use gtk::{glib, prelude::*};

use crate::{
    address::{interpret_address, web_url},
    workspaces::{AddressAction, SavedTab, Session},
};

use super::{Browser, Tab, WebView};

impl Tab {
    pub(super) fn snapshot(&self) -> SavedTab {
        if let Some(saved) = self.saved.borrow().as_ref() {
            return SavedTab {
                pinned: self.pinned.get(),
                ..saved.clone()
            };
        }
        SavedTab {
            url: self
                .web_view()
                .and_then(|view| view.uri())
                .and_then(|url| web_url(&url))
                .map(Into::into)
                .unwrap_or_else(|| self.requested_url.borrow().clone()),
            title: self.label.text().to_string(),
            split: self
                .split
                .borrow()
                .as_ref()
                .and_then(WebView::uri)
                .and_then(|url| web_url(&url))
                .map(Into::into)
                .or_else(|| self.split_url.borrow().clone()),
            pinned: self.pinned.get(),
        }
    }
}

impl Browser {
    pub(super) fn prompt_address_action(self: &Rc<Self>, action: AddressAction) {
        self.dismiss_suggestions();
        let accept = if action == AddressAction::Split {
            "Open"
        } else {
            "Save"
        };
        let dialog = gtk::Dialog::with_buttons(
            Some(action.hint()),
            Some(&self.window),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                (accept, gtk::ResponseType::Accept),
            ],
        );
        let entry = gtk::Entry::new();
        entry.set_width_chars(40);
        entry.set_margin_top(16);
        entry.set_margin_bottom(16);
        entry.set_margin_start(16);
        entry.set_margin_end(16);
        entry.set_activates_default(true);
        dialog.set_default_response(gtk::ResponseType::Accept);
        dialog.content_area().add(&entry);
        let browser = Rc::downgrade(self);
        dialog.connect_response(move |dialog, result| {
            let input = entry.text();
            // Read the entry before destroying the dialog and its children.
            unsafe { dialog.destroy() };
            if result == gtk::ResponseType::Accept
                && let Some(browser) = browser.upgrade()
            {
                browser.report(browser.submit_address_action(action, &input));
            }
        });
        dialog.show_all();
    }

    pub(super) fn submit_address_action(
        self: &Rc<Self>,
        action: AddressAction,
        input: &str,
    ) -> Result<()> {
        match action {
            AddressAction::Split => {
                let url = interpret_address(input, self.search.borrow().engine)
                    .context("Enter a web address for split view.")?;
                self.open_split(url.as_str())?;
            }
            AddressAction::WorkspaceName | AddressAction::EmptyWorkspace => {
                ensure!(
                    !self.private,
                    "Workspaces are available in regular windows."
                );
                if action == AddressAction::EmptyWorkspace {
                    self.save_before_switching()?;
                    let name = self.workspaces.save_new(input, Session::default())?;
                    self.switch_workspace(name, Session::default());
                } else {
                    self.save_current_workspace()?;
                    self.workspace.replace(Some(
                        self.workspaces.save_new(input, self.workspace_session())?,
                    ));
                    if let Some(index) = self.notebook.current_page() {
                        self.update(index as usize, false);
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn open_split(self: &Rc<Self>, url: &str) -> Result<()> {
        let tab = self
            .current()
            .filter(|tab| tab.view.borrow().is_some())
            .context("Open a page before starting split view.")?;
        if tab.split.borrow().is_none() {
            tab.split_box.show();
            tab.panes
                .set_position((tab.panes.allocated_width() / 2).max(1));
            #[cfg(feature = "embedded-chromium")]
            let view = {
                let widget = gtk::DrawingArea::new();
                tab.split_box.pack_start(&widget, true, true, 0);
                widget.show();
                widget.realize();
                match WebView::create(widget.clone(), tab.protection.get()) {
                    Ok(view) => view,
                    Err(error) => {
                        tab.split_box.remove(&widget);
                        tab.split_box.hide();
                        return Err(error);
                    }
                }
            };
            #[cfg(not(feature = "embedded-chromium"))]
            let view = {
                use webkit2gtk::{
                    LoadEvent, NavigationPolicyDecision, PolicyDecisionType, prelude::*,
                };
                let view = WebView::with_context(&self.context);
                let browser = Rc::downgrade(self);
                view.connect_decide_policy(move |_, decision, kind| {
                    if !matches!(
                        kind,
                        PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction
                    ) {
                        return false;
                    }
                    let Some(decision) = decision.downcast_ref::<NavigationPolicyDecision>() else {
                        return false;
                    };
                    let url = decision
                        .navigation_action()
                        .and_then(|action| action.request())
                        .and_then(|request| request.uri())
                        .and_then(|uri| web_url(uri.as_str()));
                    if kind == PolicyDecisionType::NewWindowAction {
                        decision.ignore();
                        if let (Some(browser), Some(url)) = (browser.upgrade(), url) {
                            browser.add_tab(false);
                            browser.navigate(url.as_str());
                        }
                        return true;
                    }
                    if url.is_none() {
                        decision.ignore();
                        return true;
                    }
                    false
                });
                let owner = Rc::downgrade(&tab);
                view.connect_load_changed(move |view, event| {
                    if let Some(tab) = owner.upgrade() {
                        if event == LoadEvent::Committed && !tab.protection.get() {
                            super::apply_blocking(view, false, false, &tab);
                        }
                        if event == LoadEvent::Finished && tab.protection.get() {
                            super::apply_cosmetic_filter(view);
                        }
                    }
                });
                tab.split_box.pack_start(&view, true, true, 0);
                view.show();
                view
            };
            #[cfg(feature = "embedded-chromium")]
            if tab.web_view().is_some_and(|v| v.page.muted()) {
                view.page.set_muted(true);
            }
            tab.split.replace(Some(view));
        }
        if let Some(view) = tab.split.borrow().as_ref() {
            view.load_uri(url);
        }
        tab.split_url.replace(Some(url.into()));
        Ok(())
    }

    pub(super) fn close_split(&self) {
        if let Some(tab) = self.current() {
            let view = tab.split.borrow_mut().take();
            if let Some(view) = view {
                #[cfg(feature = "embedded-chromium")]
                let widget = view.widget.clone();
                #[cfg(not(feature = "embedded-chromium"))]
                let widget = view.clone();
                drop(view);
                tab.split_box.remove(&widget);
            }
            tab.split_url.take();
            tab.split_box.hide();
            #[cfg(feature = "embedded-chromium")]
            tab.update_badge();
            if let Some(view) = tab.web_view() {
                view.grab_focus();
            }
        }
    }

    #[cfg(feature = "embedded-chromium")]
    pub(super) fn poll_split(self: &Rc<Self>, tab: &Tab) {
        use crate::chromium::Event;
        use cef::sys::cef_event_flags_t as Flags;
        let events = tab
            .split
            .borrow()
            .as_ref()
            .map(|view| view.page.state.take_events());
        let Some(events) = events else { return };
        for event in events {
            match event {
                Event::Changed => {
                    tab.update_badge();
                    if let Some(view) = tab.split.borrow().as_ref() {
                        view.show_when_ready();
                    }
                }
                Event::SiteIconChanged => self.refresh_suggestion_icons(),
                Event::Permission(request) => self.ask_permission(request),
                Event::ContextMenu(menu) => match tab.split.borrow().as_ref() {
                    Some(view) => self.show_context_menu(menu, &view.widget),
                    None => crate::chromium::answer_context_menu(menu, None),
                },
                Event::Copy(text) => self.copy_text(&text),
                Event::Search(text) => self.search_web(&text),
                Event::Open(url) => {
                    self.add_tab(false);
                    self.navigate(&url);
                }

                Event::InsecureFallback(url) => self.insecure_fallback(tab, true, &url),
                Event::Notice(text) => self.import_message(&text, gtk::MessageType::Info),
                Event::Password {
                    origin,
                    username,
                    password,
                } => self.report(self.offer_login(&origin, &username, &password)),
                Event::Shortcut { key, modifiers } => {
                    if !self
                        .current()
                        .is_some_and(|current| std::ptr::eq(current.as_ref(), tab))
                    {
                        continue;
                    }
                    let control = modifiers & Flags::EVENTFLAG_CONTROL_DOWN.0 as u32 != 0;
                    let shift = modifiers & Flags::EVENTFLAG_SHIFT_DOWN.0 as u32 != 0;
                    match (control, key) {
                        (true, 0x41) if shift => self.search_tabs(),
                        (true, 0x30 | 0x60 | 0xbb | 0x6b | 0xbd | 0x6d) => {
                            if let Some(view) = tab.split.borrow().as_ref() {
                                let zoom = match key {
                                    0x30 | 0x60 => 1.0,
                                    0xbb | 0x6b => view.zoom_level() + 0.1,
                                    _ => view.zoom_level() - 0.1,
                                };
                                view.set_zoom_level(zoom);
                            }
                        }
                        (true, 0x46) => self.open_find(),
                        (false, 0x72) => self.find_step(!shift),
                        (true, 0x4c) => self.focus_address(),
                        (true, 0x54) if shift => self.reopen_closed_tab(),
                        (true, 0x44) => self.report(self.toggle_bookmark()),
                        (true, 0x4f) => self.report(self.show_bookmarks()),
                        (true, 0x54) => {
                            self.add_tab(false);
                            self.focus_address();
                        }
                        (true, 0x57) => self.close_current(),
                        (true, 0x4e) => self.launch_window(shift),
                        (true, 0xbc) => self.open_settings(),
                        (false, 0x7a) => self.toggle_fullscreen(),
                        _ => {
                            if let Some(view) = tab.split.borrow().as_ref() {
                                match (control, key) {
                                    (true, 0x52) | (false, 0x74) => view.reload(),
                                    (false, 0x25) => view.go_back(),
                                    (false, 0x27) => view.go_forward(),
                                    (false, 0x7b) => view.page.toggle_dev_tools(),
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn queue_saved_tab(self: &Rc<Self>, index: u32) {
        let Some(tab) = self.tabs.borrow().get(index as usize).cloned() else {
            return;
        };
        if tab.saved.borrow().is_none() {
            return;
        }
        let browser = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(browser) = browser.upgrade() else {
                return;
            };
            if !browser
                .current()
                .is_some_and(|current| Rc::ptr_eq(&tab, &current))
            {
                return;
            }
            let Some(saved) = tab.saved.take() else {
                return;
            };
            if !saved.url.is_empty() {
                browser.navigate(&saved.url);
                if tab.view.borrow().is_none() {
                    tab.saved.replace(Some(saved));
                    return;
                }
                if let Some(url) = saved.split {
                    browser.report(browser.open_split(&url));
                }
            }
        });
    }

    pub(super) fn workspace_session(&self) -> Session {
        let tabs = self.tabs.borrow();
        let active = self
            .notebook
            .current_page()
            .map_or(0, |index| index as usize)
            .min(tabs.len());
        let active = tabs[..active].iter().filter(|tab| !tab.settings).count();
        let tabs = tabs
            .iter()
            .filter(|tab| !tab.settings)
            .map(|tab| tab.snapshot())
            .collect();
        Session {
            tabs,
            active,
            workspace: None,
        }
    }

    pub(super) fn save_current_workspace(&self) -> Result<()> {
        if !self.private
            && let Some(name) = self.workspace.borrow().as_ref()
        {
            self.workspaces.save(name, self.workspace_session())?;
        }
        Ok(())
    }

    pub(super) fn show_workspaces(self: &Rc<Self>) -> Result<()> {
        if self.private {
            return Ok(());
        }
        let spaces = self.workspaces.load()?;
        let dialog = gtk::Dialog::with_buttons(
            Some("Workspaces"),
            Some(&self.window),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("_New empty…", gtk::ResponseType::Other(1)),
                ("_Save tabs as…", gtk::ResponseType::Apply),
                ("_Open", gtk::ResponseType::Accept),
            ],
        );
        let picker = gtk::ComboBoxText::new();
        picker.set_margin_top(16);
        picker.set_margin_bottom(16);
        picker.set_margin_start(16);
        picker.set_margin_end(16);
        for space in &spaces {
            picker.append_text(&space.name);
        }
        picker.set_active(
            self.workspace
                .borrow()
                .as_ref()
                .and_then(|name| {
                    spaces
                        .iter()
                        .position(|space| space.name == *name)
                        .map(|index| index as u32)
                })
                .or_else(|| (!spaces.is_empty()).then_some(0)),
        );
        dialog.set_response_sensitive(gtk::ResponseType::Accept, !spaces.is_empty());
        dialog.set_default_response(gtk::ResponseType::Accept);
        dialog.content_area().add(&picker);
        let browser = Rc::downgrade(self);
        dialog.connect_response(move |dialog, result| {
            let selected = picker.active();
            // The selection has been copied and the picker is no longer needed.
            unsafe { dialog.destroy() };
            let Some(browser) = browser.upgrade() else {
                return;
            };
            if result == gtk::ResponseType::Apply {
                browser.prompt_address_action(AddressAction::WorkspaceName);
            } else if result == gtk::ResponseType::Other(1) {
                browser.prompt_address_action(AddressAction::EmptyWorkspace);
            } else if result == gtk::ResponseType::Accept
                && let Some(index) = selected
            {
                let selected = &spaces[index as usize];
                if browser.workspace.borrow().as_deref() == Some(&selected.name) {
                    return;
                }
                let result = browser.save_before_switching();
                if result.is_ok() {
                    browser.switch_workspace(selected.name.clone(), selected.session.clone());
                }
                browser.report(result);
            }
        });
        dialog.show_all();
        Ok(())
    }

    pub(super) fn save_before_switching(&self) -> Result<()> {
        if self.workspace.borrow().is_some() {
            return self.save_current_workspace();
        }
        let session = self.workspace_session();
        if session.tabs.iter().any(|tab| !tab.url.is_empty()) {
            self.workspaces.save_personal(session)?;
        }
        Ok(())
    }

    pub(super) fn switch_workspace(self: &Rc<Self>, name: String, session: Session) {
        self.restore_tabs(Some(name), session);
    }
    pub(super) fn restore_tabs(self: &Rc<Self>, name: Option<String>, session: Session) {
        self.switching_workspace.set(true);
        self.active_tab.borrow_mut().take();
        let old = std::mem::take(&mut *self.tabs.borrow_mut());
        for _ in &old {
            self.notebook.remove_page(Some(0));
        }
        drop(old);
        for saved in session.tabs {
            self.add_tab_with_saved(false, Some(saved));
        }
        if self.tabs.borrow().is_empty() {
            self.add_tab(false);
        }
        self.workspace.replace(name);
        self.switching_workspace.set(false);
        let index = session.active.min(self.tabs.borrow().len() - 1) as u32;
        self.notebook.set_current_page(Some(index));
        self.active_tab
            .replace(self.tabs.borrow().get(index as usize).cloned());
        self.layout_toolbar(self.window.allocated_width());
        self.update(index as usize, true);
        self.queue_saved_tab(index);
    }
}
