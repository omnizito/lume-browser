use std::{cell::Cell, sync::atomic::Ordering::Relaxed};

use anyhow::{Context, Result};
use cef::rc::Rc;
use cef::{BrowserHost, ImplBrowser, ImplBrowserHost, ImplCookieManager, ImplRequestContext};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, MapWindowPoints, SetWindowRgn},
    UI::HiDpi::GetDpiForWindow,
    UI::WindowsAndMessaging::{
        DestroyWindow, MoveWindow, SW_HIDE, SW_SHOWNA, SetParent, ShowWindow, WS_VISIBLE,
    },
};

use crate::{chromium, ui};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

pub struct PageState {
    pub blocked: Cell<u32>,
    pub loading: Cell<bool>,
    pub ready: Cell<bool>,
}

pub struct Page {
    inner: chromium::Page,
    window: HWND,
    pub state: PageState,
    visible: Cell<bool>,
    bounds: Cell<Rect>,
    radius: Cell<i32>,
}

impl Drop for Page {
    fn drop(&mut self) {
        // Tear down the embedded window so closing a page cannot close Lume itself.
        unsafe { DestroyWindow(self.window) };
    }
}

impl Page {
    pub fn create(window: HWND, bounds: Rect, enabled: bool) -> Result<Self> {
        let mut context =
            cef::request_context_get_global_context().context("Chromium has no browser profile")?;
        let parent = cef::sys::HWND(window.cast());
        let mut info = cef::WindowInfo::default().set_as_child(parent, &dimensions(bounds));
        info.style &= !WS_VISIBLE;
        info.runtime_style = chromium::runtime_style();
        let inner = chromium::Page::create(info, &mut context, enabled)?;
        let window = inner
            .browser
            .host()
            .context("Chromium has no tab host")?
            .window_handle()
            .0
            .cast();
        unsafe { ShowWindow(window, SW_HIDE) };
        Ok(Self {
            inner,
            window,
            visible: Cell::new(false),
            bounds: Cell::new(bounds),
            radius: Cell::new(0),
            state: PageState {
                blocked: Cell::new(0),
                loading: Cell::new(false),
                ready: Cell::new(false),
            },
        })
    }

    fn host(&self) -> Option<BrowserHost> {
        self.inner.browser.host()
    }

    pub fn poll(&self) -> std::collections::VecDeque<chromium::Event> {
        self.state.ready.set(self.inner.state.ready.load(Relaxed));
        self.state
            .loading
            .set(self.inner.state.loading.load(Relaxed));
        self.state
            .blocked
            .set(self.inner.state.blocked.load(Relaxed));
        self.inner.state.take_events()
    }

    pub fn title(&self) -> String {
        self.inner.title()
    }
    pub fn source(&self) -> String {
        self.inner.uri().unwrap_or_default()
    }

    pub fn sample_heap(&self) -> Option<chromium::HeapSample> {
        self.inner.sample_heap()
    }

    pub fn reparent(&self, parent: HWND) -> Result<()> {
        if unsafe { SetParent(self.window, parent) }.is_null() {
            return Err(std::io::Error::last_os_error())
                .context("Could not move the Chromium page");
        }
        Ok(())
    }
    pub fn is_visible(&self) -> bool {
        self.visible.get()
    }
    pub fn reload(&self) {
        self.inner.browser.reload();
    }
    pub fn back(&self) {
        self.inner.browser.go_back();
    }
    pub fn forward(&self) {
        self.inner.browser.go_forward();
    }
    pub fn can_go_back(&self) -> bool {
        self.inner.browser.can_go_back() != 0
    }
    pub fn can_go_forward(&self) -> bool {
        self.inner.browser.can_go_forward() != 0
    }
    pub fn focus(&self) {
        if let Some(host) = self.host() {
            host.set_focus(1);
        }
    }
    pub fn restore_memory_target(&self) {}
    pub fn set_protection(&self, enabled: bool) {
        self.inner.state.enabled.store(enabled, Relaxed);
    }

