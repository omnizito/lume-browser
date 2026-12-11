use std::cell::{Cell, RefCell};
use std::num::NonZeroIsize;
use std::rc::Rc;
use std::sync::mpsc;

use adblock::{Engine, request::Request};
use anyhow::{Context, Result};
use raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::core::{HRESULT, HSTRING, Interface, PCWSTR, PWSTR, w};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn},
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
};
use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use crate::{
    address::web_url,
    ui::{Event, post, shortcut},
};

struct Parent(HWND);

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let hwnd = NonZeroIsize::new(self.0 as isize).ok_or(HandleError::Unavailable)?;
        // The parent HWND outlives every child WebView.
        Ok(unsafe {
            WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)))
        })
    }
}

#[derive(Default)]
pub struct PageState {
    pub blocked: Cell<u32>,
    pub enabled: Cell<bool>,
    pub loading: Cell<bool>,
    pub ready: Cell<bool>,
    pending_url: RefCell<String>,
}

pub struct Page {
    pub view: WebView,
    pub web: ICoreWebView2,
    pub state: Rc<PageState>,
    bounds: Cell<wry::Rect>,
    clip: Cell<Option<(wry::Rect, i32)>>,
    visible: Cell<bool>,
}

pub enum ContextEntry {
    Divider,
    Command {
        id: u32,
        label: String,
        hint: String,
        enabled: bool,
        checked: bool,
        children: Vec<ContextEntry>,
    },
}

pub struct PageMenu {
    pub x: i32,
    pub y: i32,
    pub entries: Vec<ContextEntry>,
    args: ICoreWebView2ContextMenuRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

impl PageMenu {
    fn new(args: ICoreWebView2ContextMenuRequestedEventArgs) -> windows::core::Result<Self> {
        unsafe {
            let mut point = windows::Win32::Foundation::POINT::default();
            args.Location(&mut point)?;
            let entries = context_entries(&args.MenuItems()?, true)?;
            let menu = Self {
                x: point.x,
                y: point.y,
                entries,
                deferral: args.GetDeferral()?,
                args,
            };
            menu.args.SetHandled(true)?;
            Ok(menu)
        }
    }

    pub fn select(&self, command: u32) {
        let _ = unsafe { self.args.SetSelectedCommandId(command as i32) };
    }
}

impl Drop for PageMenu {
    fn drop(&mut self) {
        let _ = unsafe { self.deferral.Complete() };
    }
}

fn context_entries(
    items: &ICoreWebView2ContextMenuItemCollection,
    allow_children: bool,
) -> windows::core::Result<Vec<ContextEntry>> {
    unsafe {
        let mut count = 0;
        items.Count(&mut count)?;
        let mut entries = Vec::new();
        for index in 0..count {
            let item = items.GetValueAtIndex(index)?;
            let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND;
            item.Kind(&mut kind)?;
            if kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR {
                entries.push(ContextEntry::Divider);
                continue;
            }
            let mut id = 0;
            item.CommandId(&mut id)?;
            let label = read_string(|value| item.Label(value))?.replace('&', "");
            let hint = read_string(|value| item.ShortcutKeyDescription(value)).unwrap_or_default();
            let mut enabled = false.into();
            item.IsEnabled(&mut enabled)?;
            let mut checked = false.into();
            if matches!(
                kind,
                COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_CHECK_BOX
                    | COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_RADIO
            ) {
                item.IsChecked(&mut checked)?;
            }
            let children = if kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU && allow_children
            {
                context_entries(&item.Children()?, false)?
            } else {
                Vec::new()
            };
            entries.push(ContextEntry::Command {
                id: id as u32,
                label,
                hint,
                enabled: enabled.as_bool()
                    && (kind != COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU
                        || !children.is_empty()),
                checked: checked.as_bool(),
                children,
            });
        }
        Ok(entries)
    }
}

struct ComApartment;

impl ComApartment {
    fn enter() -> Result<Self> {
        unsafe {
            HRESULT(CoInitializeEx(
                std::ptr::null(),
                COINIT_APARTMENTTHREADED as u32,
            ))
            .ok()?;
        }
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn english_environment(context: &WebContext) -> Result<ICoreWebView2Environment> {
    let options = CoreWebView2EnvironmentOptions::default();
    unsafe { options.set_language("en-US".to_owned()) };
    let profile = context
        .data_directory()
        .map(HSTRING::from)
        .unwrap_or_default();
    let (sender, receiver) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                &profile,
                &ICoreWebView2EnvironmentOptions::from(options),
                &handler,
            )
            .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |status, environment| {
            let _ = sender.send(status.map(|()| environment));
            Ok(())
        }),
    )?;
    receiver
        .recv()??
        .context("WebView2 returned no browser environment")
}

