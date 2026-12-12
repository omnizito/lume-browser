//! Chromium Embedded Framework runtime and tab callbacks shared by both desktops.
use std::{
    cell::OnceCell,
    collections::{BTreeSet, VecDeque},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
};

use anyhow::{Context, Result, ensure};
use cef::*;

use crate::{
    address::{page_url, web_url},
    blocking::filter_engine,
    page_scripts, site_icons,
    site_permissions::Kind,
    site_settings,
};

thread_local! {
    static FILTERS: OnceCell<adblock::Engine> = const { OnceCell::new() };
}
static LIVE_BROWSERS: AtomicUsize = AtomicUsize::new(0);
static RELAUNCHES: Mutex<VecDeque<Option<String>>> = Mutex::new(VecDeque::new());
/// Upgrade plain HTTP navigations to HTTPS.
static HTTPS_ONLY: AtomicBool = AtomicBool::new(false);
/// Hosts the user chose to open over HTTP in this session.
static HTTP_ALLOWED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
/// Offer to save and fill passwords (off in private windows).
static PASSWORDS: AtomicBool = AtomicBool::new(false);
/// Open new tabs in Chromium's own style so Chrome extensions can run.
static EXTENSIONS: AtomicBool = AtomicBool::new(false);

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
    Shortcut {
        key: i32,
        modifiers: u32,
    },
    /// A site asked for a permission; see [permission_request].
    Permission(u64),
    /// The page wants a context menu; see [context_menu].
    ContextMenu(u64),
    /// Put this text on the clipboard.
    Copy(String),
    /// Search the web for this text in a new tab.
    Search(String),
    /// The HTTPS version of this HTTP address failed; ask before opening it insecurely.
    InsecureFallback(String),
    /// A message for the user from a Lume page script (reader mode, picture in picture).
    Notice(String),
    /// The user signed in; offer to save the password.
    Password {
        origin: String,
        username: String,
        password: String,
    },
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
    menu_target: Mutex<MenuTarget>,
    /// Frames currently playing sound, as reported by [page_scripts::AUDIO].
    audio: Mutex<BTreeSet<String>>,
    pub audible: AtomicBool,
    /// (https address, original http address) while an upgraded navigation loads.
    https_attempt: Mutex<Option<(String, String)>>,
    /// Secret that Lume's page scripts put in their messages, so pages cannot forge them.
    token: String,
    /// Lume ran a script that may report a notice.
    expect_notice: AtomicBool,
    /// Cookies the current site has, counted when its page finishes loading.
    pub cookies: AtomicU32,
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
        let state = Arc::new(State {
            token: random_token(),
            ..State::default()
        });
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
        let url = if internal_page(url) {
            url.to_owned()
        } else {
            page_url(url).context("Enter a valid HTTP or HTTPS address")?
        };
        let frame = self
            .browser
            .main_frame()
            .context("Chromium has no active document")?;
        frame.load_url(Some(&CefString::from(url.as_str())));
        Ok(())
    }

    /// Opens Chromium's developer tools for this page in their own window, or closes them.
    pub fn toggle_dev_tools(&self) {
        let Some(host) = self.browser.host() else {
            return;
        };
        if host.has_dev_tools() != 0 {
            host.close_dev_tools();
        } else {
            show_dev_tools(&host, None);
        }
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

    /// Whether the page plays sound that is not muted by the page itself.
    pub fn audible(&self) -> bool {
        self.state.audible.load(Relaxed)
    }

    pub fn muted(&self) -> bool {
        self.browser
            .host()
            .is_some_and(|host| host.is_audio_muted() != 0)
    }

    pub fn set_muted(&self, muted: bool) {
        if let Some(host) = self.browser.host() {
            host.set_audio_muted(muted.into());
        }
    }

    /// Zoom as a factor, 1.0 being 100%.
    pub fn zoom_factor(&self) -> f64 {
        self.browser
            .host()
            .map_or(1.0, |host| 1.2_f64.powf(host.zoom_level()))
    }

    /// Zooms the page and remembers the zoom for its site.
    pub fn set_zoom_factor(&self, factor: f64) {
        let level = factor.clamp(0.25, 5.0).log(1.2);
        let level = if level.abs() < 0.01 { 0.0 } else { level };
        if let Some(host) = self.browser.host() {
            host.set_zoom_level(level);
        }
        if let Some(site) = self.uri().as_deref().and_then(site_settings::host_of) {
            site_settings::update(&site, |entry| entry.zoom = level);
        }
    }

    /// Deletes cookies and stored data of the current site, then reloads it.
    pub fn clear_site_data(&self) -> Result<()> {
        let url = self
            .uri()
            .as_deref()
            .and_then(web_url)
            .context("Open a web page first")?;
        let origin = url.origin().ascii_serialization();
        let host = self.browser.host().context("Chromium has no tab host")?;
        let mut params = dictionary_value_create().context("Chromium could not build a request")?;
        params.set_string(
            Some(&CefString::from("origin")),
            Some(&CefString::from(origin.as_str())),
        );
        params.set_string(
            Some(&CefString::from("storageTypes")),
            Some(&CefString::from("all")),
        );
        host.execute_dev_tools_method(
            0,
            Some(&CefString::from("Storage.clearDataForOrigin")),
            Some(&mut params),
        );
        if let Some(cookies) = host
            .request_context()
            .and_then(|context| context.cookie_manager(None))
        {
            let address = CefString::from(format!("{origin}/").as_str());
            cookies.delete_cookies(Some(&address), None, None);
        }
        self.browser.reload();
        Ok(())
    }

    /// Shows the article in reader mode, or the original page when reader mode is on.
    pub fn toggle_reader(&self) {
        self.run_with_notice(&page_scripts::reader(&self.state.token), false);
    }

    pub fn picture_in_picture(&self) {
        self.run_with_notice(&page_scripts::picture_in_picture(&self.state.token), true);
    }

    /// Runs a Lume script in the main frame. `gesture` makes it count as a user action,
    /// which APIs such as picture in picture require.
    fn run_with_notice(&self, script: &str, gesture: bool) {
        self.state.expect_notice.store(true, Relaxed);
        if gesture
            && let Some(host) = self.browser.host()
            && let Some(mut params) = dictionary_value_create()
        {
            params.set_string(
                Some(&CefString::from("expression")),
                Some(&CefString::from(script)),
            );
            params.set_bool(Some(&CefString::from("userGesture")), 1);
            host.execute_dev_tools_method(
                0,
                Some(&CefString::from("Runtime.evaluate")),
                Some(&mut params),
            );
        } else if let Some(frame) = self.browser.main_frame() {
            frame.execute_java_script(Some(&CefString::from(script)), None, 0);
        }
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
        fn permission_handler(&self) -> Option<PermissionHandler> { Some(TabPermissions::new(self.state.clone())) }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> { Some(TabMenu::new(self.state.clone())) }
    }
}

