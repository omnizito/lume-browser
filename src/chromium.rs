//! Chromium Embedded Framework runtime and tab callbacks shared by both desktops.
use std::{
    cell::OnceCell,
    collections::VecDeque,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
};

use anyhow::{Context, Result, ensure};
use cef::*;

use crate::{address::web_url, blocking::filter_engine, site_icons};

thread_local! {
    static FILTERS: OnceCell<adblock::Engine> = const { OnceCell::new() };
}
static LIVE_BROWSERS: AtomicUsize = AtomicUsize::new(0);
static RELAUNCHES: Mutex<VecDeque<Option<String>>> = Mutex::new(VecDeque::new());

#[cfg(windows)]
type NativeKey = cef::sys::MSG;
#[cfg(target_os = "linux")]
type NativeKey = cef::sys::XEvent;

pub struct Runtime;

impl Runtime {
    pub fn execute_child(args: &MainArgs, sandbox: *mut u8) -> Option<i32> {
        api_hash(sys::CEF_API_VERSION_LAST, 0);
        let code = execute_process(Some(args), None, sandbox);
        (code >= 0).then_some(code)
    }

    pub fn start(args: &MainArgs, sandbox: *mut u8, profile: &Path) -> Result<Option<Self>> {
        #[cfg(windows)]
        ensure!(
            !sandbox.is_null(),
            "Launch Lume from the Chromium bootstrap executable shipped with it"
        );
        std::fs::create_dir_all(profile)?;
        let profile = std::path::absolute(profile)?;
        let cache = CefString::from(
            profile
                .to_str()
                .context("Unsupported Chromium profile path")?,
        );
        let settings = Settings {
            root_cache_path: cache.clone(),
            cache_path: cache,
            persist_session_cookies: 1,
            command_line_args_disabled: 1,
            locale: CefString::from("en-US"),
            log_severity: LogSeverity::WARNING,
            external_message_pump: 1,
            ..Default::default()
        };
        let mut app = ChromiumApp::new();
        if initialize(Some(args), Some(&settings), Some(&mut app), sandbox) == 1 {
            site_icons::configure(&profile);
            return Ok(Some(Self));
        }
        let code = get_exit_code();
        ensure!(
            code == sys::cef_resultcode_t::CEF_RESULT_CODE_NORMAL_EXIT_PROCESS_NOTIFIED as i32,
            "Chromium could not start (exit code {code})"
        );
        Ok(None)
    }
}

pub fn take_relaunch() -> Option<Option<String>> {
    RELAUNCHES.lock().ok()?.pop_front()
}

