#![cfg(target_os = "linux")]

#[path = "../../../src/blocking.rs"]
mod blocking;

use adblock::{Engine, request::Request};
use glib_sys as glib;
use gobject_sys as gobject;
use std::{
    cell::OnceCell,
    ffi::{CStr, c_char, c_void},
    ptr::null_mut,
};

type Handle = *mut c_void;
type Bool = glib::gboolean;

#[link(name = "webkit2gtk-4.1")]
unsafe extern "C" {
    fn webkit_web_page_get_uri(page: Handle) -> *const c_char;
    fn webkit_uri_request_get_uri(request: Handle) -> *const c_char;
    fn webkit_uri_request_get_http_method(request: Handle) -> *const c_char;
    fn webkit_uri_request_get_http_headers(request: Handle) -> Handle;
    fn webkit_user_message_get_name(message: Handle) -> *const c_char;
    fn webkit_user_message_get_parameters(message: Handle) -> *mut glib::GVariant;
    fn webkit_user_message_new(name: *const c_char, data: *mut glib::GVariant) -> Handle;
    fn webkit_user_message_send_reply(message: Handle, reply: Handle);
    fn webkit_web_page_send_message_to_view(
        page: Handle,
        message: Handle,
        cancel: Handle,
        complete: Option<unsafe extern "C" fn(Handle, Handle, Handle)>,
        data: Handle,
    );
}

#[link(name = "soup-3.0")]
unsafe extern "C" {
    fn soup_message_headers_get_one(headers: Handle, name: *const c_char) -> *const c_char;
}

thread_local! {
    static FILTERS: OnceCell<Engine> = const { OnceCell::new() };
}

const DISABLED: &CStr = c"lume-blocking-disabled";
const BLOCKED: &CStr = c"lume-blocked-requests";

/// WebKit calls this entry point on the web process thread.
///
/// # Safety
/// `extension` must be a live `WebKitWebExtension` supplied by WebKit.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn webkit_web_extension_initialize(extension: Handle) {
    unsafe {
        connect(
            extension,
            c"page-created",
            std::mem::transmute::<
                unsafe extern "C" fn(Handle, Handle, Handle),
                unsafe extern "C" fn(),
            >(page_created),
        );
    }
}

unsafe fn connect(owner: Handle, name: &CStr, callback: unsafe extern "C" fn()) {
    unsafe {
        gobject::g_signal_connect_data(
            owner.cast(),
            name.as_ptr(),
            Some(callback),
            null_mut(),
            None,
            0,
        )
    };
}

unsafe extern "C" fn page_created(_: Handle, page: Handle, _: Handle) {
    unsafe {
        connect(
            page,
            c"send-request",
            std::mem::transmute::<
                unsafe extern "C" fn(Handle, Handle, Handle, Handle) -> Bool,
                unsafe extern "C" fn(),
            >(send_request),
        );
        connect(
            page,
            c"user-message-received",
            std::mem::transmute::<
                unsafe extern "C" fn(Handle, Handle, Handle) -> Bool,
                unsafe extern "C" fn(),
            >(receive_message),
        );
    }
}