/// Opens the developer tools window, inspecting the element at `at` (page coordinates) if given.
fn show_dev_tools(host: &BrowserHost, at: Option<Point>) {
    #[cfg(windows)]
    let info = {
        let base = WindowInfo::default();
        let parent = base.parent_window;
        base.set_as_popup(parent, "Developer tools - Lume")
    };
    #[cfg(target_os = "linux")]
    let info = WindowInfo {
        window_name: CefString::from("Developer tools - Lume"),
        bounds: Rect {
            x: 80,
            y: 80,
            width: 1100,
            height: 760,
        },
        ..Default::default()
    };
    // A top-level DevTools window needs CEF's default (Chrome) style: Alloy refuses it.
    host.show_dev_tools(
        Some(&info),
        None,
        Some(&BrowserSettings::default()),
        at.as_ref(),
    );
}
/// A site's request waiting for the user's answer.
#[derive(Clone, Debug)]
pub struct PermissionRequest {
    pub id: u64,
    pub origin: String,
    pub kinds: Vec<Kind>,
}

enum PermissionReply {
    Media {
        callback: MediaAccessCallback,
        mask: u32,
    },
    Prompt(PermissionPromptCallback),
}

thread_local! {
    // CEF calls the permission handler on the UI thread, which also shows the question.
    static PERMISSIONS: std::cell::RefCell<std::collections::HashMap<u64, (PermissionRequest, PermissionReply)>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}
/// Media requests have no CEF id; number them apart from prompt ids.
static MEDIA_REQUESTS: AtomicU64 = AtomicU64::new(1 << 62);

fn media_kinds(mask: u32) -> Vec<Kind> {
    use sys::cef_media_access_permission_types_t as Media;
    let mut kinds = Vec::new();
    if mask & Media::CEF_MEDIA_PERMISSION_DEVICE_VIDEO_CAPTURE as u32 != 0 {
        kinds.push(Kind::Camera);
    }
    if mask & Media::CEF_MEDIA_PERMISSION_DEVICE_AUDIO_CAPTURE as u32 != 0 {
        kinds.push(Kind::Microphone);
    }
    if mask
        & (Media::CEF_MEDIA_PERMISSION_DESKTOP_VIDEO_CAPTURE as u32
            | Media::CEF_MEDIA_PERMISSION_DESKTOP_AUDIO_CAPTURE as u32)
        != 0
    {
        kinds.push(Kind::Screen);
    }
    kinds
}