wrap_app! {
    struct ChromiumApp;
    impl App {
        fn on_before_command_line_processing(&self, process_type: Option<&CefString>, command: Option<&mut CommandLine>) {
            if process_type.is_none_or(|value| value.to_string().is_empty())
                && let Some(command) = command {
                #[cfg(target_os = "linux")]
                command.append_switch_with_value(Some(&CefString::from("ozone-platform")), Some(&CefString::from("x11")));
                // Allow positional web URLs to reach the running instance while CEF's
                // command-line switches remain disabled.
                if let Some(url) = std::env::args().skip(1).find_map(|value| web_url(&value)) {
                    command.append_argument(Some(&CefString::from(url.as_str())));
                }
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(ChromiumProcess::new())
        }
    }
}

wrap_browser_process_handler! {
    struct ChromiumProcess;
    impl BrowserProcessHandler {
        fn on_already_running_app_relaunch(&self, command: Option<&mut CommandLine>, _directory: Option<&CefString>) -> i32 {
            let mut arguments = CefStringList::new();
            if let Some(command) = command {
                command.arguments(Some(&mut arguments));
            }
            if let Ok(mut relaunches) = RELAUNCHES.lock() {
                let url = arguments.into_iter().find_map(|value| web_url(&value.to_string()));
                relaunches.push_back(url.map(Into::into));
            }
            1
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        while LIVE_BROWSERS.load(Relaxed) != 0 {
            do_message_loop_work();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        shutdown();
    }
}

pub enum Event {
    Changed,
    SiteIconChanged,
    Open(String),
    Shortcut { key: i32, modifiers: u32 },
}

#[derive(Default)]
pub struct State {
    pub enabled: AtomicBool,
    pub blocked: AtomicU32,
    pub loading: AtomicBool,
    pub ready: AtomicBool,
    /// Matches reported by the latest in-page search and the 1-based active match.
    pub find_count: AtomicU32,
    pub find_active: AtomicU32,
    events: Mutex<VecDeque<Event>>,
    title: Mutex<String>,
    favicon_request: Mutex<Option<FaviconRequest>>,
}

#[derive(Clone, PartialEq, Eq)]
struct FaviconRequest {
    origin: String,
    url: String,
    generation: u64,
}

impl State {
    fn post(&self, event: Event) {
        if let Ok(mut events) = self.events.lock() {
            if matches!(event, Event::Changed)
                && events.iter().any(|item| matches!(item, Event::Changed))
            {
                return;
            }
            events.push_back(event);
        }
    }

    pub fn take_events(&self) -> VecDeque<Event> {
        self.events
            .lock()
            .map(|mut events| std::mem::take(&mut *events))
            .unwrap_or_default()
    }
}

pub struct Page {
    pub browser: Browser,
    pub state: Arc<State>,
}

const HEAP_REQUEST: i32 = 8121;

pub struct HeapSample {
    _registration: Registration,
    bytes: Arc<AtomicU64>,
}

impl HeapSample {
    pub fn bytes(&self) -> Option<u64> {
        self.bytes.load(Relaxed).checked_sub(1)
    }
}

wrap_dev_tools_message_observer! {
    struct HeapObserver { bytes: Arc<AtomicU64> }
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, _browser: Option<&mut Browser>, id: i32,
            success: i32, result: Option<&[u8]>) {
            if id == HEAP_REQUEST && success != 0
                && let Some(data) = result.and_then(|data| serde_json::from_slice::<serde_json::Value>(data).ok())
                && let Some(bytes) = data.get("usedSize").and_then(serde_json::Value::as_f64)
            {
                self.bytes.store((bytes as u64).saturating_add(1), Relaxed);
            }
        }
    }
}

impl Page {
    pub fn sample_heap(&self) -> Option<HeapSample> {
        let host = self.browser.host()?;
        let bytes = Arc::new(AtomicU64::new(0));
        let mut observer = HeapObserver::new(Arc::clone(&bytes));
        let registration = host.add_dev_tools_message_observer(Some(&mut observer))?;
        if host.execute_dev_tools_method(
            HEAP_REQUEST,
            Some(&CefString::from("Runtime.getHeapUsage")),
            None,
        ) == 0
        {
            return None;
        }
        Some(HeapSample {
            _registration: registration,
            bytes,
        })
    }

    pub fn create(window: WindowInfo, context: &mut RequestContext, enabled: bool) -> Result<Self> {
        let state = Arc::new(State::default());
        state.enabled.store(enabled, Relaxed);
        let mut client = TabClient::new(Arc::clone(&state));
        let settings = BrowserSettings {
            background_color: 0xff242626,
            ..Default::default()
        };
        let browser = browser_host_create_browser_sync(
            Some(&window),
            Some(&mut client),
            Some(&CefString::from("about:blank")),
            Some(&settings),
            None,
            Some(context),
        )
        .context("Chromium could not create a tab")?;
        Ok(Self { browser, state })
    }

    /// Starts or continues an in-page search. `next` steps to the following match of the same text.
    pub fn find(&self, text: &str, forward: bool, next: bool) {
        if let Some(host) = self.browser.host() {
            if !next {
                self.state.find_count.store(0, Relaxed);
                self.state.find_active.store(0, Relaxed);
            }
            host.find(Some(&CefString::from(text)), forward.into(), 0, next.into());
        }
    }

    pub fn stop_find(&self) {
        if let Some(host) = self.browser.host() {
            host.stop_finding(1);
        }
        self.state.find_count.store(0, Relaxed);
        self.state.find_active.store(0, Relaxed);
    }

    /// Returns `(total matches, active match)`.
    pub fn find_result(&self) -> (u32, u32) {
        (
            self.state.find_count.load(Relaxed),
            self.state.find_active.load(Relaxed),
        )
    }

    pub fn navigate(&self, url: &str) -> Result<()> {
        let url = web_url(url).context("Enter a valid HTTP or HTTPS address")?;
        let frame = self
            .browser
            .main_frame()
            .context("Chromium has no active document")?;
        frame.load_url(Some(&CefString::from(url.as_str())));
        Ok(())
    }

    pub fn title(&self) -> String {
        self.state
            .title
            .lock()
            .map(|title| title.clone())
            .unwrap_or_default()
    }

    pub fn uri(&self) -> Option<String> {
        self.browser
            .main_frame()
            .map(|frame| CefString::from(&frame.url()).to_string())
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        if self.browser.is_valid() != 0
            && let Some(host) = self.browser.host()
        {
            host.close_browser(1);
        }
    }
}

wrap_client! {
    struct TabClient { state: Arc<State> }
    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> { Some(TabDisplay::new(self.state.clone())) }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(TabLife::new(self.state.clone())) }
        fn load_handler(&self) -> Option<LoadHandler> { Some(TabLoad::new(self.state.clone())) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(TabRequests::new(self.state.clone())) }
        fn keyboard_handler(&self) -> Option<KeyboardHandler> { Some(TabKeyboard::new(self.state.clone())) }
        fn download_handler(&self) -> Option<DownloadHandler> { Some(TabDownloads::new()) }
        fn find_handler(&self) -> Option<FindHandler> { Some(TabFind::new(self.state.clone())) }
    }
}