impl Page {
    /// In-page search is only implemented for the Chromium engine.
    pub fn find(&self, _text: &str, _forward: bool, _next: bool) {}
    pub fn stop_find(&self) {}
    pub fn find_result(&self) -> (u32, u32) {
        (0, 0)
    }

    /// The legacy WebView2 build ships without developer tools.
    pub fn toggle_dev_tools(&self) {}
    // Features that need the bundled Chromium engine.
    pub fn audible(&self) -> bool {
        false
    }
    pub fn muted(&self) -> bool {
        false
    }
    pub fn set_muted(&self, _muted: bool) {}
    #[allow(dead_code)]
    pub fn cookies(&self) -> u32 {
        0
    }
    #[allow(dead_code)]
    pub fn clear_site_data(&self) -> Result<()> {
        anyhow::bail!("Clearing one site's data needs the Chromium build of Lume")
    }
    pub fn toggle_reader(&self) {}
    pub fn picture_in_picture(&self) {}

    pub fn focus(&self) {
        let _ = self.view.focus();
    }
    pub fn reload(&self) {
        let _ = unsafe { self.web.Reload() };
    }
    pub fn back(&self) {
        let _ = unsafe { self.web.GoBack() };
    }
    pub fn forward(&self) {
        let _ = unsafe { self.web.GoForward() };
    }
    pub fn can_go_back(&self) -> bool {
        let mut value = windows::core::BOOL(0);
        let _ = unsafe { self.web.CanGoBack(&mut value) };
        value.as_bool()
    }
    pub fn can_go_forward(&self) -> bool {
        let mut value = windows::core::BOOL(0);
        let _ = unsafe { self.web.CanGoForward(&mut value) };
        value.as_bool()
    }
    pub fn set_protection(&self, enabled: bool) {
        self.state.enabled.set(enabled);
    }

    pub fn create(
        hwnd: HWND,
        id: u64,
        bounds: wry::Rect,
        context: &mut WebContext,
        engine: Rc<Engine>,
        enabled: bool,
        private: bool,
    ) -> Result<Self> {
        let _apartment = ComApartment::enter().context("Could not initialize COM")?;
        let environment = english_environment(context).context("Could not configure WebView2")?;
        let view = WebViewBuilder::new_with_web_context(context)
            .with_bounds(bounds)
            .with_visible(false)
            .with_focused(false)
            .with_devtools(false)
            .with_incognito(private)
            .with_browser_accelerator_keys(false)
            .with_background_color((255, 255, 255, 255))
            .with_environment(environment)
            .with_navigation_handler(|url| web_url(&url).is_some() || url == "about:blank")
            .with_new_window_req_handler(move |url, _| {
                if web_url(&url).is_some() {
                    post(hwnd, Event::Open(url));
                }
                wry::NewWindowResponse::Deny
            })
            .build_as_child(&Parent(hwnd))
            .context("Could not start WebView2")?;
        let controller = view.controller();
        let web = unsafe { controller.CoreWebView2()? };
        let state = Rc::new(PageState::default());
        state.enabled.set(enabled);
        unsafe {
            let settings = web.Settings()?;
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsStatusBarEnabled(false)?;
        }
        register_events(hwnd, id, &controller, &web, &state, engine)?;
        Ok(Self {
            view,
            web,
            state,
            bounds: Cell::new(bounds),
            clip: Cell::new(None),
            visible: Cell::new(false),
        })
    }