fn prompt_kinds(mask: u32) -> Vec<Kind> {
    use sys::cef_permission_request_types_t as Type;
    let mut kinds = Vec::new();
    let mut rest = mask;
    for (flag, kind) in [
        (
            Type::CEF_PERMISSION_TYPE_CAMERA_STREAM as u32
                | Type::CEF_PERMISSION_TYPE_CAMERA_PAN_TILT_ZOOM as u32,
            Kind::Camera,
        ),
        (
            Type::CEF_PERMISSION_TYPE_MIC_STREAM as u32,
            Kind::Microphone,
        ),
        (Type::CEF_PERMISSION_TYPE_GEOLOCATION as u32, Kind::Location),
        (
            Type::CEF_PERMISSION_TYPE_NOTIFICATIONS as u32,
            Kind::Notifications,
        ),
        (Type::CEF_PERMISSION_TYPE_CLIPBOARD as u32, Kind::Clipboard),
        (Type::CEF_PERMISSION_TYPE_MIDI_SYSEX as u32, Kind::Midi),
    ] {
        if mask & flag != 0 {
            kinds.push(kind);
            rest &= !flag;
        }
    }
    if rest != 0 {
        kinds.push(Kind::Other);
    }
    kinds
}

fn origin_text(origin: Option<&CefString>) -> String {
    origin
        .map(|origin| origin.to_string())
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_owned()
}

impl PermissionReply {
    fn send(self, allowed: bool) {
        match self {
            Self::Media { callback, mask } => callback.cont(if allowed { mask } else { 0 }),
            Self::Prompt(callback) => callback.cont(if allowed {
                PermissionRequestResult::ACCEPT
            } else {
                PermissionRequestResult::DENY
            }),
        }
    }
}

/// Answers now from a remembered decision, or queues the request and tells the tab's window.
fn ask_permission(state: &State, request: PermissionRequest, reply: PermissionReply) {
    if let Some(allowed) = crate::site_permissions::remembered(&request.origin, &request.kinds) {
        reply.send(allowed);
        return;
    }
    let id = request.id;
    PERMISSIONS.with_borrow_mut(|pending| pending.insert(id, (request, reply)));
    state.post(Event::Permission(id));
}

/// The request behind an [`Event::Permission`], if it is still waiting.
pub fn permission_request(id: u64) -> Option<PermissionRequest> {
    PERMISSIONS.with_borrow(|pending| pending.get(&id).map(|(request, _)| request.clone()))
}

/// Sends the user's answer and, unless `remember` is false, keeps it for the site.
pub fn answer_permission(id: u64, allowed: bool, remember: bool) {
    let Some((request, reply)) = PERMISSIONS.with_borrow_mut(|pending| pending.remove(&id)) else {
        return;
    };
    if remember {
        let _ = crate::site_permissions::remember(&request.origin, &request.kinds, allowed);
    }
    reply.send(allowed);
}

wrap_permission_handler! {
    struct TabPermissions { state: Arc<State> }
    impl PermissionHandler {
        fn on_request_media_access_permission(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, origin: Option<&CefString>, mask: u32, callback: Option<&mut MediaAccessCallback>) -> i32 {
            let Some(callback) = callback else { return 0 };
            let kinds = media_kinds(mask);
            if kinds.is_empty() {
                callback.cont(0);
                return 1;
            }
            let request = PermissionRequest {
                id: MEDIA_REQUESTS.fetch_add(1, Relaxed),
                origin: origin_text(origin),
                kinds,
            };
            ask_permission(&self.state, request, PermissionReply::Media { callback: callback.clone(), mask });
            1
        }

        fn on_show_permission_prompt(&self, _browser: Option<&mut Browser>, prompt_id: u64, origin: Option<&CefString>, mask: u32, callback: Option<&mut PermissionPromptCallback>) -> i32 {
            let Some(callback) = callback else { return 0 };
            let request = PermissionRequest {
                id: prompt_id,
                origin: origin_text(origin),
                kinds: prompt_kinds(mask),
            };
            ask_permission(&self.state, request, PermissionReply::Prompt(callback.clone()));
            1
        }

        fn on_dismiss_permission_prompt(&self, _browser: Option<&mut Browser>, prompt_id: u64, _result: PermissionRequestResult) {
            PERMISSIONS.with_borrow_mut(|pending| pending.remove(&prompt_id));
        }
    }
}

/// Lume's own context menu commands, in CEF's range for embedder commands.
mod command {
    pub const OPEN_LINK: i32 = 26501;
    pub const COPY_LINK: i32 = 26502;
    pub const SAVE_LINK: i32 = 26503;
    pub const OPEN_MEDIA: i32 = 26504;
    pub const SAVE_MEDIA: i32 = 26505;
    pub const COPY_MEDIA: i32 = 26506;
    pub const SEARCH: i32 = 26507;
    pub const VIEW_SOURCE: i32 = 26508;
    pub const INSPECT: i32 = 26509;
    pub const COPY_PAGE: i32 = 26510;
}

/// One row of a page's context menu, as Lume draws it.
#[derive(Clone, Debug)]
pub enum MenuEntry {
    Divider,
    Item {
        id: i32,
        label: String,
        hint: &'static str,
        enabled: bool,
    },
}