wrap_find_handler! {
    struct TabFind { state: Arc<State> }
    impl FindHandler {
        fn on_find_result(&self, _browser: Option<&mut Browser>, _identifier: i32, count: i32, _rect: Option<&Rect>, active: i32, _final_update: i32) {
            // CEF reports -1 for values that did not change in an intermediate update.
            if count >= 0 {
                self.state.find_count.store(count as u32, Relaxed);
            }
            if active >= 0 {
                self.state.find_active.store(active as u32, Relaxed);
            }
        }
    }
}

wrap_display_handler! {
    struct TabDisplay { state: Arc<State> }
    impl DisplayHandler {
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let Some(title) = title && let Ok(mut current) = self.state.title.lock() {
                *current = title.to_string();
                self.state.post(Event::Changed);
            }
        }

        fn on_address_change(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _url: Option<&CefString>) {
            if frame.is_some_and(|frame| frame.is_main() != 0) {
                self.state.post(Event::Changed);
            }
        }

        fn on_favicon_urlchange(&self, browser: Option<&mut Browser>, icon_urls: Option<&mut CefStringList>) {
            let Some(browser) = browser else { return };
            let Some(page_url) = browser.main_frame()
                .and_then(|frame| web_url(&CefString::from(&frame.url()).to_string())) else { return };
            let Some(urls) = icon_urls else { return };
            let Some(url) = (0..string_list_size(Some(urls))).find_map(|index| {
                // The CEF binding needs an allocated string for this output parameter.
                let mut value = CefString::from(" ");
                if string_list_value(Some(urls), index, Some(&mut value)) == 0 {
                    return None;
                }
                web_url(&value.to_string())
            }) else { return };
            let Some(host) = browser.host() else { return };
            let request = FaviconRequest {
                origin: page_url.origin().ascii_serialization(),
                url: url.into(),
                generation: site_icons::generation(),
            };
            if let Ok(mut previous) = self.state.favicon_request.lock() {
                if previous.as_ref() == Some(&request) {
                    return;
                }
                *previous = Some(request.clone());
            }
            let url = CefString::from(request.url.as_str());
            let mut callback = TabFavicon::new(self.state.clone(), request);
            host.download_image(Some(&url), 1, 32, 0, Some(&mut callback));
        }
    }
}

wrap_download_image_callback! {
    struct TabFavicon { state: Arc<State>, request: FaviconRequest }
    impl DownloadImageCallback {
        fn on_download_image_finished(&self, _url: Option<&CefString>, status: i32, image: Option<&mut Image>) {
            if status >= 400 || !self.state.favicon_request.lock()
                .is_ok_and(|latest| latest.as_ref() == Some(&self.request)) {
                return;
            }
            let (mut width, mut height) = (0, 0);
            let Some(png) = image.and_then(|image| image.as_png(1.0, 1, Some(&mut width), Some(&mut height))) else { return };
            let size = png.size();
            if size > site_icons::MAX_PNG_BYTES {
                return;
            }
            let mut bytes = vec![0; size];
            if png.data(Some(&mut bytes), 0) == size
                && site_icons::save(&self.request.origin, self.request.generation, bytes) {
                self.state.post(Event::SiteIconChanged);
            }
        }
    }
}

