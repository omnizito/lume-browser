use std::{cell::Cell, ffi::c_void, os::raw::c_ulong, sync::atomic::Ordering::Relaxed};

use anyhow::{Context, Result, ensure};
use cef::{ImplBrowser, ImplBrowserHost, ImplCookieManager, ImplRequestContext};
use gtk::glib::translate::ToGlibPtr;
use gtk::{glib, glib::object::ObjectType, prelude::*};

use crate::chromium;

#[link(name = "gdk-3")]
unsafe extern "C" {
    fn gdk_x11_window_get_xid(window: *mut c_void) -> c_ulong;
}

#[link(name = "X11")]
unsafe extern "C" {
    fn XMoveResizeWindow(
        display: *mut c_void,
        window: c_ulong,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    ) -> i32;
    fn XMapWindow(display: *mut c_void, window: c_ulong) -> i32;
    fn XUnmapWindow(display: *mut c_void, window: c_ulong) -> i32;
    fn XFlush(display: *mut c_void) -> i32;
}

/// Keyring access can wait for an unlock prompt. Keep it off the GTK event loop.
pub fn autofill(frame: cef::Frame, origin: String) {
    use cef::{CefString, ImplFrame};
    glib::MainContext::default().spawn_local(async move {
        let site = origin.clone();
        let Ok(Some((user, password))) =
            gtk::gio::spawn_blocking(move || crate::passwords::login_for(&site)).await
        else {
            return;
        };
        if !chromium::passwords_enabled() || frame.is_valid() == 0 || frame.is_main() == 0 {
            return;
        }
        let current = CefString::from(&frame.url()).to_string();
        if crate::address::web_url(&current)
            .is_some_and(|u| u.origin().ascii_serialization() == origin)
        {
            let fill = crate::page_scripts::password_fill(&origin, &user, &password);
            frame.execute_java_script(Some(&CefString::from(fill.as_str())), None, 0);
        }
    });
}

pub struct View {
    pub widget: gtk::DrawingArea,
    pub page: chromium::Page,
    display: *mut c_void,
    native: c_ulong,
    visible: Cell<bool>,
    resize: Option<glib::SignalHandlerId>,
}

impl View {
    pub fn create(widget: gtk::DrawingArea, enabled: bool) -> Result<Self> {
        let window = widget
            .window()
            .context("Chromium's GTK tab has no native window")?;
        ensure!(
            window.type_().name() == "GdkX11Window",
            "Chromium requires X11 or XWayland"
        );
        window.display().sync();
        let display: *mut c_void = cef::get_xdisplay().cast();
        ensure!(!display.is_null(), "Chromium has no X11 display connection");
        let window_ptr: *mut gtk::gdk::ffi::GdkWindow = window.to_glib_none().0;
        let parent = unsafe { gdk_x11_window_get_xid(window_ptr.cast()) };
        let mut context =
            cef::request_context_get_global_context().context("Chromium has no browser profile")?;
        let rect = cef::Rect {
            x: 0,
            y: 0,
            width: widget.allocated_width().max(1),
            height: widget.allocated_height().max(1),
        };
        let mut info = cef::WindowInfo::default().set_as_child(parent, &rect);
        info.runtime_style = crate::chromium::runtime_style();
        let page = chromium::Page::create(info, &mut context, enabled)?;
        let native = page
            .browser
            .host()
            .context("Chromium has no tab host")?
            .window_handle();
        unsafe {
            XUnmapWindow(display, native);
            XFlush(display);
        }
        let resize = widget.connect_size_allocate(move |_, size| unsafe {
            XMoveResizeWindow(
                display,
                native,
                0,
                0,
                size.width().max(1) as u32,
                size.height().max(1) as u32,
            );
            XFlush(display);
        });
        Ok(Self {
            widget,
            page,
            display,
            native,
            visible: Cell::new(false),
            resize: Some(resize),
        })
    }

    pub fn show_when_ready(&self) {
        if self.page.state.ready.load(Relaxed) && !self.visible.replace(true) {
            unsafe {
                XMapWindow(self.display, self.native);
                XFlush(self.display);
            }
        }
    }

    pub fn title(&self) -> Option<glib::GString> {
        let title = self.page.title();
        (!title.is_empty()).then(|| title.into())
    }
    pub fn uri(&self) -> Option<glib::GString> {
        self.page.uri().map(Into::into)
    }
    pub fn load_uri(&self, url: &str) {
        let _ = self.page.navigate(url);
    }
    pub fn is_loading(&self) -> bool {
        self.page.state.loading.load(Relaxed)
    }
    pub fn estimated_load_progress(&self) -> f64 {
        if self.is_loading() { 0.3 } else { 1.0 }
    }
    pub fn can_go_back(&self) -> bool {
        self.page.browser.can_go_back() != 0
    }
    pub fn can_go_forward(&self) -> bool {
        self.page.browser.can_go_forward() != 0
    }
    pub fn go_back(&self) {
        self.page.browser.go_back();
    }
    pub fn go_forward(&self) {
        self.page.browser.go_forward();
    }
    pub fn reload(&self) {
        self.page.browser.reload();
    }
    pub fn grab_focus(&self) {
        if let Some(host) = self.page.browser.host() {
            host.set_focus(1);
        }
    }
    pub fn print(&self) {
        if let Some(host) = self.page.browser.host() {
            host.print();
        }
    }
    pub fn zoom_level(&self) -> f64 {
        self.page.zoom_factor()
    }
    pub fn set_zoom_level(&self, value: f64) {
        self.page.set_zoom_factor(value);
    }
    pub fn set_protection(&self, enabled: bool) {
        self.page.state.enabled.store(enabled, Relaxed);
        self.reload();
    }
}

impl Drop for View {
    fn drop(&mut self) {
        if let Some(resize) = self.resize.take()
            && unsafe {
                glib::gobject_ffi::g_signal_handler_is_connected(
                    self.widget.as_ptr().cast(),
                    resize.as_raw(),
                ) != 0
            }
        {
            self.widget.disconnect(resize);
        }
    }
}

pub fn clear_browsing_data() {
    if let Some(context) = cef::request_context_get_global_context() {
        if let Some(cookies) = context.cookie_manager(None) {
            cookies.delete_cookies(None, None, None);
        }
        context.clear_http_cache(None);
    }
}