/// A context menu waiting to be shown; `x` and `y` are in page coordinates.
#[derive(Clone, Debug)]
pub struct ContextMenu {
    pub x: i32,
    pub y: i32,
    pub entries: Vec<MenuEntry>,
}

/// What the menu was opened on, kept to run Lume's own commands.
#[derive(Clone, Default)]
struct MenuTarget {
    link: String,
    media: String,
    selection: String,
    page: String,
    x: i32,
    y: i32,
}

thread_local! {
    static CONTEXT_MENUS: std::cell::RefCell<std::collections::HashMap<u64, (ContextMenu, RunContextMenuCallback)>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}
static CONTEXT_MENU_IDS: AtomicU64 = AtomicU64::new(1);

fn text(value: CefStringUserfree) -> String {
    CefString::from(&value).to_string()
}

/// The menu behind an [`Event::ContextMenu`], if it is still open.
pub fn context_menu(id: u64) -> Option<ContextMenu> {
    CONTEXT_MENUS.with_borrow(|menus| menus.get(&id).map(|(menu, _)| menu.clone()))
}

/// Runs the chosen command, or closes the menu when `command` is `None`.
pub fn answer_context_menu(id: u64, command: Option<i32>) {
    let Some((_, callback)) = CONTEXT_MENUS.with_borrow_mut(|menus| menus.remove(&id)) else {
        return;
    };
    match command {
        Some(command) => callback.cont(command, EventFlags::default()),
        None => callback.cancel(),
    }
}

fn short(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > 32 {
        format!("{}…", text.chars().take(31).collect::<String>())
    } else {
        text
    }
}

fn shortcut_hint(command: i32) -> &'static str {
    use sys::cef_menu_id_t as Id;
    match command {
        c if c == Id::MENU_ID_BACK as i32 => "Alt+Left",
        c if c == Id::MENU_ID_FORWARD as i32 => "Alt+Right",
        c if c == Id::MENU_ID_RELOAD as i32 => "Ctrl+R",
        c if c == Id::MENU_ID_PRINT as i32 => "Ctrl+P",
        c if c == Id::MENU_ID_UNDO as i32 => "Ctrl+Z",
        c if c == Id::MENU_ID_REDO as i32 => "Ctrl+Y",
        c if c == Id::MENU_ID_CUT as i32 => "Ctrl+X",
        c if c == Id::MENU_ID_COPY as i32 => "Ctrl+C",
        c if c == Id::MENU_ID_PASTE as i32 => "Ctrl+V",
        c if c == Id::MENU_ID_SELECT_ALL as i32 => "Ctrl+A",
        command::INSPECT => "F12",
        _ => "",
    }
}