wrap_life_span_handler! {
    struct TabLife { state: Arc<State> }
    impl LifeSpanHandler {
        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            LIVE_BROWSERS.fetch_add(1, Relaxed);
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            LIVE_BROWSERS.fetch_sub(1, Relaxed);
        }

        fn on_before_popup(
            &self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _popup_id: i32,
            target_url: Option<&CefString>, _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition, user_gesture: i32,
            _popup_features: Option<&PopupFeatures>, _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>, _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>, _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            if user_gesture != 0
                && let Some(url) = target_url.and_then(|url| web_url(&url.to_string())) {
                self.state.post(Event::Open(url.to_string()));
            }
            1
        }
    }
}

wrap_load_handler! {
    struct TabLoad { state: Arc<State> }
    impl LoadHandler {
        fn on_loading_state_change(&self, _browser: Option<&mut Browser>, loading: i32, _back: i32, _forward: i32) {
            self.state.loading.store(loading != 0, Relaxed);
            self.state.post(Event::Changed);
        }

        fn on_load_end(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _status: i32) {
            let Some(frame) = frame.filter(|frame| frame.is_main() != 0) else { return };
            let url = CefString::from(&frame.url()).to_string();
            if web_url(&url).is_none() {
                return;
            }
            self.state.ready.store(true, Relaxed);
            if self.state.enabled.load(Relaxed) {
                let css: String = FILTERS.with(|engine| {
                    engine.get_or_init(filter_engine).url_cosmetic_resources(&url)
                        .hide_selectors.iter()
                        .map(|selector| format!("{selector} {{ display: none !important; }}\n")).collect()
                });
                if !css.is_empty() {
                    let css = serde_json::Value::String(css);
                    let url = serde_json::Value::String(url);
                    let script = CefString::from(format!("if (location.href === {url}) {{ const style = document.createElement('style'); style.textContent = {css}; document.head?.append(style); }}").as_str());
                    frame.execute_java_script(Some(&script), None, 0);
                }
            }
            self.state.post(Event::Changed);
        }

        fn on_load_error(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, error: Errorcode, _text: Option<&CefString>, _url: Option<&CefString>) {
            if error != Errorcode::ABORTED && frame.is_some_and(|frame| frame.is_main() != 0) {
                self.state.ready.store(true, Relaxed);
                self.state.post(Event::Changed);
            }
        }
    }
}

wrap_request_handler! {
    struct TabRequests { state: Arc<State> }
    impl RequestHandler {
        fn on_before_browse(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, request: Option<&mut Request>, _gesture: i32, _redirect: i32) -> i32 {
            if frame.is_some_and(|frame| frame.is_main() != 0) && let Some(request) = request {
                let url = CefString::from(&request.url()).to_string();
                return (url != "about:blank" && web_url(&url).is_none()).into();
            }
            0
        }

        fn resource_request_handler(
            &self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>,
            request: Option<&mut Request>, _navigation: i32, _download: i32,
            initiator: Option<&CefString>, _disable_default: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            if request.is_some_and(|request| request.resource_type() == ResourceType::MAIN_FRAME) {
                self.state.blocked.store(0, Relaxed);
                return None;
            }
            self.state.enabled.load(Relaxed).then(|| TabResource::new(self.state.clone(), initiator.map(ToString::to_string).unwrap_or_default()))
        }
    }
}

wrap_resource_request_handler! {
    struct TabResource { state: Arc<State>, initiator: String }
    impl ResourceRequestHandler {
        fn on_before_resource_load(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, request: Option<&mut Request>, _callback: Option<&mut Callback>) -> ReturnValue {
            let Some(request) = request else { return ReturnValue::CONTINUE };
            if !self.state.enabled.load(Relaxed) {
                return ReturnValue::CONTINUE;
            }
            let url = CefString::from(&request.url()).to_string();
            let method = CefString::from(&request.method()).to_string();
            let source = if web_url(&self.initiator).is_some() {
                self.initiator.clone()
            } else {
                frame.map(|frame| CefString::from(&frame.url()).to_string()).unwrap_or_default()
            };
            let kind = match request.resource_type() {
                ResourceType::SUB_FRAME => "subdocument",
                ResourceType::SCRIPT | ResourceType::WORKER | ResourceType::SHARED_WORKER => "script",
                ResourceType::STYLESHEET => "stylesheet",
                ResourceType::IMAGE | ResourceType::FAVICON => "image",
                ResourceType::FONT_RESOURCE => "font",
                ResourceType::MEDIA => "media",
                ResourceType::OBJECT => "object",
                ResourceType::XHR => "xmlhttprequest",
                ResourceType::PING => "ping",
                _ => "other",
            };
            let Ok(request) = adblock::request::Request::new(&url, &source, kind, &method) else { return ReturnValue::CONTINUE };
            let blocked = FILTERS.with(|engine| engine.get_or_init(filter_engine).check_network_request(&request).should_block());
            if blocked {
                self.state.blocked.fetch_add(1, Relaxed);
                self.state.post(Event::Changed);
                ReturnValue::CANCEL
            } else {
                ReturnValue::CONTINUE
            }
        }
    }
}