    pub fn zoom(&self) -> f64 {
        self.inner.zoom_factor()
    }
    /// Zooms the page and remembers the zoom for its site.
    pub fn set_zoom(&self, value: f64) -> Result<()> {
        self.inner.set_zoom_factor(value.clamp(0.25, 4.0));
        Ok(())
    }
    pub fn audible(&self) -> bool {
        self.inner.audible()
    }
    pub fn muted(&self) -> bool {
        self.inner.muted()
    }
    pub fn set_muted(&self, muted: bool) {
        self.inner.set_muted(muted);
    }
    pub fn cookies(&self) -> u32 {
        self.inner.state.cookies.load(Relaxed)
    }
    pub fn clear_site_data(&self) -> Result<()> {
        self.inner.clear_site_data()
    }
    pub fn toggle_reader(&self) {
        self.inner.toggle_reader();
    }
    pub fn picture_in_picture(&self) {
        self.inner.picture_in_picture();
    }

    pub fn find(&self, text: &str, forward: bool, next: bool) {
        self.inner.find(text, forward, next);
    }
    pub fn stop_find(&self) {
        self.inner.stop_find();
    }
    pub fn find_result(&self) -> (u32, u32) {
        self.inner.find_result()
    }

    /// Converts a point in page coordinates to client coordinates of window.
    pub fn client_point(&self, window: HWND, x: i32, y: i32) -> (i32, i32) {
        let dpi = unsafe { GetDpiForWindow(self.window) }.max(96) as i32;
        let mut point = POINT {
            x: x * dpi / 96,
            y: y * dpi / 96,
        };
        unsafe { MapWindowPoints(self.window, window, &mut point, 1) };
        (point.x, point.y)
    }

    pub fn toggle_dev_tools(&self) {
        self.inner.toggle_dev_tools();
    }

    pub fn print(&self) -> Result<()> {
        if let Some(host) = self.host() {
            host.print();
        }
        Ok(())
    }

    pub fn clear_browsing_data(&self, window: HWND) -> Result<()> {
        let context = self
            .host()
            .and_then(|host| host.request_context())
            .context("Chromium has no browser profile")?;
        if let Some(cookies) = context.cookie_manager(None) {
            cookies.delete_cookies(None, None, None);
        }
        let mut complete = CacheCleared::new(window as usize);
        context.clear_http_cache(Some(&mut complete));
        Ok(())
    }

    pub fn set_visible(&self, visible: bool) {
        if self.visible.replace(visible) != visible {
            unsafe {
                ShowWindow(self.window, if visible { SW_SHOWNA } else { SW_HIDE });
            }
        }
    }

    pub fn place(&self, bounds: Rect, size: (i32, i32), radius: i32) {
        let before = self.bounds.replace(bounds);
        if before != bounds {
            let rect = dimensions(bounds);
            unsafe { MoveWindow(self.window, rect.x, rect.y, rect.width, rect.height, 1) };
        }
        let old_radius = self.radius.replace(radius);
        if old_radius == radius
            && (radius == 0 || (before.width, before.height) == (bounds.width, bounds.height))
        {
            return;
        }
        unsafe {
            let region = if radius == 0 {
                std::ptr::null_mut()
            } else {
                CreateRoundRectRgn(0, 0, size.0 + 1, size.1 + 1, radius * 2, radius * 2)
            };
            if SetWindowRgn(self.window, region, 1) == 0 && !region.is_null() {
                DeleteObject(region);
            }
        }
    }
}

pub fn navigate(page: &Page, url: &str) -> Result<()> {
    page.inner.navigate(url)
}

fn dimensions(bounds: Rect) -> cef::Rect {
    cef::Rect {
        x: bounds.x,
        y: bounds.y,
        width: bounds.width,
        height: bounds.height,
    }
}

use cef::{
    CompletionCallback, ImplCompletionCallback, WrapCompletionCallback, wrap_completion_callback,
};
wrap_completion_callback! {
    struct CacheCleared { window: usize }
    impl CompletionCallback {
        fn on_complete(&self) { ui::post(self.window as HWND, ui::Event::DataCleared(Ok(()))); }
    }
}