unsafe extern "C" fn receive_message(page: Handle, message: Handle, _: Handle) -> Bool {
    unsafe {
        let name = webkit_user_message_get_name(message);
        if !name.is_null() && CStr::from_ptr(name) == c"lume:cosmetic" {
            let css = if gobject::g_object_get_data(page.cast(), DISABLED.as_ptr()).is_null() {
                let url = string(webkit_web_page_get_uri(page));
                FILTERS.with(|cell| {
                    cell.get_or_init(blocking::filter_engine)
                        .url_cosmetic_resources(url)
                        .hide_selectors
                        .iter()
                        .map(|selector| format!("{selector} {{ display: none !important; }}\n"))
                        .collect::<String>()
                })
            } else {
                String::new()
            };
            if let Ok(css) = std::ffi::CString::new(css) {
                let value = glib::g_variant_new_string(css.as_ptr());
                webkit_user_message_send_reply(
                    message,
                    webkit_user_message_new(c"lume:cosmetic-css".as_ptr(), value),
                );
            }
            return 1;
        }
        let parameters = webkit_user_message_get_parameters(message);
        if name.is_null()
            || CStr::from_ptr(name) != c"lume:set-blocking"
            || parameters.is_null()
            || glib::g_variant_is_of_type(parameters, c"b".as_ptr().cast()) == 0
        {
            return 0;
        }
        let disabled = glib::g_variant_get_boolean(parameters) == 0;
        gobject::g_object_set_data(
            page.cast(),
            DISABLED.as_ptr(),
            std::ptr::without_provenance_mut(disabled as usize),
        );
        webkit_user_message_send_reply(
            message,
            webkit_user_message_new(c"lume:blocking-applied".as_ptr(), null_mut()),
        );
        1
    }
}

unsafe extern "C" fn send_request(page: Handle, request: Handle, _: Handle, _: Handle) -> Bool {
    std::panic::catch_unwind(|| unsafe {
        let url = string(webkit_uri_request_get_uri(request));
        let current = string(webkit_web_page_get_uri(page));
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return 0;
        }
        let headers = webkit_uri_request_get_http_headers(request);
        let header = |name: &CStr| {
            if headers.is_null() {
                ""
            } else {
                string(soup_message_headers_get_one(headers, name.as_ptr()))
            }
        };
        let destination = header(c"Sec-Fetch-Dest");
        if destination == "document" || url == current {
            gobject::g_object_set_data(page.cast(), BLOCKED.as_ptr(), null_mut());
            return 0;
        }
        if !gobject::g_object_get_data(page.cast(), DISABLED.as_ptr()).is_null() {
            return 0;
        }
        let source = header(c"Referer");
        let source = if source.is_empty() { current } else { source };
        let kind = resource_type(destination, url);
        let method = string(webkit_uri_request_get_http_method(request));
        let Ok(request) = Request::new(url, source, kind, method) else {
            return 0;
        };
        let blocked = FILTERS.with(|cell| {
            cell.get_or_init(blocking::filter_engine)
                .check_network_request(&request)
                .should_block()
        });
        if blocked {
            let count = (gobject::g_object_get_data(page.cast(), BLOCKED.as_ptr()) as usize)
                .saturating_add(1);
            gobject::g_object_set_data(
                page.cast(),
                BLOCKED.as_ptr(),
                std::ptr::without_provenance_mut(count),
            );
            let value = glib::g_variant_new_uint32(u32::try_from(count).unwrap_or(u32::MAX));
            let message = webkit_user_message_new(c"lume:blocked".as_ptr(), value);
            webkit_web_page_send_message_to_view(page, message, null_mut(), None, null_mut());
        }
        blocked.into()
    })
    .unwrap_or(0)
}

unsafe fn string<'a>(pointer: *const c_char) -> &'a str {
    if pointer.is_null() {
        ""
    } else {
        unsafe { CStr::from_ptr(pointer) }
            .to_str()
            .unwrap_or_default()
    }
}

fn resource_type(destination: &str, url: &str) -> &'static str {
    match destination {
        "script" | "worker" | "sharedworker" => "script",
        "style" => "stylesheet",
        "image" => "image",
        "iframe" | "frame" => "subdocument",
        "audio" | "video" | "track" => "media",
        "font" => "font",
        "object" | "embed" => "object",
        _ => {
            let path = url.split(['?', '#']).next().unwrap_or_default();
            match path.rsplit('.').next().unwrap_or_default() {
                "js" | "mjs" => "script",
                "css" => "stylesheet",
                "png" | "gif" | "jpg" | "jpeg" | "svg" | "webp" | "ico" | "avif" => "image",
                "woff" | "woff2" | "ttf" | "otf" => "font",
                "mp4" | "webm" | "mp3" | "ogg" => "media",
                _ => "xmlhttprequest",
            }
        }
    }
}