wrap_keyboard_handler! {
    struct TabKeyboard { state: Arc<State> }
    impl KeyboardHandler {
        fn on_pre_key_event(&self, _browser: Option<&mut Browser>, event: Option<&KeyEvent>, _os_event: Option<&mut NativeKey>, _is_shortcut: Option<&mut i32>) -> i32 {
            let Some(event) = event.filter(|event| event.type_ == KeyEventType::RAWKEYDOWN) else { return 0 };
            let ctrl = event.modifiers & sys::cef_event_flags_t::EVENTFLAG_CONTROL_DOWN.0 as u32 != 0;
            let alt = event.modifiers & sys::cef_event_flags_t::EVENTFLAG_ALT_DOWN.0 as u32 != 0;
            let key = event.windows_key_code;
            // Find in page: Ctrl+F opens the bar, F3 / Shift+F3 step through matches.
            let find = (ctrl && key == 0x46) || key == 0x72;
            if (ctrl && matches!(key, 0x09 | 0x2e | 0x4c | 0x54 | 0x57 | 0x4e | 0x48 | 0x4a | 0x50 | 0x52 | 0xbc))
                || (alt && matches!(key, 0x25 | 0x27))
                || matches!(key, 0x74 | 0x7a)
                || find
            {
                self.state.post(Event::Shortcut { key, modifiers: event.modifiers });
                return 1;
            }
            0
        }
    }
}

wrap_download_handler! {
    struct TabDownloads;
    impl DownloadHandler {
        // The generated default answers 0, which silently cancels every download.
        fn can_download(&self, _browser: Option<&mut Browser>, _url: Option<&CefString>, _request_method: Option<&CefString>) -> i32 {
            1
        }

        fn on_before_download(&self, _browser: Option<&mut Browser>, _item: Option<&mut DownloadItem>, suggested_name: Option<&CefString>, callback: Option<&mut BeforeDownloadCallback>) -> i32 {
            if let Some(callback) = callback {
                // Save straight to the Downloads folder, like current browsers, and list it in the
                // downloads panel; only ask when that folder is unavailable.
                let suggested = suggested_name.map(|name| name.to_string()).unwrap_or_default();
                match download_target(&suggested) {
                    Some(path) => callback.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), 0),
                    None => callback.cont(None, 1),
                }
                1
            } else {
                0
            }
        }

        fn on_download_updated(&self, _browser: Option<&mut Browser>, item: Option<&mut DownloadItem>, callback: Option<&mut DownloadItemCallback>) {
            if let Some(item) = item {
                track_download(item, callback.map(|callback| callback.clone()));
            }
        }
    }
}

/// Where a download stands, as the downloads panel shows it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DownloadState {
    Active,
    Paused,
    Done,
    Canceled,
    Failed,
}

/// One download of this session, newest first in [`downloads`].
#[derive(Clone, Debug)]
pub struct DownloadEntry {
    pub id: u32,
    pub name: String,
    pub path: String,
    pub received: i64,
    pub total: i64,
    pub speed: i64,
    pub state: DownloadState,
}

impl DownloadEntry {
    /// A short status such as "4.2 MB of 10 MB · 1.1 MB/s".
    pub fn status(&self) -> String {
        let size = |bytes: i64| {
            let bytes = bytes.max(0) as f64;
            match bytes {
                b if b >= 1e9 => format!("{:.1} GB", b / 1e9),
                b if b >= 1e6 => format!("{:.1} MB", b / 1e6),
                b if b >= 1e3 => format!("{:.0} KB", b / 1e3),
                b => format!("{b:.0} B"),
            }
        };
        match self.state {
            DownloadState::Done => size(self.received.max(self.total)),
            DownloadState::Canceled => "Canceled".into(),
            DownloadState::Failed => "Failed".into(),
            DownloadState::Paused => format!("Paused · {}", size(self.received)),
            DownloadState::Active if self.total > 0 => format!(
                "{} of {} · {}/s",
                size(self.received),
                size(self.total),
                size(self.speed)
            ),
            DownloadState::Active => format!("{} · {}/s", size(self.received), size(self.speed)),
        }
    }