wrap_context_menu_handler! {
    struct TabMenu { state: Arc<State> }
    impl ContextMenuHandler {
        fn on_before_context_menu(&self, browser: Option<&mut Browser>, _frame: Option<&mut Frame>, params: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>) {
            let (Some(params), Some(model)) = (params, model) else { return };
            use sys::cef_menu_id_t as Id;
            // CEF's type and edit-state bits.
            let kind = params.type_flags().as_ref().0;
            let edit = params.edit_state_flags().as_ref().0;
            let link = text(params.link_url());
            let selection = text(params.selection_text());
            let media_kind = *params.media_type().as_ref();
            let media = if matches!(
                media_kind,
                sys::cef_context_menu_media_type_t::CM_MEDIATYPE_IMAGE
                    | sys::cef_context_menu_media_type_t::CM_MEDIATYPE_VIDEO
                    | sys::cef_context_menu_media_type_t::CM_MEDIATYPE_AUDIO
            ) {
                text(params.source_url())
            } else {
                String::new()
            };
            let noun = match media_kind {
                sys::cef_context_menu_media_type_t::CM_MEDIATYPE_VIDEO => "video",
                sys::cef_context_menu_media_type_t::CM_MEDIATYPE_AUDIO => "audio",
                _ => "image",
            };
            if let Ok(mut target) = self.state.menu_target.lock() {
                *target = MenuTarget {
                    link: link.clone(),
                    media: media.clone(),
                    selection: selection.clone(),
                    page: text(params.page_url()),
                    x: params.xcoord(),
                    y: params.ycoord(),
                };
            }
            model.clear();
            let add = |id: i32, label: &str, enabled: bool| {
                model.add_item(id, Some(&CefString::from(label)));
                model.set_enabled(id, enabled.into());
            };
            let mut section = false;
            let divide = |model: &MenuModel, section: &mut bool| {
                if *section {
                    model.add_separator();
                }
                *section = true;
            };
            if web_url(&link).is_some() {
                divide(model, &mut section);
                add(command::OPEN_LINK, "Open link in new tab", true);
                add(command::SAVE_LINK, "Save link as…", true);
                add(command::COPY_LINK, "Copy link address", true);
            }
            if web_url(&media).is_some() {
                divide(model, &mut section);
                add(command::OPEN_MEDIA, &format!("Open {noun} in new tab"), true);
                add(command::SAVE_MEDIA, &format!("Save {noun} as…"), true);
                add(command::COPY_MEDIA, &format!("Copy {noun} address"), true);
            }
            if kind & 32 != 0 {
                // Editable field.
                divide(model, &mut section);
                add(Id::MENU_ID_UNDO as i32, "Undo", edit & 1 != 0);
                add(Id::MENU_ID_REDO as i32, "Redo", edit & 2 != 0);
                model.add_separator();
                add(Id::MENU_ID_CUT as i32, "Cut", edit & 4 != 0);
                add(Id::MENU_ID_COPY as i32, "Copy", edit & 8 != 0);
                add(Id::MENU_ID_PASTE as i32, "Paste", edit & 16 != 0);
                add(Id::MENU_ID_DELETE as i32, "Delete", edit & 32 != 0);
                model.add_separator();
                add(Id::MENU_ID_SELECT_ALL as i32, "Select all", edit & 64 != 0);
            } else if !selection.trim().is_empty() {
                divide(model, &mut section);
                add(Id::MENU_ID_COPY as i32, "Copy", true);
            }
            if !selection.trim().is_empty() {
                add(command::SEARCH, &format!("Search the web for “{}”", short(&selection)), true);
            }
            if kind & (4 | 8 | 16 | 32) == 0 {
                // Plain page.
                let (back, forward) = browser.as_ref().map_or((false, false), |browser| {
                    (browser.can_go_back() != 0, browser.can_go_forward() != 0)
                });
                divide(model, &mut section);
                add(Id::MENU_ID_BACK as i32, "Back", back);
                add(Id::MENU_ID_FORWARD as i32, "Forward", forward);
                add(Id::MENU_ID_RELOAD as i32, "Reload", true);
                model.add_separator();
                add(command::COPY_PAGE, "Copy page address", true);
                add(Id::MENU_ID_PRINT as i32, "Print…", true);
                add(command::VIEW_SOURCE, "View page source", true);
            }
            divide(model, &mut section);
            add(command::INSPECT, "Inspect", true);
        }

        fn run_context_menu(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, params: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>, callback: Option<&mut RunContextMenuCallback>) -> i32 {
            let (Some(params), Some(model), Some(callback)) = (params, model, callback) else { return 0 };
            let entries = (0..model.count())
                .map(|index| {
                    if *model.type_at(index).as_ref() == sys::cef_menu_item_type_t::MENUITEMTYPE_SEPARATOR {
                        MenuEntry::Divider
                    } else {
                        let id = model.command_id_at(index);
                        MenuEntry::Item {
                            id,
                            label: text(model.label_at(index)),
                            hint: shortcut_hint(id),
                            enabled: model.is_enabled_at(index) != 0,
                        }
                    }
                })
                .collect();
            let menu = ContextMenu { x: params.xcoord(), y: params.ycoord(), entries };
            let id = CONTEXT_MENU_IDS.fetch_add(1, Relaxed);
            CONTEXT_MENUS.with_borrow_mut(|menus| menus.insert(id, (menu, callback.clone())));
            self.state.post(Event::ContextMenu(id));
            1
        }

        fn on_context_menu_command(&self, browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _params: Option<&mut ContextMenuParams>, command_id: i32, _event_flags: EventFlags) -> i32 {
            let Ok(target) = self.state.menu_target.lock().map(|target| target.clone()) else { return 0 };
            let download = |url: &str| {
                if let Some(host) = browser.as_ref().and_then(|browser| browser.host()) {
                    host.start_download(Some(&CefString::from(url)));
                }
            };
            match command_id {
                command::OPEN_LINK => self.state.post(Event::Open(target.link)),
                command::OPEN_MEDIA => self.state.post(Event::Open(target.media)),
                command::COPY_LINK => self.state.post(Event::Copy(target.link)),
                command::COPY_MEDIA => self.state.post(Event::Copy(target.media)),
                command::COPY_PAGE => self.state.post(Event::Copy(target.page)),
                command::SAVE_LINK => download(&target.link),
                command::SAVE_MEDIA => download(&target.media),
                command::SEARCH => self.state.post(Event::Search(target.selection.trim().to_owned())),
                command::VIEW_SOURCE => self.state.post(Event::Open(format!("view-source:{}", target.page))),
                command::INSPECT => {
                    if let Some(host) = browser.as_ref().and_then(|browser| browser.host()) {
                        show_dev_tools(&host, Some(Point { x: target.x, y: target.y }));
                    }
                }
                _ => return 0,
            }
            1
        }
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

        fn on_address_change(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if frame.is_some_and(|frame| frame.is_main() != 0) {
                // Apply the zoom remembered for this site before the page paints.
                if site_settings::configured()
                    && let Some(host) = url.and_then(|url| site_settings::host_of(&url.to_string()))
                    && let Some(browser_host) = browser.and_then(|browser| browser.host())
                {
                    let level = site_settings::get(&host).zoom;
                    if (browser_host.zoom_level() - level).abs() > 0.01 {
                        browser_host.set_zoom_level(level);
                    }
                }
                self.state.post(Event::Changed);
            }
        }

        fn on_console_message(&self, browser: Option<&mut Browser>, _level: LogSeverity, message: Option<&CefString>, _source: Option<&CefString>, _line: i32) -> i32 {
            let Some(message) = message.map(ToString::to_string) else { return 0 };
            let Some(rest) = message.strip_prefix("lume:") else { return 0 };
            if let Some(report) = rest.strip_prefix("audio:")
                && let Some((frame, playing)) = report.rsplit_once(':')
                && let Ok(mut frames) = self.state.audio.lock()
            {
                if playing == "1" {
                    frames.insert(frame.to_owned());
                } else {
                    frames.remove(frame);
                }
                if self.state.audible.swap(!frames.is_empty(), Relaxed) != !frames.is_empty() {
                    self.state.post(Event::Changed);
                }
                return 1;
            }
            let token = format!("{}:", self.state.token);
            if let Some(text) = rest.strip_prefix("notice:").and_then(|text| text.strip_prefix(&token)) {
                if self.state.expect_notice.swap(false, Relaxed) {
                    self.state.post(Event::Notice(text.chars().take(300).collect()));
                }
                return 1;
            }
            if let Some(data) = rest.strip_prefix("password:").and_then(|data| data.strip_prefix(&token)) {
                let origin = browser.and_then(|browser| browser.main_frame())
                    .and_then(|frame| web_url(&CefString::from(&frame.url()).to_string()))
                    .map(|url| url.origin().ascii_serialization());
                if let (Some(origin), Ok(login)) = (origin, serde_json::from_str::<serde_json::Value>(data))
                    && let Some(password) = login["p"].as_str().filter(|password| !password.is_empty())
                {
                    self.state.post(Event::Password {
                        origin,
                        username: login["u"].as_str().unwrap_or_default().chars().take(256).collect(),
                        password: password.chars().take(1024).collect(),
                    });
                }
                return 1;
            }
            0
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

        fn on_load_start(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition: TransitionType) {
            if frame.is_some_and(|frame| frame.is_main() != 0) {
                if let Ok(mut frames) = self.state.audio.lock() {
                    frames.clear();
                }
                if self.state.audible.swap(false, Relaxed) {
                    self.state.post(Event::Changed);
                }
            }
        }

        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _status: i32) {
            let Some(frame) = frame else { return };
            let url = CefString::from(&frame.url()).to_string();
            // GTK keeps the native child hidden until the main document is ready.
            // Internal documents skip the web-only scripts and cookie handling below.
            #[cfg(target_os = "linux")]
            if frame.is_main() != 0 && (internal_page(&url) || url.starts_with("view-source:")) {
                self.state.ready.store(true, Relaxed);
                self.state.post(Event::Changed);
                return;
            }
            let Some(address) = web_url(&url) else { return };
            frame.execute_java_script(Some(&CefString::from(page_scripts::AUDIO)), None, 0);
            if frame.is_main() == 0 {
                return;
            }
            if let Ok(mut attempt) = self.state.https_attempt.lock() {
                *attempt = None;
            }
            if let Some(host) = browser.and_then(|browser| browser.host()) {
                count_cookies(&host, address.as_str(), &self.state);
            }
            if PASSWORDS.load(Relaxed) && address.scheme() == "https" {
                let capture = page_scripts::password_capture(&self.state.token);
                frame.execute_java_script(Some(&CefString::from(capture.as_str())), None, 0);
                let origin = address.origin().ascii_serialization();
                #[cfg(target_os = "linux")]
                crate::chromium_linux::autofill(frame.clone(), origin);
                #[cfg(not(target_os = "linux"))]
                if let Some((username, password)) = crate::passwords::login_for(&origin) {
                    let fill = page_scripts::password_fill(&origin, &username, &password);
                    frame.execute_java_script(Some(&CefString::from(fill.as_str())), None, 0);
                }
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

        fn on_load_error(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, error: Errorcode, _text: Option<&CefString>, url: Option<&CefString>) {
            if error != Errorcode::ABORTED && frame.is_some_and(|frame| frame.is_main() != 0) {
                let failed = url.and_then(|url| web_url(&url.to_string()));
                let attempt = self.state.https_attempt.lock().ok().and_then(|mut attempt| attempt.take());
                if let (Some(failed), Some((secure, insecure))) = (failed, attempt)
                    && web_url(&secure).is_some_and(|secure| secure.host_str() == failed.host_str())
                {
                    self.state.post(Event::InsecureFallback(insecure));
                }
                self.state.ready.store(true, Relaxed);
                self.state.post(Event::Changed);
            }
        }
    }
}

wrap_request_handler! {
    struct TabRequests { state: Arc<State> }
    impl RequestHandler {
        fn on_before_browse(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, request: Option<&mut Request>, _gesture: i32, redirect: i32) -> i32 {
            let Some(frame) = frame.filter(|frame| frame.is_main() != 0) else { return 0 };
            let Some(request) = request else { return 0 };
            let url = CefString::from(&request.url()).to_string();
            if internal_page(&url) {
                return 0;
            }
            if let Some(secure) = https_upgrade(&url, HTTPS_ONLY.load(Relaxed)) {
                // The HTTPS site sent us back to HTTP: upgrading again would loop.
                if redirect != 0
                    && let Ok(mut attempt) = self.state.https_attempt.lock()
                    && attempt.as_ref().is_some_and(|(tried, _)| site_settings::host_of(tried) == site_settings::host_of(&url))
                {
                    *attempt = None;
                    self.state.post(Event::InsecureFallback(url));
                    return 1;
                }
                if let Ok(mut attempt) = self.state.https_attempt.lock() {
                    *attempt = Some((secure.clone(), url));
                }
                frame.load_url(Some(&CefString::from(secure.as_str())));
                return 1;
            }
            (url != "about:blank" && page_url(&url).is_none()).into()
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
            let shift = event.modifiers & sys::cef_event_flags_t::EVENTFLAG_SHIFT_DOWN.0 as u32 != 0;
            let key = event.windows_key_code;
            // Find in page: Ctrl+F opens the bar, F3 / Shift+F3 step through matches.
            let find = (ctrl && key == 0x46) || key == 0x72;
            if (ctrl && matches!(key, 0x09 | 0x2e | 0x4c | 0x54 | 0x57 | 0x4e | 0x48 | 0x4a | 0x50 | 0x52 | 0xbc | 0x44))
                || (cfg!(target_os = "linux") && ctrl && matches!(key, 0x30 | 0x60 | 0xbb | 0x6b | 0xbd | 0x6d))
                || (ctrl && shift && matches!(key, 0x4f | 0x41))
                || (alt && matches!(key, 0x25 | 0x27))
                || matches!(key, 0x74 | 0x7a | 0x7b)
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

/// Counts the cookies sent to `url` into `state.cookies`; the visitor is not called when there
/// are none.
fn count_cookies(host: &BrowserHost, url: &str, state: &Arc<State>) {
    state.cookies.store(0, Relaxed);
    if let Some(manager) = host
        .request_context()
        .and_then(|context| context.cookie_manager(None))
    {
        let mut visitor = CookieCounter::new(Arc::clone(state));
        manager.visit_url_cookies(Some(&CefString::from(url)), 1, Some(&mut visitor));
    }
}

wrap_cookie_visitor! {
    struct CookieCounter { state: Arc<State> }
    impl CookieVisitor {
        fn visit(&self, _cookie: Option<&Cookie>, _count: i32, total: i32, _delete: Option<&mut i32>) -> i32 {
            self.state.cookies.store(total.max(0) as u32, Relaxed);
            0
        }
    }
}

/// A small text download made with Chromium's network stack; the UI polls [Fetch::result].
pub struct Fetch {
    state: Arc<Mutex<FetchState>>,
    _request: Urlrequest,
}

#[derive(Default)]
struct FetchState {
    body: Vec<u8>,
    done: Option<bool>,
}

const FETCH_LIMIT: usize = 1 << 20;

impl Fetch {
    /// `None` while loading, then the text, or `None` inside when the request failed.
    pub fn result(&self) -> Option<Option<String>> {
        let state = self.state.lock().ok()?;
        state
            .done
            .map(|ok| ok.then(|| String::from_utf8_lossy(&state.body).into_owned()))
    }
}

pub fn fetch(url: &str) -> Option<Fetch> {
    let mut request = request_create()?;
    request.set_url(Some(&CefString::from(url)));
    request.set_method(Some(&CefString::from("GET")));
    request.set_header_by_name(
        Some(&CefString::from("User-Agent")),
        Some(&CefString::from("Lume-Browser")),
        1,
    );
    request.set_header_by_name(
        Some(&CefString::from("Accept")),
        Some(&CefString::from("application/vnd.github+json")),
        1,
    );
    let state = Arc::new(Mutex::new(FetchState::default()));
    let mut client = FetchClient::new(Arc::clone(&state));
    let mut context = request_context_get_global_context();
    let request = urlrequest_create(Some(&mut request), Some(&mut client), context.as_mut())?;
    Some(Fetch {
        state,
        _request: request,
    })
}

wrap_urlrequest_client! {
    struct FetchClient { state: Arc<Mutex<FetchState>> }
    impl UrlrequestClient {
        fn on_download_data(&self, _request: Option<&mut Urlrequest>, data: *const u8, length: usize) {
            if data.is_null() {
                return;
            }
            if let Ok(mut state) = self.state.lock() && state.body.len() + length <= FETCH_LIMIT {
                state.body.extend_from_slice(unsafe { std::slice::from_raw_parts(data, length) });
            }
        }

        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            let ok = request.is_some_and(|request| {
                request.request_status() == UrlrequestStatus::SUCCESS
                    && request.response().is_some_and(|response| response.status() == 200)
            });
            if let Ok(mut state) = self.state.lock() {
                state.done = Some(ok);
            }
        }
    }
}

fn random_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Relaxed));
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos()),
    );
    let first = hasher.finish();
    hasher.write_u64(first);
    format!("{first:016x}{:016x}", hasher.finish())
}