    pub fn source(&self) -> String {
        read_string(|value| unsafe { self.web.Source(value) }).unwrap_or_default()
    }

    pub fn zoom(&self) -> f64 {
        let mut zoom = 1.0;
        let _ = unsafe { self.view.controller().ZoomFactor(&mut zoom) };
        zoom
    }

    pub fn set_zoom(&self, value: f64) -> Result<()> {
        unsafe {
            self.view
                .controller()
                .SetZoomFactor(value.clamp(0.25, 4.0))?;
        }
        Ok(())
    }

    pub fn show_downloads(&self) -> Result<()> {
        unsafe {
            self.web
                .cast::<ICoreWebView2_9>()?
                .OpenDefaultDownloadDialog()?;
        }
        Ok(())
    }

    pub fn print(&self) -> Result<()> {
        unsafe {
            self.web
                .cast::<ICoreWebView2_16>()?
                .ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER)?;
        }
        Ok(())
    }

    pub fn clear_browsing_data(&self, hwnd: HWND) -> Result<()> {
        unsafe {
            let profile = self
                .web
                .cast::<ICoreWebView2_13>()?
                .Profile()?
                .cast::<ICoreWebView2Profile2>()?;
            profile.ClearBrowsingDataAll(&ClearBrowsingDataCompletedHandler::create(Box::new(
                move |result| {
                    post(
                        hwnd,
                        Event::DataCleared(result.map_err(|error| error.message().to_string())),
                    );
                    Ok(())
                },
            )))?;
        }
        Ok(())
    }

    pub fn title(&self) -> String {
        read_string(|value| unsafe { self.web.DocumentTitle(value) }).unwrap_or_default()
    }

    pub fn place(&self, bounds: wry::Rect, size: (i32, i32), radius: i32) {
        if self.bounds.get() != bounds && self.view.set_bounds(bounds).is_ok() {
            self.bounds.set(bounds);
        }
        let clip = (bounds, radius);
        if self.clip.get() == Some(clip) || (radius == 0 && self.clip.get().is_none()) {
            return;
        }
        unsafe {
            let region = if radius == 0 {
                std::ptr::null_mut()
            } else {
                CreateRoundRectRgn(0, 0, size.0 + 1, size.1 + 1, radius * 2, radius * 2)
            };
            if radius != 0 && region.is_null() {
                return;
            }
            if SetWindowRgn(self.view.hwnd().0, region, 1) != 0 {
                self.clip.set((radius != 0).then_some(clip));
            } else if !region.is_null() {
                DeleteObject(region);
            }
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible.get()
    }

    pub fn set_visible(&self, visible: bool) {
        if visible == self.visible.get() {
            return;
        }
        if self.view.set_visible(visible).is_ok() {
            self.visible.set(visible);
        }
    }

    pub fn trim_if_hidden(&self) {
        unsafe {
            if let Ok(web) = self.web.cast::<ICoreWebView2_19>() {
                let _ = web.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
            }
        }
    }

    pub fn restore_memory_target(&self) {
        unsafe {
            if let Ok(web) = self.web.cast::<ICoreWebView2_19>() {
                let _ =
                    web.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
            }
        }
    }
}

fn read_string(
    read: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>,
) -> windows::core::Result<String> {
    let mut value = PWSTR::null();
    read(&mut value)?;
    Ok(take_pwstr(value))
}