    pub fn finished(&self) -> bool {
        matches!(
            self.state,
            DownloadState::Done | DownloadState::Canceled | DownloadState::Failed
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DownloadAction {
    Pause,
    Resume,
    Cancel,
}

thread_local! {
    // CEF calls the download handler on the UI thread, which also owns the panels.
    static DOWNLOADS: std::cell::RefCell<Vec<(DownloadEntry, Option<DownloadItemCallback>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}
static DOWNLOADS_VERSION: AtomicU64 = AtomicU64::new(0);

/// The user's Downloads folder.
pub fn downloads_directory() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};
        let mut raw = std::ptr::null_mut();
        let found =
            unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut raw) }
                == 0;
        let path = found.then(|| {
            let len = (0..).take_while(|&i| unsafe { *raw.add(i) } != 0).count();
            let wide = unsafe { std::slice::from_raw_parts(raw, len) };
            std::path::PathBuf::from(String::from_utf16_lossy(wide))
        });
        unsafe { CoTaskMemFree(raw.cast()) };
        path
    }
    #[cfg(target_os = "linux")]
    {
        gtk::glib::user_special_dir(gtk::glib::UserDirectory::Downloads)
            .or_else(|| Some(gtk::glib::home_dir().join("Downloads")))
    }
}

/// A free path in the Downloads folder for `suggested`, adding " (1)", " (2)"… when taken.
fn download_target(suggested: &str) -> Option<std::path::PathBuf> {
    let directory = downloads_directory()?;
    std::fs::create_dir_all(&directory).ok()?;
    let name = Path::new(suggested)
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.trim_matches(['.', ' ']))
        .filter(|name| !name.is_empty())
        .unwrap_or("download");
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    (0..1000)
        .map(|copy| {
            directory.join(if copy == 0 {
                name.to_owned()
            } else {
                format!("{stem} ({copy}){extension}")
            })
        })
        .find(|path| !path.exists())
}

fn track_download(item: &DownloadItem, callback: Option<DownloadItemCallback>) {
    if item.is_valid() == 0 {
        return;
    }
    let path = CefString::from(&item.full_path()).to_string();
    let state = if item.is_complete() != 0 {
        DownloadState::Done
    } else if item.is_canceled() != 0 {
        DownloadState::Canceled
    } else if item.is_interrupted() != 0 {
        DownloadState::Failed
    } else if item.is_paused() != 0 {
        DownloadState::Paused
    } else {
        DownloadState::Active
    };
    let name = Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| CefString::from(&item.suggested_file_name()).to_string());
    let entry = DownloadEntry {
        id: item.id(),
        name,
        path,
        received: item.received_bytes(),
        total: item.total_bytes(),
        speed: item.current_speed(),
        state,
    };
    DOWNLOADS.with_borrow_mut(|downloads| {
        let callback = callback.filter(|_| !entry.finished());
        match downloads.iter_mut().find(|(known, _)| known.id == entry.id) {
            Some(slot) => *slot = (entry, callback),
            // The first update can arrive before a destination was chosen; wait for one.
            None if entry.path.is_empty() && !entry.finished() => return,
            None => downloads.insert(0, (entry, callback)),
        }
        DOWNLOADS_VERSION.fetch_add(1, Relaxed);
    });
}

/// Downloads of this session, newest first.
pub fn downloads() -> Vec<DownloadEntry> {
    DOWNLOADS.with_borrow(|downloads| downloads.iter().map(|(entry, _)| entry.clone()).collect())
}

/// Grows whenever a download changes, so a panel can tell when to refresh.
#[cfg_attr(windows, allow(dead_code))]
pub fn downloads_version() -> u64 {
    DOWNLOADS_VERSION.load(Relaxed)
}

pub fn download_action(id: u32, action: DownloadAction) {
    DOWNLOADS.with_borrow(|downloads| {
        if let Some((_, Some(callback))) = downloads.iter().find(|(entry, _)| entry.id == id) {
            match action {
                DownloadAction::Pause => callback.pause(),
                DownloadAction::Resume => callback.resume(),
                DownloadAction::Cancel => callback.cancel(),
            }
        }
    });
}

/// Forgets finished downloads; the files stay where they are.
pub fn clear_finished_downloads() {
    DOWNLOADS.with_borrow_mut(|downloads| downloads.retain(|(entry, _)| !entry.finished()));
    DOWNLOADS_VERSION.fetch_add(1, Relaxed);
}