/// Chromium pages Lume opens itself: the extensions page while extensions are on.
pub fn internal_page(url: &str) -> bool {
    extensions_enabled()
        && (url == EXTENSIONS_PAGE
            || url.starts_with("chrome://extensions/")
            || url.starts_with("chrome-extension://"))
}

pub const EXTENSIONS_PAGE: &str = "chrome://extensions";

pub fn set_https_only(enabled: bool) {
    HTTPS_ONLY.store(enabled, Relaxed);
}

/// Lets this host open over HTTP for the rest of the session.
pub fn allow_http(url: &str) {
    if let Some(host) = site_settings::host_of(url)
        && let Ok(mut allowed) = HTTP_ALLOWED.lock()
    {
        allowed.insert(host);
    }
}

#[cfg(target_os = "linux")]
pub fn passwords_enabled() -> bool {
    PASSWORDS.load(Relaxed)
}

pub fn set_passwords(enabled: bool) {
    PASSWORDS.store(enabled, Relaxed);
}

pub fn set_extensions(enabled: bool) {
    EXTENSIONS.store(enabled, Relaxed);
}

pub fn extensions_enabled() -> bool {
    EXTENSIONS.load(Relaxed)
}

/// The Chromium runtime style for new tabs: Chrome style runs extensions.
pub fn runtime_style() -> RuntimeStyle {
    if extensions_enabled() {
        RuntimeStyle::CHROME
    } else {
        RuntimeStyle::ALLOY
    }
}

