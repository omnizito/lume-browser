use anyhow::{Context, Result, ensure};
use windows_sys::Win32::{
    Foundation::RECT,
    UI::{
        Controls::EM_SETCUEBANNER,
        WindowsAndMessaging::{SendMessageW, SetWindowTextW},
    },
};

use crate::{
    address::{interpret_address, web_url},
    preferences::Switch,
    workspaces::{AddressAction, SavedTab, Session},
};

use super::{App, Tab, edit_address_silently, navigate, popup, wide};

impl App {
    pub(super) fn begin_address_action(&mut self, action: AddressAction) {
        self.dismiss_suggestions();
        self.address_action = Some(action);
        unsafe {
            SendMessageW(
                self.address,
                EM_SETCUEBANNER,
                1,
                wide(action.hint()).as_ptr() as isize,
            );
            edit_address_silently(|| SetWindowTextW(self.address, wide("").as_ptr()));
        }
        self.focus_address();
    }

    pub(super) fn finish_address_action(&mut self) -> Option<AddressAction> {
        let action = self.address_action.take()?;
        unsafe {
            SendMessageW(
                self.address,
                EM_SETCUEBANNER,
                1,
                wide("Search or enter an address").as_ptr() as isize,
            );
        }
        Some(action)
    }

    pub(super) fn submit_address_action(
        &mut self,
        action: AddressAction,
        input: &str,
    ) -> Result<()> {
        match action {
            AddressAction::Split => {
                let url = interpret_address(input, self.search.engine)
                    .context("Enter a web address for split view.")?;
                self.open_split(url.as_str())?;
                self.focus_content();
            }
            AddressAction::WorkspaceName | AddressAction::EmptyWorkspace => {
                ensure!(
                    !self.private,
                    "Workspaces are available in regular windows."
                );
                if action == AddressAction::EmptyWorkspace {
                    self.save_before_switching()?;
                    let name = self.workspaces.save_new(input, Session::default())?;
                    self.switch_workspace(name, Session::default())?;
                } else {
                    self.save_current_workspace()?;
                    self.workspace =
                        Some(self.workspaces.save_new(input, self.workspace_session())?);
                    self.update_window_title();
                }
            }
        }
        Ok(())
    }

    pub(super) fn open_split(&mut self, url: &str) -> Result<()> {
        ensure!(
            self.tabs[self.active].page.is_some(),
            "Open a page before starting split view."
        );
        if self.tabs[self.active].split.is_none() {
            let bounds = self.layout().web_bounds();
            let page = self.new_page(0, bounds, self.tabs[self.active].protection)?;
            navigate(&page, url)?;
            self.tabs[self.active].split = Some(page);
        } else if let Some(page) = &self.tabs[self.active].split {
            navigate(page, url)?;
        }
        self.tabs[self.active].split_url = Some(url.into());
        self.resize();
        Ok(())
    }

    pub(super) fn close_split(&mut self) {
        let tab = &mut self.tabs[self.active];
        tab.split_url = None;
        tab.split = None;
        self.resize();
        self.focus_content();
    }

    pub(super) fn load_saved_tab(&mut self) -> Result<()> {
        let tab = &self.tabs[self.active];
        if tab.page.is_none()
            && !tab.settings
            && let Some(url) = web_url(&tab.url)
        {
            let side = tab.split_url.clone();
            self.navigate_primary(url.as_str())?;
            if let Some(side) = side {
                self.open_split(&side)?;
            }
        }
        Ok(())
    }

    fn workspace_session(&self) -> Session {
        let tabs = self
            .tabs
            .iter()
            .filter(|tab| !tab.settings)
            .map(|tab| SavedTab {
                url: tab.url.clone(),
                title: tab.title.clone(),
                split: tab
                    .split
                    .as_ref()
                    .and_then(|page| web_url(&page.source()))
                    .map(Into::into)
                    .or_else(|| tab.split_url.clone()),
            })
            .collect();
        let active = self.tabs[..self.active]
            .iter()
            .filter(|tab| !tab.settings)
            .count();
        Session { tabs, active }
    }

    pub(super) fn save_current_workspace(&self) -> Result<()> {
        if let Some(name) = &self.workspace {
            self.workspaces.save(name, self.workspace_session())?;
        }
        Ok(())
    }

    pub(super) fn show_workspaces(&mut self, anchor: RECT) -> Result<()> {
        if self.private {
            return Ok(());
        }
        let spaces = self.workspaces.load()?;
        let mut choices = vec![
            "Save tabs as a workspace…".into(),
            "New empty workspace…".into(),
        ];
        choices.extend(spaces.iter().map(|space| {
            if self.workspace.as_deref() == Some(&space.name) {
                format!("✓ {}", space.name)
            } else {
                space.name.clone()
            }
        }));
        let Some(index) = popup::choose(self.window, anchor, &choices) else {
            return Ok(());
        };
        if index == 0 {
            self.begin_address_action(AddressAction::WorkspaceName);
            return Ok(());
        }
        if index == 1 {
            self.begin_address_action(AddressAction::EmptyWorkspace);
            return Ok(());
        }
        let selected = &spaces[index - 2];
        if self.workspace.as_deref() == Some(&selected.name) {
            return Ok(());
        }
        self.save_before_switching()?;
        self.switch_workspace(selected.name.clone(), selected.session.clone())
    }

    fn save_before_switching(&self) -> Result<()> {
        if self.workspace.is_some() {
            return self.save_current_workspace();
        }
        let session = self.workspace_session();
        if session.tabs.iter().any(|tab| !tab.url.is_empty()) {
            self.workspaces.save_personal(session)?;
        }
        Ok(())
    }

    fn switch_workspace(&mut self, name: String, session: Session) -> Result<()> {
        self.leave_active();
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
            tabs.push(tab);
        }
        if tabs.is_empty() {
            let mut tab = Tab::new(self.next_id);
            self.next_id += 1;
            tab.protection = self.preferences.options.enabled(Switch::Blocking);
            tabs.push(tab);
        }
        for index in 0..self.tabs.len() {
            self.hide_page(index);
        }
        let old_tabs = std::mem::replace(&mut self.tabs, tabs);
        self.active = session.active.min(self.tabs.len() - 1);
        self.workspace = Some(name);
        let result = self.load_saved_tab();
        self.show_active();
        drop(old_tabs);
        result
    }
}