fn register_events(
    hwnd: HWND,
    id: u64,
    controller: &ICoreWebView2Controller,
    web: &ICoreWebView2,
    state: &Rc<PageState>,
    engine: Rc<Engine>,
) -> Result<()> {
    let advanced = web
        .cast::<ICoreWebView2_22>()
        .context("Update the Microsoft Edge WebView2 Runtime")?;
    let response = unsafe {
        web.cast::<ICoreWebView2_2>()?
            .Environment()?
            .CreateWebResourceResponse(
                None,
                204,
                w!("No Content"),
                w!("Cache-Control: no-store\r\n"),
            )?
    };
    let mut token = 0;
    unsafe {
        web.cast::<ICoreWebView2_11>()?.add_ContextMenuRequested(
            &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args
                    && let Ok(menu) = PageMenu::new(args)
                {
                    post(hwnd, Event::PageMenu(id, menu));
                }
                Ok(())
            })),
            &mut token,
        )?;
        advanced.AddWebResourceRequestedFilterWithRequestSourceKinds(
            w!("*"),
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
        )?;
        let request_state = Rc::clone(state);
        let request_engine = Rc::clone(&engine);
        web.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |web, args| {
                if let (Some(web), Some(args)) = (web, args)
                    && request_state.enabled.get()
                    && intercept(&web, &args, &request_engine, &response, &request_state)
                        .unwrap_or(false)
                {
                    post(hwnd, Event::Refresh(id));
                }
                Ok(())
            })),
            &mut token,
        )?;

        let navigation_state = Rc::clone(state);
        web.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    navigation_state.loading.set(true);
                    let mut redirected = false.into();
                    let _ = args.IsRedirected(&mut redirected);
                    if !redirected.as_bool() {
                        navigation_state.blocked.set(0);
                    }
                    if let Ok(uri) = read_string(|value| args.Uri(value)) {
                        navigation_state.pending_url.replace(uri);
                    }
                    post(hwnd, Event::Refresh(id));
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |_, _| {
                post(hwnd, Event::Refresh(id));
                Ok(())
            })),
            &mut token,
        )?;
        web.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |_, _| {
                post(hwnd, Event::Refresh(id));
                Ok(())
            })),
            &mut token,
        )?;
        let completed_state = Rc::clone(state);
        web.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, _| {
                if web_url(&completed_state.pending_url.borrow()).is_some() {
                    completed_state.ready.set(true);
                }
                completed_state.loading.set(false);
                completed_state.pending_url.borrow_mut().clear();
                post(hwnd, Event::Refresh(id));
                Ok(())
            })),
            &mut token,
        )?;

        let cosmetic_state = Rc::clone(state);
        web.cast::<ICoreWebView2_2>()?.add_DOMContentLoaded(
            &DOMContentLoadedEventHandler::create(Box::new(move |web, _| {
                if web_url(&cosmetic_state.pending_url.borrow()).is_some()
                    && !cosmetic_state.ready.replace(true)
                {
                    post(hwnd, Event::Refresh(id));
                }
                if let Some(web) = web
                    && cosmetic_state.enabled.get()
                {
                    apply_site_selectors(&web, &engine)?;
                }
                Ok(())
            })),
            &mut token,
        )?;

        controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut key = 0;
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN;
                    args.VirtualKey(&mut key)?;
                    args.KeyEventKind(&mut kind)?;
                    if matches!(
                        kind,
                        COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                            | COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                    ) && let Some(command) = shortcut(key)
                    {
                        args.SetHandled(true)?;
                        post(hwnd, Event::Key(command));
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

fn intercept(
    web: &ICoreWebView2,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    engine: &Engine,
    response: &ICoreWebView2WebResourceResponse,
    state: &PageState,
) -> windows::core::Result<bool> {
    unsafe {
        let request = args.Request()?;
        let url = read_string(|value| request.Uri(value))?;
        if !["http://", "https://", "ws://", "wss://"]
            .iter()
            .any(|scheme| url.starts_with(scheme))
        {
            return Ok(false);
        }
        let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
        args.ResourceContext(&mut context)?;
        let pending_url = state.pending_url.borrow();
        if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT && url == *pending_url {
            return Ok(false);
        }
        let request_type = match context {
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => "subdocument",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST
            | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => "xmlhttprequest",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
            _ => "other",
        };
        let headers = request.Headers()?;
        let mut origin =
            read_string(|value| headers.GetHeader(w!("Referer"), value)).unwrap_or_default();
        if origin.is_empty() {
            origin =
                read_string(|value| headers.GetHeader(w!("Origin"), value)).unwrap_or_default();
        }
        if origin.is_empty() {
            origin = if pending_url.is_empty() {
                read_string(|value| web.Source(value)).unwrap_or_default()
            } else {
                pending_url.clone()
            };
        }
        let method = read_string(|value| request.Method(value))?;
        let blocked = Request::new(&url, &origin, request_type, &method)
            .is_ok_and(|request| engine.check_network_request(&request).should_block());
        if blocked {
            args.SetResponse(response)?;
            state.blocked.set(state.blocked.get().saturating_add(1));
        }
        Ok(blocked)
    }
}

fn apply_site_selectors(web: &ICoreWebView2, engine: &Engine) -> windows::core::Result<()> {
    let url = read_string(|value| unsafe { web.Source(value) })?;
    if web_url(&url).is_none() {
        return Ok(());
    }
    let resources = engine.url_cosmetic_resources(&url);
    if resources.hide_selectors.is_empty() {
        return Ok(());
    }
    let css: String = resources
        .hide_selectors
        .iter()
        .map(|selector| format!("{selector} {{ display: none !important; }}\n"))
        .collect();
    let css = serde_json::Value::String(css).to_string();
    let url = serde_json::Value::String(url).to_string();
    let script = HSTRING::from(format!(
        "if (location.href === {url}) {{ const style = document.createElement('style'); style.textContent = {css}; document.head?.append(style); }}"
    ));
    unsafe { web.ExecuteScript(PCWSTR(script.as_ptr()), None) }
}

pub fn navigate(page: &Page, url: &str) -> Result<()> {
    unsafe { page.web.Navigate(PCWSTR(HSTRING::from(url).as_ptr()))? };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{address::interpret_address, blocking::filter_engine, search::SearchEngine};

    #[test]
    fn addresses_and_searches() {
        let address = |input| interpret_address(input, SearchEngine::default());
        assert_eq!(
            address("example.org").unwrap().as_str(),
            "https://example.org/"
        );
        assert_eq!(
            address("localhost:8080/a").unwrap().as_str(),
            "http://localhost:8080/a"
        );
        for (engine, host) in SearchEngine::ALL.into_iter().zip([
            "duckduckgo.com",
            "www.google.com",
            "search.brave.com",
            "www.bing.com",
            "www.ecosia.org",
        ]) {
            let query = interpret_address("olá mundo & Rust?", engine).unwrap();
            assert_eq!(query.host_str(), Some(host));
            assert_eq!(
                query.query_pairs().collect::<Vec<_>>(),
                vec![("q".into(), "olá mundo & Rust?".into())]
            );
        }
        assert!(address("https://user:secret@example.org").is_none());
        assert!(address("file:///local").is_none());
    }

    #[test]
    fn bundled_lists_block_ads_and_trackers() {
        let engine = filter_engine();
        let site = "http://127.0.0.1:8000/";
        for (resource, expected) in [
            ("http://127.0.0.1:8000/ads/cbr.js", true),
            ("http://127.0.0.1:8000/content.js", false),
            ("https://www.google-analytics.com/analytics.js", true),
        ] {
            let request = Request::new(resource, site, "script", "GET").unwrap();
            assert_eq!(
                engine.check_network_request(&request).should_block(),
                expected,
                "{resource}"
            );
        }
    }
}