fn is_local(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => {
            host == "localhost"
                || [".localhost", ".local", ".test", ".internal", ".lan"]
                    .iter()
                    .any(|suffix| host.ends_with(suffix))
                || !host.contains('.')
        }
        Some(url::Host::Ipv4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        None => true,
    }
}

/// The HTTPS address to try instead of `address`, when HTTPS-only mode applies to it.
fn https_upgrade(address: &str, enabled: bool) -> Option<String> {
    if !enabled {
        return None;
    }
    let mut url = url::Url::parse(address).ok()?;
    if url.scheme() != "http" || is_local(&url) {
        return None;
    }
    let host = url.host_str()?.to_owned();
    if HTTP_ALLOWED
        .lock()
        .is_ok_and(|allowed| allowed.contains(&host))
    {
        return None;
    }
    url.set_scheme("https").ok()?;
    if url.port() == Some(80) {
        url.set_port(None).ok()?;
    }
    Some(url.into())
}

/// Makes Chromium delete cookies and site data when Lume closes, except for the hosts listed.
pub fn set_clear_on_exit(enabled: bool) {
    if let Some(context) = request_context_get_global_context() {
        context.set_content_setting(
            None,
            None,
            ContentSettingTypes::COOKIES,
            if enabled {
                ContentSettingValues::SESSION_ONLY
            } else {
                ContentSettingValues::DEFAULT
            },
        );
    }
}

/// Keeps the data of `host` when Lume clears data on exit.
pub fn keep_site_data(host: &str, keep: bool) {
    if let Some(context) = request_context_get_global_context() {
        for scheme in ["https", "http"] {
            let url = CefString::from(format!("{scheme}://{host}/").as_str());
            context.set_content_setting(
                Some(&url),
                Some(&url),
                ContentSettingTypes::COOKIES,
                if keep {
                    ContentSettingValues::ALLOW
                } else {
                    ContentSettingValues::DEFAULT
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_only_public_http_addresses() {
        assert_eq!(
            https_upgrade("http://example.org:80/a?b", true).as_deref(),
            Some("https://example.org/a?b")
        );
        assert_eq!(https_upgrade("http://example.org/", false), None);
        assert_eq!(https_upgrade("https://example.org/", true), None);
        for local in [
            "http://localhost:8080/",
            "http://127.0.0.1/",
            "http://192.168.1.4/",
            "http://[::1]/",
            "http://printer/",
            "http://app.test/",
        ] {
            assert_eq!(https_upgrade(local, true), None, "{local}");
        }
        allow_http("http://insecure.example/");
        assert_eq!(https_upgrade("http://insecure.example/x", true), None);
    }
}
