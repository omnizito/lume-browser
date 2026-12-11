use super::*;
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};

pub(super) struct TabDrag {
    id: u64,
    start: POINT,
    active: bool,
}

enum Target {
    Tabs(usize),
    Split(usize),
}

fn split_source(tab: &Tab) -> bool {
    tab.split_url.is_none() && web_url(&tab.url).is_some()
}

fn point(lp: LPARAM) -> POINT {
    POINT {
        x: lp as i16 as i32,
        y: (lp >> 16) as i16 as i32,
    }
}

fn browser_at(screen: POINT) -> HWND {
    unsafe { GetAncestor(WindowFromPoint(screen), GA_ROOT) }
}

fn place_detached_window(window: HWND, screen: POINT) {
    let mut bounds = RECT::default();
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let nearest = MonitorFromPoint(screen, MONITOR_DEFAULTTONEAREST);
        if GetWindowRect(window, &mut bounds) == 0 || GetMonitorInfoW(nearest, &mut monitor) == 0 {
            return;
        }
        let work = monitor.rcWork;
        let width = (bounds.right - bounds.left).min(work.right - work.left);
        let height = (bounds.bottom - bounds.top).min(work.bottom - work.top);
        SetWindowPos(
            window,
            null_mut(),
            (screen.x - 100).clamp(work.left, work.right - width),
            (screen.y - 14).clamp(work.top, work.bottom - height),
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

impl App {
    pub(super) fn begin_tab_drag(&mut self, lp: LPARAM) {
        let start = point(lp);
        let layout = self.layout();
        let Some(tab) = layout.tab_at(start.x, start.y) else {
            return;
        };
        if self.tabs[tab.index].settings
            || (tab.index == self.active && paint::inside(tab.close, start.x, start.y))
        {
            return;
        }
        self.tab_drag = Some(TabDrag {
            id: self.tabs[tab.index].id,
            start,
            active: false,
        });
        unsafe {
            SetFocus(self.window);
            SetCapture(self.window);
        }
    }

    pub(super) fn update_tab_drag(&mut self, lp: LPARAM) -> bool {
        let Some(drag) = self.tab_drag.as_mut() else {
            return false;
        };
        let mut screen = point(lp);
        if !drag.active {
            drag.active = unsafe {
                (screen.x - drag.start.x).abs() >= GetSystemMetrics(SM_CXDRAG).max(4)
                    || (screen.y - drag.start.y).abs() >= GetSystemMetrics(SM_CYDRAG).max(4)
            };
            if !drag.active {
                return true;
            }
        }
        let id = drag.id;
        self.dismiss_suggestions();
        unsafe { ClientToScreen(self.window, &mut screen) };
        let target = browser_at(screen);
        let same = target == self.window;
        let split = |app: &App| {
            let source = same.then_some(id);
            matches!(app.tab_drop_target(screen, source), Some(Target::Split(_)))
        };
        let can_split = self
            .tabs
            .iter()
            .any(|tab| tab.id == id && split_source(tab))
            && if same {
                split(self)
            } else {
                WINDOWS.with_borrow(|windows| {
                    windows.get(&(target as usize)).is_some_and(|app| {
                        app.try_borrow()
                            .is_ok_and(|app| app.private == self.private && split(&app))
                    })
                })
            };
        unsafe {
            SetCursor(LoadCursorW(
                null_mut(),
                if can_split { IDC_SIZEWE } else { IDC_SIZEALL },
            ))
        };
        true
    }

    pub(super) fn cancel_tab_drag(&mut self) {
        self.tab_drag.take();
        unsafe {
            if GetCapture() == self.window {
                ReleaseCapture();
            }
            SetCursor(LoadCursorW(null_mut(), IDC_ARROW));
        }
    }

    pub(super) fn end_tab_drag(&mut self, lp: LPARAM) -> Option<Result<()>> {
        let drag = self.tab_drag.take()?;
        self.cancel_tab_drag();
        if !drag.active {
            return None;
        }
        let mut screen = point(lp);
        unsafe { ClientToScreen(self.window, &mut screen) };
        Some(self.drop_tab(drag.id, screen))
    }

    fn tab_drop_target(&self, mut screen: POINT, exclude: Option<u64>) -> Option<Target> {
        unsafe { ScreenToClient(self.window, &mut screen) };
        let layout = self.layout();
        if layout.fullscreen {
            return None;
        }
        let tab_bottom = layout.tabs.first()?.area.bottom;
        if screen.y >= 0 && screen.y < tab_bottom && screen.x < layout.caption[0].left {
            let index = layout
                .tabs
                .iter()
                .find(|tab| screen.x < (tab.area.left + tab.area.right) / 2)
                .map_or(self.tabs.len(), |tab| tab.index);
            return Some(Target::Tabs(index));
        }
        let mut edge = layout.content;
        edge.left = edge.right - (edge.right - edge.left) / 3;
        if !paint::inside(edge, screen.x, screen.y) {
            return None;
        }
        let can_split = |tab: &Tab| {
            Some(tab.id) != exclude
                && !tab.settings
                && tab.split_url.is_none()
                && (tab.page.is_some() || web_url(&tab.url).is_some())
        };
        let active = &self.tabs[self.active];
        if can_split(active) {
            Some(Target::Split(self.active))
        } else if Some(active.id) == exclude {
            self.tabs.iter().position(can_split).map(Target::Split)
        } else {
            None
        }
    }

    fn drop_tab(&mut self, id: u64, screen: POINT) -> Result<()> {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return Ok(());
        };
        let target = browser_at(screen);
        if target == self.window {
            match self.tab_drop_target(screen, Some(id)) {
                Some(Target::Tabs(slot)) => {
                    let active = self.tabs[self.active].id;
                    let tab = self.tabs.remove(index);
                    self.tabs.insert(slot - usize::from(slot > index), tab);
                    self.active = self.tabs.iter().position(|tab| tab.id == active).unwrap();
                    self.keep_pinned_first();
                    self.resize();
                }
                Some(Target::Split(slot)) if split_source(&self.tabs[index]) => {
                    self.switch(slot);
                    let url = self.tabs[index].url.clone();
                    if self.tabs[self.active].page.is_some() {
                        if let Some(page) = self.tabs[index].page.take() {
                            page.set_visible(false);
                            page.set_protection(self.tabs[self.active].protection);
                            self.tabs[self.active].split = Some(page);
                            self.tabs[self.active].split_url = Some(url);
                        } else {
                            self.open_split(&url)?;
                        }
                        self.remove_moved_tab(index);
                        self.show_active();
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        let existing = Self::window_state(target);
        if let Some(state) = existing {
            let Ok(mut destination) = (unsafe { &*state }).try_borrow_mut() else {
                return Ok(());
            };
            if destination.private != self.private {
                return Ok(());
            }
            if let Some(drop) = destination.tab_drop_target(screen, None) {
                self.transfer_tab(index, &mut destination, drop)?;
            }
        } else {
            let window = create_browser_window()?;
            let state = Self::window_state(window).context("The new browser window closed")?;
            let mut destination = unsafe { &*state }.borrow_mut();
            if let Err(error) = self.transfer_tab(index, &mut destination, Target::Tabs(0)) {
                unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
                return Err(error);
            }
            place_detached_window(window, screen);
        }
        Ok(())
    }

    fn window_state(window: HWND) -> Option<*const RefCell<App>> {
        WINDOWS.with_borrow(|windows| {
            windows
                .get(&(window as usize))
                .map(|app| &**app as *const _)
        })
    }

    fn transfer_tab(&mut self, index: usize, destination: &mut App, target: Target) -> Result<()> {
        let source = &self.tabs[index];
        if let Target::Split(slot) = target {
            if !split_source(source) {
                return Ok(());
            }
            destination.switch(slot);
            if destination.tabs[slot].page.is_none() {
                return Ok(());
            }
            let url = self.tabs[index].url.clone();
            if let Some(page) = self.tabs[index].page.as_ref() {
                page.reparent(destination.window)?;
                page.set_visible(false);
                page.set_protection(destination.tabs[slot].protection);
                destination.tabs[slot].split = self.tabs[index].page.take();
                destination.tabs[slot].split_url = Some(url);
            } else {
                destination.open_split(&url)?;
            }
        } else if let Target::Tabs(slot) = target {
            if let Some(page) = &source.page {
                page.reparent(destination.window)?;
            }
            if let Some(side) = &source.split
                && let Err(error) = side.reparent(destination.window)
            {
                if let Some(page) = &source.page {
                    page.reparent(self.window)?;
                }
                return Err(error);
            }
            if index == self.active {
                self.leave_active();
            }
            self.hide_page(index);
            let mut moved = std::mem::replace(&mut self.tabs[index], Tab::new(self.next_id));
            moved.id = destination.next_id;
            destination.next_id += 1;
            destination.leave_active();
            if destination.tabs.len() == 1
                && destination.tabs[0].is_blank()
                && destination.tabs[0].address_draft.is_empty()
            {
                destination.tabs[0] = moved;
            } else {
                destination.hide_page(destination.active);
                destination.tabs.insert(slot, moved);
                destination.active = slot;
            }
        }
        self.remove_moved_tab(index);
        let result = destination.load_saved_tab();
        destination.show_active();
        unsafe { SetForegroundWindow(destination.window) };
        result
    }

    fn remove_moved_tab(&mut self, index: usize) {
        if self.tabs.len() == 1 {
            self.tabs[index] = Tab::new(self.next_id);
            self.next_id += 1;
        }
        self.close_tab(index);
    }
}
