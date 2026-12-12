use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
};

#[cfg(feature = "embedded-chromium")]
use crate::chromium_linux::View as WebView;
use anyhow::{Context, Result, ensure};
#[cfg(not(feature = "embedded-chromium"))]
use gtk::glib::variant::ToVariant;
use gtk::{cairo, gdk, gio, glib, prelude::*};
use kurbo::{BezPath, PathEl, Point};
#[cfg(not(feature = "embedded-chromium"))]
use webkit2gtk::{
    CacheModel, CookieManagerExt, CookiePersistentStorage, Download, DownloadExt, LoadEvent,
    NavigationPolicyDecision, NavigationPolicyDecisionExt, PolicyDecisionExt, PolicyDecisionType,
    PrintOperation, PrintOperationExt, URIRequestExt, UserMessage, UserMessageExt, WebContext,
    WebContextExt, WebView, WebViewExt, WebsiteDataManager, WebsiteDataManagerExtManual,
    WebsiteDataTypes,
};

use crate::{
    address::{interpret_address, web_url},
    address_suggestions::{InlineEdit, Kind, Sources, add_open_tabs, has_matches},
    icon_paths::Glyph,
    import_data::{self, IMPORT_DETAIL, Item, PICK_PROFILE, Selection, SourceKind, Store},
    preferences::{BrowserLayout, Options, Preferences, Switch},
    search::{SearchEngine, SearchPreference},
    shortcuts::{Shortcut, Shortcuts},
};

#[path = "linux_bookmarks.rs"]
mod bookmarks_view;
#[cfg(feature = "embedded-chromium")]
#[path = "linux_context_menu.rs"]
mod context_menu_view;
#[path = "linux_customize.rs"]
mod customize_view;
#[cfg(feature = "embedded-chromium")]
#[path = "linux_downloads.rs"]
mod downloads_panel;
#[cfg(feature = "embedded-chromium")]
#[path = "linux_drag.rs"]
mod drag;
#[cfg(feature = "embedded-chromium")]
#[path = "linux_extras.rs"]
mod extras;
#[cfg(feature = "embedded-chromium")]
#[path = "linux_find.rs"]
mod find_bar;
#[path = "linux_history.rs"]
mod history_view;
#[cfg(feature = "embedded-chromium")]
#[path = "linux_memory.rs"]
mod memory_panel;
#[cfg(feature = "embedded-chromium")]
#[path = "linux_permissions.rs"]
mod permissions_view;
#[path = "linux_spaces.rs"]
mod spaces_view;

fn data_path(name: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            if name == "XDG_CACHE_HOME" {
                glib::user_cache_dir()
            } else {
                glib::user_data_dir()
            }
        })
        .join("lume")
}

fn packaged_path(variable: &str, relative: &str) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os(variable) {
        return Ok(path.into());
    }
    let exe = std::env::current_exe()?;
    Ok(exe
        .parent()
        .context("Could not locate the Lume directory")?
        .join(relative))
}

pub fn run() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    if arguments.iter().any(|arg| arg == "--version") {
        let engine = if cfg!(feature = "embedded-chromium") {
            "Chromium"
        } else {
            "WebKitGTK"
        };
        println!("Lume {} (Linux, {engine})", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    #[cfg(feature = "embedded-chromium")]
    let cef_args = cef::args::Args::new();
    #[cfg(feature = "embedded-chromium")]
    if let Some(code) =
        crate::chromium::Runtime::execute_child(cef_args.as_main_args(), std::ptr::null_mut())
    {
        std::process::exit(code);
    }
    #[cfg(not(feature = "embedded-chromium"))]
    let extension = packaged_path("LUME_WEB_EXTENSIONS", "../lib/lume/web-extensions")?;
    #[cfg(not(feature = "embedded-chromium"))]
    ensure!(
        extension.join("liblume_web_extension.so").is_file(),
        "Could not find the blocking extension in {}",
        extension.display()
    );
    let private = arguments.iter().any(|arg| arg == "--private");
    let temporary = private.then(tempfile::tempdir).transpose()?;
    let data = temporary
        .as_ref()
        .map(|directory| directory.path().to_owned())
        .unwrap_or_else(|| data_path("XDG_DATA_HOME"));
    if !private {
        // Private windows remember no site permissions: every request asks again.
        crate::site_permissions::configure(&data);
        #[cfg(feature = "embedded-chromium")]
        {
            crate::site_settings::configure(&data);
            crate::passwords::configure(&data);
            crate::chromium::set_extensions(
                Preferences::load(&data).options.enabled(Switch::Extensions),
            );
        }
    }
    #[cfg(not(feature = "embedded-chromium"))]
    let cache = data_path("XDG_CACHE_HOME");
    #[cfg(not(feature = "embedded-chromium"))]
    if !private {
        std::fs::create_dir_all(data.join("profile"))?;
        std::fs::create_dir_all(&cache)?;
    }
    #[cfg(feature = "embedded-chromium")]
    let _runtime = {
        gdk::set_allowed_backends("x11");
        ensure!(
            std::env::var_os("DISPLAY").is_some(),
            "Lume requires an X11 or XWayland display"
        );
        let Some(runtime) = crate::chromium::Runtime::start(
            cef_args.as_main_args(),
            std::ptr::null_mut(),
            &data.join("chromium-profile"),
        )?
        else {
            return Ok(());
        };
        runtime
    };
    let startup = arguments.iter().find_map(|arg| web_url(arg));
    let application =
        gtk::Application::new(Some("pt.lume.Browser"), gio::ApplicationFlags::NON_UNIQUE);
    let session: Rc<RefCell<Option<Rc<Browser>>>> = Rc::default();
    let active = Rc::clone(&session);
    application.connect_activate(move |app| {
        if let Some(browser) = active.borrow().as_ref() {
            browser.window.present();
            return;
        }
        #[cfg(not(feature = "embedded-chromium"))]
        let browser = Browser::new(app, &data, &cache, &extension, private);
        #[cfg(feature = "embedded-chromium")]
        let browser = Browser::new(app, &data, private);
        #[cfg(feature = "embedded-chromium")]
        let restored = browser.start_session();
        #[cfg(not(feature = "embedded-chromium"))]
        let restored = false;
        if !restored || startup.is_some() {
            browser.add_tab(false);
        }
        browser.window.show_all();
        if let Some(url) = &startup {
            browser.navigate(url.as_str());
        } else if !restored {
            browser.focus_address();
        }
        #[cfg(feature = "embedded-chromium")]
        {
            let current = Rc::downgrade(&active);
            browser.window.connect_destroy(move |_| {
                if let Some(current) = current.upgrade() {
                    current.borrow_mut().take();
                }
            });
        }
        active.replace(Some(browser));
    });
    application.connect_shutdown(move |_| {
        session.take();
    });
    application.run_with_args(&["lume"]);
    Ok(())
}

pub fn show_error(message: &str) {
    eprintln!("Lume: {message}");
}

struct Tab {
    pinned: Cell<bool>,
    #[cfg(feature = "embedded-chromium")]
    badge: gtk::Button,
    #[cfg(feature = "embedded-chromium")]
    last_active: Cell<std::time::Instant>,
    page: gtk::Box,
    frame: gtk::Overlay,
    outline: gtk::DrawingArea,
    label: gtk::Label,
    view: RefCell<Option<Rc<WebView>>>,
    split_box: gtk::Box,
    panes: gtk::Paned,
    split: RefCell<Option<WebView>>,
    split_url: RefCell<Option<String>>,
    saved: RefCell<Option<crate::workspaces::SavedTab>>,
    requested_url: RefCell<String>,
    ready: Cell<bool>,
    address_draft: RefCell<String>,
    last_visit: RefCell<String>,
    /// An internal page: settings, or history when `history` is set.
    settings: bool,
    history: bool,
    protection: Cell<bool>,
    blocked: Cell<u32>,
}

impl Tab {
    fn web_view(&self) -> Option<Rc<WebView>> {
        self.view.borrow().clone()
    }
}

struct Browser {
    window: gtk::ApplicationWindow,
    root: gtk::Box,
    toolbar: gtk::Box,
    /// Strip under the toolbar with the bookmarks; hidden unless the preference is on.
    bookmarks_bar: gtk::Box,
    bookmark_items: gtk::Box,
    bookmarks_more: gtk::MenuButton,
    /// Lume's own bookmarks, oldest first.
    bookmarks: RefCell<Vec<import_data::Entry>>,
    header_actions: gtk::Box,
    notebook: gtk::Notebook,
    address: gtk::Entry,
    back: gtk::Button,
    forward: gtk::Button,
    reload: gtk::Button,
    shield: gtk::Button,
    #[cfg(not(feature = "embedded-chromium"))]
    context: WebContext,
    tabs: RefCell<Vec<Rc<Tab>>>,
    workspaces: crate::workspaces::Store,
    workspace: RefCell<Option<String>>,
    switching_workspace: Cell<bool>,
    search: RefCell<SearchPreference>,
    preferences: RefCell<Preferences>,
    wallpaper_color: Cell<Option<u32>>,
    wallpaper_style: gtk::CssProvider,
    shortcuts: RefCell<Shortcuts>,
    customization_open: Cell<bool>,
    customization_scroll: Cell<f64>,
    import_store: Store,
    recent_store: Store,
    suggestion_sources: RefCell<Option<Sources>>,
    suggestion_rows: gtk::ListStore,
    updating_address: Cell<bool>,
    address_edit_generation: Cell<u64>,
    inline_address: RefCell<InlineEdit>,
    history: RefCell<Vec<import_data::Entry>>,
    /// Addresses of recently closed tabs, newest last.
    closed_tabs: RefCell<Vec<String>>,
    #[cfg(feature = "embedded-chromium")]
    data: PathBuf,
    private: bool,
    active_tab: RefCell<Option<Rc<Tab>>>,
    #[cfg(feature = "embedded-chromium")]
    find: find_bar::FindBar,
}

fn site_pixbuf(png: &[u8]) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(png));
    let image = gtk::gdk_pixbuf::Pixbuf::from_stream_at_scale(
        &stream,
        16,
        16,
        true,
        gio::Cancellable::NONE,
    )
    .ok()?;
    let (width, height) = (image.width(), image.height());
    if (width, height) == (16, 16) {
        return Some(image);
    }
    let square = gtk::gdk_pixbuf::Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, 16, 16)?;
    square.fill(0);
    image.copy_area(
        0,
        0,
        width,
        height,
        &square,
        (16 - width) / 2,
        (16 - height) / 2,
    );
    Some(square)
}

fn suggestion_glyph(icon: Glyph) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    thread_local! {
        static ICONS: RefCell<std::collections::HashMap<Glyph, gtk::gdk_pixbuf::Pixbuf>> =
            RefCell::default();
    }
    ICONS.with_borrow_mut(|icons| {
        if let Some(pixbuf) = icons.get(&icon) {
            return Some(pixbuf.clone());
        }
        let paths: Vec<_> = icon
            .paths()
            .iter()
            .filter_map(|path| BezPath::from_svg(path).ok())
            .collect();
        let surface = icon_surface(&paths, 16, 1).ok()?;
        let pixbuf = gdk::pixbuf_get_from_surface(&surface, 0, 0, 16, 16)?;
        icons.insert(icon, pixbuf.clone());
        Some(pixbuf)
    })
}

impl Browser {
    fn new(
        app: &gtk::Application,
        data: &Path,
        #[cfg(not(feature = "embedded-chromium"))] cache: &Path,
        #[cfg(not(feature = "embedded-chromium"))] extension: &Path,
        private: bool,
    ) -> Rc<Self> {
        #[cfg(not(feature = "embedded-chromium"))]
        let context = {
            let profile = data.join("profile");
            let manager = if private {
                WebsiteDataManager::new_ephemeral()
            } else {
                WebsiteDataManager::builder()
                    .base_data_directory(profile.to_string_lossy())
                    .base_cache_directory(cache.to_string_lossy())
                    .build()
            };
            let context = WebContext::with_website_data_manager(&manager);
            if !private && let Some(cookies) = context.cookie_manager() {
                cookies.set_persistent_storage(
                    &profile.join("cookies.sqlite").to_string_lossy(),
                    CookiePersistentStorage::Sqlite,
                );
            }
            let extension = extension.to_path_buf();
            context.connect_initialize_web_extensions(move |context| {
                context.set_web_extensions_directory(&extension.to_string_lossy())
            });
            context
        };
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Lume")
            .default_width(1180)
            .default_height(780)
            .build();
        window.set_role("lume-browser");
        if let Ok(icon) = packaged_path("LUME_ICON", "../share/icons/hicolor/256x256/apps/lume.png")
        {
            let _ = window.set_icon_from_file(icon);
        }
        let provider = gtk::CssProvider::new();
        if provider
            .load_from_data(include_bytes!("../linux/theme.css"))
            .is_ok()
            && let Some(screen) = gdk::Screen::default()
        {
            gtk::StyleContext::add_provider_for_screen(
                &screen,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        window.style_context().add_class("lume");
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        toolbar.style_context().add_class("toolbar");
        let back = icon_control(Glyph::Back, "go-previous-symbolic", "Back");
        let forward = icon_control(Glyph::Forward, "go-next-symbolic", "Forward");
        let reload = icon_control(Glyph::Reload, "view-refresh-symbolic", "Reload");
        let address = gtk::Entry::new();
        address.set_icon_from_pixbuf(
            gtk::EntryIconPosition::Primary,
            suggestion_glyph(Glyph::Find).as_ref(),
        );
        address.set_icon_activatable(gtk::EntryIconPosition::Primary, false);
        address.style_context().add_class("address");
        address.set_placeholder_text(Some("Search or enter an address"));
        let shield = control("Protection", "Protection and site settings");
        shield.style_context().add_class("shield");
        let menu = gtk::MenuButton::builder()
            .image(&icon_image(Glyph::Menu, "open-menu-symbolic"))
            .always_show_image(true)
            .tooltip_text("Lume menu")
            .build();
        for button in [&back, &forward, &reload] {
            toolbar.pack_start(button, false, false, 0);
        }
        toolbar.pack_start(&address, true, true, 0);
        toolbar.pack_end(&menu, false, false, 0);
        toolbar.pack_end(&shield, false, false, 0);
        let notebook = gtk::Notebook::new();
        notebook.style_context().add_class("tabs");
        notebook.set_scrollable(true);
        let plus = icon_control(Glyph::Plus, "list-add-symbolic", "New tab");
        let header_actions = gtk::Box::new(gtk::Orientation::Horizontal, 3);
        header_actions.pack_start(&plus, false, false, 0);
        notebook.set_action_widget(&header_actions, gtk::PackType::End);
        let bookmarks_bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        bookmarks_bar.style_context().add_class("bookmarks-bar");
        bookmarks_bar.set_no_show_all(true);
        let bookmark_items = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let bookmark_scroll =
            gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        // External: buttons that do not fit are clipped instead of widening the window.
        bookmark_scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        bookmark_scroll.add(&bookmark_items);
        let bookmarks_more = gtk::MenuButton::builder()
            .image(&icon_image(Glyph::ChevronDown, "pan-down-symbolic"))
            .always_show_image(true)
            .relief(gtk::ReliefStyle::None)
            .tooltip_text("All bookmarks")
            .build();
        bookmarks_bar.pack_start(&bookmark_scroll, true, true, 0);
        bookmarks_bar.pack_end(&bookmarks_more, false, false, 0);
        root.pack_start(&toolbar, false, false, 0);
        root.pack_start(&bookmarks_bar, false, false, 0);
        root.pack_start(&notebook, true, true, 0);
        #[cfg(feature = "embedded-chromium")]
        let find = find_bar::FindBar::new();
        #[cfg(feature = "embedded-chromium")]
        root.pack_start(&find.bar, false, false, 0);
        window.add(&root);
        let browser = Rc::new(Self {
            window,
            root,
            toolbar,
            bookmarks_bar,
            bookmark_items,
            bookmarks_more,
            bookmarks: RefCell::default(),
            header_actions,
            notebook,
            address,
            back,
            forward,
            reload,
            shield,
            #[cfg(not(feature = "embedded-chromium"))]
            context,
            tabs: RefCell::new(Vec::new()),
            search: RefCell::new(SearchPreference::load(data)),
            preferences: RefCell::new(Preferences::load(data)),
            workspaces: crate::workspaces::Store::new(data),
            workspace: RefCell::default(),
            switching_workspace: Cell::new(false),
            wallpaper_color: Cell::new(None),
            wallpaper_style: gtk::CssProvider::new(),
            shortcuts: RefCell::new(Shortcuts::load(data)),
            customization_open: Cell::new(false),
            customization_scroll: Cell::new(0.0),
            import_store: Store::new(data),
            recent_store: Store::recent(data),
            suggestion_sources: RefCell::default(),
            suggestion_rows: gtk::ListStore::new(&[
                gtk::gdk_pixbuf::Pixbuf::static_type(),
                String::static_type(),
                String::static_type(),
                String::static_type(),
                bool::static_type(),
                String::static_type(),
                bool::static_type(),
            ]),
            updating_address: Cell::new(false),
            address_edit_generation: Cell::new(0),
            inline_address: RefCell::default(),
            history: RefCell::default(),
            closed_tabs: RefCell::default(),
            #[cfg(feature = "embedded-chromium")]
            data: data.to_owned(),
            private,
            active_tab: RefCell::default(),
            #[cfg(feature = "embedded-chromium")]
            find,
        });

        let popover = gtk::Popover::new(Some(&menu));
        let actions = gtk::Box::new(gtk::Orientation::Vertical, 3);
        for (text, action) in [
            ("New tab", 0),
            ("New window", 1),
            ("New private window", 2),
            ("History", 3),
            ("Downloads", 4),
            ("Bookmark this page", 5),
            ("Bookmarks…", 18),
            ("Show bookmarks bar", 19),
            ("Clear browsing data…", 6),
            ("Settings", 7),
            ("About Lume", 11),
            ("Workspaces…", 12),
            ("Open or change split view…", 13),
            ("Close split view", 14),
            ("Close tab", 8),
            ("Print…", 9),
            ("Full screen", 10),
            #[cfg(feature = "embedded-chromium")]
            ("Memory panel", 15),
            ("Reopen closed tab", 16),
            #[cfg(feature = "embedded-chromium")]
            ("Developer tools", 17),
        ] {
            let button = gtk::Button::with_label(text);
            button.set_sensitive(!private || !matches!(action, 5 | 18 | 19));
            if matches!(action, 5 | 19) && !private {
                let browser = Rc::downgrade(&browser);
                let button_ref = button.downgrade();
                popover.connect_show(move |_| {
                    if let (Some(browser), Some(button)) = (browser.upgrade(), button_ref.upgrade())
                    {
                        if action == 5 {
                            let bookmarked = browser.current_page_bookmarked();
                            button.set_sensitive(bookmarked.is_some());
                            button.set_label(if bookmarked == Some(true) {
                                "Remove bookmark"
                            } else {
                                "Bookmark this page"
                            });
                        } else {
                            let shown = browser
                                .preferences
                                .borrow()
                                .options
                                .enabled(Switch::BookmarksBar);
                            button.set_label(if shown {
                                "Hide bookmarks bar"
                            } else {
                                "Show bookmarks bar"
                            });
                        }
                    }
                });
            }
            if private && action == 12 {
                button.set_sensitive(false);
            }
            if matches!(action, 13 | 14) {
                let browser = Rc::downgrade(&browser);
                let button_ref = button.downgrade();
                popover.connect_show(move |_| {
                    if let (Some(browser), Some(button)) = (browser.upgrade(), button_ref.upgrade())
                    {
                        button.set_sensitive(browser.current().is_some_and(|tab| {
                            if action == 13 {
                                tab.view.borrow().is_some()
                            } else {
                                tab.split.borrow().is_some()
                            }
                        }));
                    }
                });
            }
            actions.add(&button);
            let this = Rc::downgrade(&browser);
            let popup = popover.downgrade();
            button.connect_clicked(move |_| {
                if let Some(popup) = popup.upgrade() {
                    popup.popdown();
                }
                let Some(this) = this.upgrade() else {
                    return;
                };
                match action {
                    0 => {
                        this.add_tab(false);
                        this.focus_address();
                    }
                    1 => this.launch_window(false),
                    2 => this.launch_window(true),
                    3 => this.report(this.show_history()),
                    4 => this.show_downloads(),
                    5 => this.report(this.toggle_bookmark()),
                    18 => this.report(this.show_bookmarks()),
                    19 => {
                        let mut next = this.preferences.borrow().options.clone();
                        next.toggle(Switch::BookmarksBar);
                        this.report(this.save_options(next));
                    }
                    6 => this.clear_data(),
                    7 => this.open_settings(),
                    9 => this.print_page(),
                    10 => this.toggle_fullscreen(),
                    11 => {
                        let about = gtk::AboutDialog::builder()
                            .transient_for(&this.window)
                            .modal(true)
                            .program_name("Lume")
                            .version(env!("CARGO_PKG_VERSION"))
                            .build();
                        about.run();
                        about.close();
                    }
                    12 => this.report(this.show_workspaces()),
                    13 => this.prompt_address_action(crate::workspaces::AddressAction::Split),
                    14 => this.close_split(),
                    #[cfg(feature = "embedded-chromium")]
                    15 => this.show_memory_panel(),
                    16 => this.reopen_closed_tab(),
                    #[cfg(feature = "embedded-chromium")]
                    17 => this.toggle_dev_tools(),
                    _ => this.close_current(),
                }
            });
        }
        #[cfg(feature = "embedded-chromium")]
        browser.extra_menu(&actions, &popover);
        let menu_scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        menu_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        menu_scroll.set_max_content_height(480);
        menu_scroll.set_propagate_natural_height(true);
        menu_scroll.add(&actions);
        popover.add(&menu_scroll);
        menu_scroll.show_all();
        actions.show_all();
        menu.set_popover(Some(&popover));
        browser.connect_controls(&plus);
        browser.connect_bookmarks();
        #[cfg(feature = "embedded-chromium")]
        browser.connect_tab_drop();
        let this = Rc::downgrade(&browser);
        browser.window.connect_delete_event(move |_, _| {
            if let Some(this) = this.upgrade() {
                if let Err(error) = this.save_on_close() {
                    this.report(Err(error));
                    return glib::Propagation::Stop;
                }
                #[cfg(feature = "embedded-chromium")]
                if this.close_pages() {
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        #[cfg(not(feature = "embedded-chromium"))]
        let this = Rc::downgrade(&browser);
        #[cfg(not(feature = "embedded-chromium"))]
        browser
            .context
            .connect_download_started(move |_, download| {
                let this = this.clone();
                download.connect_decide_destination(move |download, suggested| {
                    if let Some(this) = this.upgrade() {
                        this.choose_download(download, suggested);
                    } else {
                        download.cancel();
                    }
                    true
                });
            });
        #[cfg(feature = "embedded-chromium")]
        {
            let this = Rc::downgrade(&browser);
            glib::timeout_add_local(std::time::Duration::from_millis(12), move || {
                let Some(browser) = this.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                cef::do_message_loop_work();
                browser.poll_chromium();
                glib::ControlFlow::Continue
            });
            browser.connect_find();
            browser.connect_extras();
        }
        browser.apply_appearance();
        if !private {
            if let Some(screen) = gdk::Screen::default() {
                gtk::StyleContext::add_provider_for_screen(
                    &screen,
                    &browser.wallpaper_style,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
                );
            }
            let path = browser.preferences.borrow().wallpaper_path();
            browser.use_wallpaper_color(crate::customize::wallpaper_color(&path, || {
                let bytes = crate::customize::read_wallpaper(&path).ok()?;
                customize_view::sample_wallpaper(&bytes).ok().flatten()
            }));
        }
        browser
    }

    fn use_wallpaper_color(&self, color: Option<u32>) {
        self.wallpaper_color.set(color);
        let css = color.map_or_else(String::new, |_| {
            let tint = |base, strength| crate::customize::tint(base, color, strength);
            let frame = tint(0x1e2020, 33);
            let field = tint(0x303333, 26);
            let focus = tint(0x3a3c3c, 26);
            let tab = tint(0x343737, 32);
            let hover = tint(0x3a3d3d, 29);
            let outline = tint(0x464949, 29);
            let panel = tint(0x202129, 22);
            format!(".lume, .lume .toolbar, .lume .tabs, .lume .tabs > header, .lume .tabs tab {{ background-color: #{frame:06x}; }}
                .lume .tabs tab:checked {{ background-color: #{tab:06x}; }}
                .lume .tabs tab:hover, .lume .toolbar button:hover {{ background-color: #{hover:06x}; }}
                .lume .address, .lume .toolbar button {{ background-color: #{field:06x}; border-color: #{outline:06x}; }}
                .lume .address:focus {{ background-color: #{focus:06x}; border-color: #{outline:06x}; }}
                .lume .address.suggestions-open:focus {{ border-color: #{focus:06x}; }}
                window.popup treeview.view {{ background-color: #{focus:06x}; }}
                .lume .customize-panel {{ background-color: #{panel:06x}; }}")
        });
        let _ = self.wallpaper_style.load_from_data(css.as_bytes());
    }

    fn connect_controls(self: &Rc<Self>, plus: &gtk::Button) {
        self.connect_address_suggestions();
        let this = Rc::downgrade(self);
        self.address.connect_activate(move |entry| {
            if let Some(this) = this.upgrade() {
                let text = entry.text();
                let target = this.inline_address.borrow().target(&text);
                if let Some(url) = target {
                    this.navigate(&url);
                } else {
                    this.submit(&text);
                }
            }
        });
        let this = Rc::downgrade(self);
        self.address.connect_has_focus_notify(move |entry| {
            if !entry.has_focus()
                && let Some(this) = this.upgrade()
            {
                this.dismiss_suggestions();
            }
            if let Some(this) = this.upgrade()
                && let Some(index) = this.notebook.current_page()
                && this
                    .current()
                    .is_some_and(|tab| tab.view.borrow().is_some())
            {
                this.update(index as usize, true);
                if entry.has_focus() {
                    entry.select_region(0, -1);
                }
            }
        });
        let this = Rc::downgrade(self);
        plus.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.add_tab(false);
                this.focus_address();
            }
        });
        let this = Rc::downgrade(self);
        self.notebook.connect_switch_page(move |_, _, index| {
            if let Some(this) = this.upgrade() {
                this.dismiss_suggestions();
                #[cfg(feature = "embedded-chromium")]
                this.end_find();
                if this.switching_workspace.get() {
                    return;
                }
                #[cfg(feature = "embedded-chromium")]
                if let Some(previous) = this.active_tab.borrow().as_ref() {
                    previous.last_active.set(std::time::Instant::now());
                }
                if let Some(previous) = this.active_tab.borrow_mut().take()
                    && previous.view.borrow().is_none()
                    && previous.saved.borrow().is_none()
                    && !previous.settings
                {
                    previous
                        .address_draft
                        .replace(this.address.text().to_string());
                }
                this.active_tab
                    .replace(this.tabs.borrow().get(index as usize).cloned());
                if this.preferences.borrow().options.new_tab.most_visited
                    && let Some(tab) = this.active_tab.borrow().as_ref()
                {
                    this.rebuild_home(tab);
                }
                if this
                    .active_tab
                    .borrow()
                    .as_ref()
                    .is_some_and(|tab| tab.history)
                {
                    this.refresh_history_tab();
                }
                this.update(index as usize, true);
                this.queue_saved_tab(index);
            }
        });
        let this = Rc::downgrade(self);
        self.window.connect_size_allocate(move |_, allocation| {
            if let Some(this) = this.upgrade() {
                this.layout_toolbar(allocation.width());
            }
        });
        if let Some(settings) = gtk::Settings::default() {
            for property in ["gtk-theme-name", "gtk-application-prefer-dark-theme"] {
                let browser = Rc::downgrade(self);
                settings.connect_notify_local(Some(property), move |_, _| {
                    if let Some(browser) = browser.upgrade()
                        && browser.preferences.borrow().options.new_tab.mode
                            == crate::customize::Mode::System
                    {
                        browser.rebuild_homes();
                    }
                });
            }
        }
        for (button, action) in [(&self.back, 0), (&self.forward, 1), (&self.reload, 2)] {
            let this = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(tab) = this.upgrade().and_then(|this| this.current())
                    && let Some(view) = tab.web_view()
                {
                    match action {
                        0 => view.go_back(),
                        1 => view.go_forward(),
                        _ => view.reload(),
                    }
                }
            });
        }
        let this = Rc::downgrade(self);
        self.shield.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                #[cfg(feature = "embedded-chromium")]
                this.site_menu();
                #[cfg(not(feature = "embedded-chromium"))]
                this.toggle();
            }
        });
        let this = Rc::downgrade(self);
        self.window.connect_key_press_event(move |_, event| {
            let Some(this) = this.upgrade() else {
                return glib::Propagation::Proceed;
            };
            use gdk::keys::constants as key;
            let ctrl = event.state().contains(gdk::ModifierType::CONTROL_MASK);
            let shift = event.state().contains(gdk::ModifierType::SHIFT_MASK);
            if ctrl && shift && event.keyval() == key::N {
                this.launch_window(true);
                return glib::Propagation::Stop;
            }
            if ctrl && shift && event.keyval() == key::Delete {
                this.clear_data();
                return glib::Propagation::Stop;
            }
            if event.keyval() == key::Escape
                && this.customization_open.get()
                && !this.address.has_focus()
                && this
                    .current()
                    .is_some_and(|tab| !tab.settings && tab.view.borrow().is_none())
            {
                customize_view::change_panel(&this, false);
                return glib::Propagation::Stop;
            }
            match (ctrl, event.keyval()) {
                #[cfg(feature = "embedded-chromium")]
                (true, key::A) if shift => this.search_tabs(),
                #[cfg(feature = "embedded-chromium")]
                (true, key::f) => this.open_find(),
                #[cfg(feature = "embedded-chromium")]
                (false, key::F3) => this.find_step(!shift),
                (true, key::l) => this.focus_address(),
                (true, key::T) => this.reopen_closed_tab(),
                #[cfg(feature = "embedded-chromium")]
                (false, key::F12) => this.toggle_dev_tools(),
                (true, key::t) => {
                    this.add_tab(false);
                    this.focus_address();
                }
                (true, key::w) => this.close_current(),
                (true, key::comma) => this.open_settings(),
                (true, key::n) => this.launch_window(false),
                (true, key::h) => this.report(this.show_history()),
                (true, key::j) => this.show_downloads(),
                (true, key::d) => this.report(this.toggle_bookmark()),
                (true, key::O) => this.report(this.show_bookmarks()),
                (true, key::p) => this.print_page(),
                (true, key::plus | key::equal) => this.zoom(0.1),
                (true, key::minus) => this.zoom(-0.1),
                (true, key::_0) => this.zoom(0.0),
                (true, key::Tab | key::ISO_Left_Tab) => {
                    let count = this.notebook.n_pages();
                    if let Some(page) = this.notebook.current_page().filter(|_| count > 0) {
                        this.notebook.set_current_page(Some(if shift {
                            (page + count - 1) % count
                        } else {
                            (page + 1) % count
                        }));
                    }
                }
                (true, key::r) | (false, key::F5) => this.reload.clicked(),
                (false, key::F11) => this.toggle_fullscreen(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
    }

    fn add_tab(self: &Rc<Self>, settings: bool) -> Rc<Tab> {
        self.add_tab_with_saved(settings, None)
    }

    fn add_tab_with_saved(
        self: &Rc<Self>,
        settings: bool,
        saved: Option<crate::workspaces::SavedTab>,
    ) -> Rc<Tab> {
        self.build_tab(settings, false, saved)
    }

    fn build_tab(
        self: &Rc<Self>,
        settings: bool,
        history: bool,
        saved: Option<crate::workspaces::SavedTab>,
    ) -> Rc<Tab> {
        let title = saved
            .as_ref()
            .map(|saved| saved.title.as_str())
            .filter(|title| !title.is_empty())
            .unwrap_or(if history {
                "History"
            } else if settings {
                "Settings"
            } else {
                "New tab"
            });
        let label = gtk::Label::new(Some(title));
        label.set_max_width_chars(23);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let close = icon_control(Glyph::Close, "window-close-symbolic", "Close tab");
        close.style_context().add_class("tab-close");
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.style_context().add_class("tab-enter");
        #[cfg(feature = "embedded-chromium")]
        let grab = {
            let grab = gtk::EventBox::new();
            grab.set_visible_window(false);
            grab.add(&label);
            header.pack_start(&grab, true, true, 0);
            grab
        };
        #[cfg(not(feature = "embedded-chromium"))]
        header.pack_start(&label, true, true, 0);
        header.pack_end(&close, false, false, 0);
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let frame = gtk::Overlay::new();
        let panes = gtk::Paned::new(gtk::Orientation::Horizontal);
        panes.set_hexpand(true);
        panes.set_vexpand(true);
        let split_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        split_box.set_no_show_all(true);
        panes.pack1(&page, true, false);
        panes.pack2(&split_box, true, false);
        frame.add(&panes);
        let margin = if self
            .preferences
            .borrow()
            .options
            .enabled(Switch::RoundedFrame)
        {
            8
        } else {
            0
        };
        frame.set_margin_start(margin);
        frame.set_margin_end(margin);
        frame.set_margin_bottom(margin);
        let outline = gtk::DrawingArea::new();
        outline.set_has_window(false);
        frame.add_overlay(&outline);
        frame.set_overlay_pass_through(&outline, true);
        let this = Rc::downgrade(self);
        outline.connect_draw(move |area, dc| {
            if this.upgrade().is_some_and(|this| {
                this.preferences
                    .borrow()
                    .options
                    .enabled(Switch::RoundedFrame)
            }) {
                draw_page_outline(
                    dc,
                    f64::from(area.allocated_width()),
                    f64::from(area.allocated_height()),
                );
            }
            glib::Propagation::Proceed
        });
        #[cfg(feature = "embedded-chromium")]
        let badge = gtk::Button::new();
        #[cfg(feature = "embedded-chromium")]
        {
            badge.set_no_show_all(true);
            badge.set_relief(gtk::ReliefStyle::None);
            header.pack_start(&badge, false, false, 0);
        }
        let tab = Rc::new(Tab {
            pinned: Cell::new(saved.as_ref().is_some_and(|s| s.pinned)),
            #[cfg(feature = "embedded-chromium")]
            badge,
            #[cfg(feature = "embedded-chromium")]
            last_active: Cell::new(std::time::Instant::now()),
            page,
            frame,
            outline,
            label,
            view: RefCell::default(),
            split_box,
            panes,
            split: RefCell::default(),
            split_url: RefCell::default(),
            saved: RefCell::new(saved),
            requested_url: RefCell::default(),
            ready: Cell::new(false),
            address_draft: RefCell::default(),
            last_visit: RefCell::default(),
            settings,
            history,
            protection: Cell::new(self.preferences.borrow().options.enabled(Switch::Blocking)),
            blocked: Cell::new(0),
        });
        let this = Rc::downgrade(self);
        #[cfg(feature = "embedded-chromium")]
        if !settings {
            self.connect_tab_drag(&tab, &grab);
            self.connect_tab_menu(&tab, &grab);
        }
        let tab_ref = Rc::downgrade(&tab);
        close.connect_clicked(move |_| {
            if let (Some(this), Some(tab)) = (this.upgrade(), tab_ref.upgrade()) {
                this.close_tab(&tab);
            }
        });
        if history {
            self.history_page(&tab);
        } else if settings {
            self.settings_page(&tab);
        } else {
            self.home_page(&tab);
        }
        self.tabs.borrow_mut().push(Rc::clone(&tab));
        let index = self.notebook.append_page(&tab.frame, Some(&header));
        header.show_all();
        tab.frame.show_all();
        if !self.switching_workspace.get() {
            self.notebook.set_current_page(Some(index));
            self.layout_toolbar(self.window.allocated_width());
            self.update(index as usize, true);
        }
        tab
    }

    fn current(&self) -> Option<Rc<Tab>> {
        self.notebook
            .current_page()
            .and_then(|index| self.tabs.borrow().get(index as usize).cloned())
    }

    fn close_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        let Some(index) = self
            .tabs
            .borrow()
            .iter()
            .position(|item| Rc::ptr_eq(item, tab))
        else {
            return;
        };
        if self.tabs.borrow().len() == 1 {
            self.window.close();
            return;
        }
        self.remember_closed_tab(tab);
        self.tabs.borrow_mut().remove(index);
        self.notebook.remove_page(Some(index as u32));
        self.show_bookmarks_bar();
        self.layout_toolbar(self.window.allocated_width());
        if let Some(index) = self.notebook.current_page() {
            self.update(index as usize, true);
        }
    }

    /// Keeps the address of a web page being closed so Ctrl+Shift+T can bring it back.
    fn remember_closed_tab(&self, tab: &Tab) {
        let address = tab
            .web_view()
            .and_then(|view| view.uri().map(|uri| uri.to_string()))
            .or_else(|| tab.saved.borrow().as_ref().map(|saved| saved.url.clone()));
        if let Some(url) = address.as_deref().and_then(web_url) {
            let mut closed = self.closed_tabs.borrow_mut();
            closed.push(url.into());
            if closed.len() > CLOSED_TAB_LIMIT {
                closed.remove(0);
            }
        }
    }

    fn reopen_closed_tab(self: &Rc<Self>) {
        let Some(url) = self.closed_tabs.borrow_mut().pop() else {
            return;
        };
        self.add_tab(false);
        self.navigate(&url);
    }

    #[cfg(feature = "embedded-chromium")]
    fn toggle_dev_tools(&self) {
        if let Some(view) = self.current().and_then(|tab| tab.web_view()) {
            view.page.toggle_dev_tools();
        }
    }

    // Keep the X11 parents alive until Chromium has processed close_browser.
    #[cfg(feature = "embedded-chromium")]
    fn close_pages(&self) -> bool {
        use cef::ImplBrowser;
        let mut pages = Vec::new();
        for tab in self.tabs.borrow().iter() {
            if let Some(view) = tab.view.take() {
                pages.push(view.page.browser.clone());
            }
            if let Some(view) = tab.split.take() {
                pages.push(view.page.browser.clone());
            }
        }
        if pages.is_empty() {
            return false;
        }
        self.window.hide();
        let window = self.window.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
            pages.retain(|p| p.is_valid() != 0);
            if !pages.is_empty() {
                return glib::ControlFlow::Continue;
            }
            // All native children have closed and no more callbacks need this window.
            unsafe { window.destroy() };
            glib::ControlFlow::Break
        });
        true
    }

    fn save_on_close(self: &Rc<Self>) -> Result<()> {
        self.save_current_workspace()?;
        #[cfg(feature = "embedded-chromium")]
        self.finish_session()?;
        Ok(())
    }
    fn close_current(self: &Rc<Self>) {
        if let Some(tab) = self.current() {
            self.close_tab(&tab);
        }
    }

    fn focus_address(&self) {
        self.address.grab_focus();
        self.address.select_region(0, -1);
    }

    fn connect_address_suggestions(self: &Rc<Self>) {
        let completion = gtk::EntryCompletion::new();
        completion.set_model(Some(&self.suggestion_rows));
        completion.set_minimum_key_length(1);
        completion.set_popup_set_width(true);
        completion.set_popup_single_match(true);
        completion.set_match_func(|_, _, _| true);
        let icon = gtk::CellRendererPixbuf::new();
        icon.set_padding(5, 0);
        gtk::prelude::CellLayoutExt::pack_start(&completion, &icon, false);
        gtk::prelude::CellLayoutExt::add_attribute(&completion, &icon, "pixbuf", 0);
        gtk::prelude::CellLayoutExt::add_attribute(&completion, &icon, "cell-background", 5);
        let text = gtk::CellRendererText::new();
        text.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text.set_padding(5, 5);
        gtk::prelude::CellLayoutExt::pack_start(&completion, &text, true);
        gtk::prelude::CellLayoutExt::add_attribute(&completion, &text, "markup", 1);
        gtk::prelude::CellLayoutExt::add_attribute(&completion, &text, "cell-background", 5);
        let action = gtk::CellRendererText::new();
        action.set_padding(8, 5);
        gtk::prelude::CellLayoutExt::pack_end(&completion, &action, false);
        gtk::prelude::CellLayoutExt::add_attribute(&completion, &action, "text", 2);
        gtk::prelude::CellLayoutExt::add_attribute(&completion, &action, "cell-background", 5);

        let this = Rc::downgrade(self);
        completion.connect_match_selected(move |_, model, item| {
            let Ok(url) = model.value(item, 3).get::<String>() else {
                return glib::Propagation::Stop;
            };
            let switch = model.value(item, 4).get::<bool>().unwrap_or(false);
            let search = this.upgrade().is_some_and(|b| {
                b.address
                    .text()
                    .starts_with(crate::address_suggestions::TAB_SEARCH.trim_end())
            });
            let this = this.clone();
            glib::idle_add_local_once(move || {
                if let Some(this) = this.upgrade() {
                    this.open_address_suggestion(&url, switch, search);
                }
            });
            glib::Propagation::Stop
        });
        let this = Rc::downgrade(self);
        self.address.connect_key_press_event(move |entry, event| {
            use gdk::keys::constants as key;
            let Some(this) = this.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if event.keyval() == key::Escape && this.suggestion_rows.iter_n_children(None) > 0 {
                this.dismiss_suggestions();
                this.inline_address
                    .borrow_mut()
                    .update(&entry.text(), &[], false);
            } else if matches!(event.keyval(), key::Right | key::Tab)
                && this.inline_suffix_selected()
                && !event.state().intersects(
                    gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::MOD1_MASK,
                )
            {
                entry.set_position(-1);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.address.set_completion(Some(&completion));
        let this = Rc::downgrade(self);
        self.address.connect_changed(move |_| {
            let Some(this) = this.upgrade() else { return };
            if this.updating_address.get() {
                return;
            }
            let generation = this.address_edit_generation.get().wrapping_add(1);
            this.address_edit_generation.set(generation);
            let this = Rc::downgrade(&this);
            glib::idle_add_local_once(move || {
                if let Some(this) = this.upgrade()
                    && this.address_edit_generation.get() == generation
                {
                    this.suggest_address();
                }
            });
        });
    }

    fn tab_matches(&self, input: &str) -> Option<Vec<crate::address_suggestions::Suggestion>> {
        use crate::address_suggestions::{TAB_SEARCH, tab_search};
        if !input.starts_with(TAB_SEARCH.trim_end()) {
            return None;
        }
        let current = self.notebook.current_page();
        let tabs = self.tabs.borrow();
        let open = tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i as u32) != current)
            .map(|(_, t)| {
                let tab = t.snapshot();
                (tab.title, tab.url)
            });
        let saved = if self.private {
            Vec::new()
        } else {
            self.workspaces.load().unwrap_or_default()
        };
        let saved = saved
            .into_iter()
            .filter(|w| self.workspace.borrow().as_ref() != Some(&w.name))
            .flat_map(|w| {
                w.session
                    .tabs
                    .into_iter()
                    .map(move |t| (w.name.clone(), t.title, t.url))
            });
        tab_search(input, open, saved)
    }

    fn suggest_address(&self) {
        self.suggestion_rows.clear();
        let input = self.address.text();
        if !self.address.has_focus() || input.trim().is_empty() {
            self.inline_address.borrow_mut().update(&input, &[], false);
            self.refresh_address_icon();
            self.address
                .style_context()
                .remove_class("suggestions-open");
            return;
        }
        let matches = self.tab_matches(&input);
        let searching = matches.is_some();
        let mut items = matches.unwrap_or_else(|| {
            let mut sources = self.suggestion_sources.borrow_mut();
            let sources = sources.get_or_insert_with(|| {
                if self.private {
                    Sources::default()
                } else {
                    Sources::load(&self.import_store, &self.recent_store)
                }
            });
            let shortcuts = self.shortcuts.borrow();
            let links = if self.private {
                &[][..]
            } else {
                &shortcuts.entries
            };
            let mut items = sources.suggest(&input, self.search.borrow().engine, links);
            let current = self.notebook.current_page().map(|index| index as usize);
            add_open_tabs(
                &mut items,
                &input,
                self.tabs
                    .borrow()
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| Some(*index) != current)
                    .filter_map(|(_, tab)| {
                        Some((
                            tab.label.text().to_string(),
                            tab.web_view()?.uri()?.to_string(),
                        ))
                    }),
            );
            items
        });
        let at_end = !searching
            && self.address.selection_bounds().is_none()
            && self.address.position() as usize == input.chars().count();
        self.inline_address
            .borrow_mut()
            .update(&input, &items, at_end);
        self.refresh_address_icon();
        if !searching && !has_matches(&items) {
            self.address
                .style_context()
                .remove_class("suggestions-open");
            return;
        }
        if let Some(completion) = &self.inline_address.borrow().completion {
            completion.prioritize(&mut items);
            self.updating_address.set(true);
            let mut end = completion.prefix_len as i32;
            self.address
                .insert_text(&completion.text[completion.prefix_len..], &mut end);
            self.address
                .select_region(completion.prefix_len as i32, end);
            self.updating_address.set(false);
        }
        let preview_first = self.inline_address.borrow().completion.is_some();
        for (index, item) in items.into_iter().enumerate() {
            let icon = item
                .site_icon()
                .and_then(|bytes| site_pixbuf(&bytes))
                .or_else(|| {
                    suggestion_glyph(match item.kind {
                        Kind::Search => Glyph::Find,
                        Kind::Address | Kind::Shortcut | Kind::StarterSite => Glyph::Globe,
                        Kind::History => Glyph::History,
                        Kind::Bookmark => Glyph::Star,
                        Kind::OpenTab => Glyph::Tab,
                    })
                });
            let allow_site_icon = item.kind != Kind::Search;
            let title = glib::markup_escape_text(&item.title);
            let detail = glib::markup_escape_text(&item.detail);
            let markup = format!(
                "<span foreground=\"#f0eff7\">{title}</span>  <span foreground=\"#c0caff\">· {detail}</span>"
            );
            let switch = item.kind == Kind::OpenTab;
            let action = if switch { "Switch to tab" } else { "" };
            let base = if index == 0 && preview_first {
                0x454a50
            } else {
                0x3a3c3c
            };
            let background = format!(
                "#{:06x}",
                crate::customize::tint(base, self.wallpaper_color.get(), 26)
            );
            self.suggestion_rows.insert_with_values(
                None,
                &[
                    (0, &icon),
                    (1, &markup),
                    (2, &action),
                    (3, &item.url),
                    (4, &switch),
                    (5, &background),
                    (6, &allow_site_icon),
                ],
            );
        }
        self.address.style_context().add_class("suggestions-open");
    }

    fn refresh_address_icon(&self) {
        let icon = self
            .inline_address
            .borrow()
            .completion
            .as_ref()
            .and_then(|completion| crate::site_icons::for_url(&completion.source_url))
            .and_then(|bytes| site_pixbuf(&bytes))
            .or_else(|| suggestion_glyph(Glyph::Find));
        self.address
            .set_icon_from_pixbuf(gtk::EntryIconPosition::Primary, icon.as_ref());
    }

    #[cfg(feature = "embedded-chromium")]
    fn refresh_suggestion_icons(&self) {
        self.refresh_address_icon();
        if let Some(row) = self.suggestion_rows.iter_first() {
            loop {
                if self
                    .suggestion_rows
                    .value(&row, 6)
                    .get::<bool>()
                    .unwrap_or(false)
                    && let Ok(url) = self.suggestion_rows.value(&row, 3).get::<String>()
                    && let Some(image) =
                        crate::site_icons::for_url(&url).and_then(|bytes| site_pixbuf(&bytes))
                {
                    self.suggestion_rows.set(&row, &[(0, &image)]);
                }
                if !self.suggestion_rows.iter_next(&row) {
                    break;
                }
            }
        }
    }

    fn open_address_suggestion(self: &Rc<Self>, url: &str, switch: bool, search: bool) {
        if url.is_empty() {
            return;
        }
        if switch {
            let current = self.notebook.current_page();
            let target = self
                .tabs
                .borrow()
                .iter()
                .enumerate()
                .find_map(|(index, tab)| {
                    let index = index as u32;
                    let matches = tab.snapshot().url == url;
                    (Some(index) != current && matches).then_some(index)
                });
            if let Some(target) = target {
                self.notebook.set_current_page(Some(target));
                if let Some(tab) = self.current()
                    && let Some(view) = tab.web_view()
                {
                    view.grab_focus();
                }
                return;
            }
        }
        if search {
            self.add_tab(false);
        }
        self.navigate(url);
    }

    fn inline_suffix_selected(&self) -> bool {
        self.address.selection_bounds().is_some_and(|(start, end)| {
            self.inline_address.borrow().selected_suffix(
                &self.address.text(),
                start as usize,
                end as usize,
            )
        })
    }

    fn dismiss_suggestions(&self) {
        self.address_edit_generation
            .set(self.address_edit_generation.get().wrapping_add(1));
        if self.inline_suffix_selected() {
            self.updating_address.set(true);
            self.address.delete_selection();
            self.updating_address.set(false);
        }
        self.inline_address.replace(InlineEdit::default());
        self.refresh_address_icon();
        self.suggestion_rows.clear();
        self.address
            .style_context()
            .remove_class("suggestions-open");
        self.suggestion_sources.borrow_mut().take();
    }

    fn submit(self: &Rc<Self>, input: &str) {
        if let Some(matches) = self.tab_matches(input) {
            if let Some(best) = matches.first() {
                self.open_address_suggestion(&best.url, best.kind == Kind::OpenTab, true);
            }
            return;
        }
        match input.trim().trim_end_matches('/') {
            "lume://settings" => return self.open_settings(),
            crate::history::PAGE_URL => return self.open_history(),
            #[cfg(feature = "embedded-chromium")]
            crate::chromium::EXTENSIONS_PAGE if crate::chromium::extensions_enabled() => {
                return self.navigate(crate::chromium::EXTENSIONS_PAGE);
            }
            _ => {}
        }
        let target = interpret_address(input, self.search.borrow().engine);
        if let Some(target) = target {
            self.navigate(target.as_str());
        }
    }

    fn navigate(self: &Rc<Self>, uri: &str) {
        self.dismiss_suggestions();
        let tab = match self.current() {
            Some(tab) if !tab.settings => tab,
            _ => self.add_tab(false),
        };
        tab.saved.borrow_mut().take();
        let view = if let Some(view) = tab.web_view() {
            view
        } else {
            #[cfg(not(feature = "embedded-chromium"))]
            let view = self.create_view(&tab);
            #[cfg(feature = "embedded-chromium")]
            let view = {
                let widget = gtk::DrawingArea::new();
                tab.page.pack_start(&widget, true, true, 0);
                widget.show();
                let view = match WebView::create(widget.clone(), tab.protection.get()) {
                    Ok(view) => view,
                    Err(error) => {
                        tab.page.remove(&widget);
                        self.report(Err(error));
                        return;
                    }
                };
                for child in tab.page.children() {
                    if child != view.widget {
                        tab.page.remove(&child);
                    }
                }
                view
            };
            let view = Rc::new(view);
            tab.view.replace(Some(Rc::clone(&view)));
            view
        };
        tab.requested_url.replace(uri.into());
        view.load_uri(uri);
        if tab.ready.get() {
            view.grab_focus();
        } else {
            self.window.grab_focus();
        }
    }

    #[cfg(not(feature = "embedded-chromium"))]
    fn create_view(self: &Rc<Self>, tab: &Rc<Tab>) -> WebView {
        let view = WebView::with_context(&self.context);
        view.set_opacity(0.0);
        let this = Rc::downgrade(self);
        view.connect_decide_policy(move |_, decision, kind| {
            if !matches!(
                kind,
                PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction
            ) {
                return false;
            }
            let Some(nav) = decision.downcast_ref::<NavigationPolicyDecision>() else {
                return false;
            };
            let Some(uri) = nav
                .navigation_action()
                .and_then(|action| action.request())
                .and_then(|request| request.uri())
            else {
                return false;
            };
            if kind == PolicyDecisionType::NewWindowAction {
                decision.ignore();
                if let Some(this) = this.upgrade()
                    && web_url(uri.as_str()).is_some()
                {
                    this.add_tab(false);
                    this.navigate(uri.as_str());
                }
                return true;
            }
            if web_url(uri.as_str()).is_none() && uri != "about:blank" {
                decision.ignore();
                return true;
            }
            false
        });
        let this = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        view.connect_load_changed(move |view, event| {
            let (Some(this), Some(tab)) = (this.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            if event == LoadEvent::Started {
                tab.blocked.set(0);
            }
            if event == LoadEvent::Committed && !tab.protection.get() {
                apply_blocking(view, false, false, &tab);
            }
            if event == LoadEvent::Committed && !tab.ready.get() {
                let view = view.downgrade();
                let tab = Rc::downgrade(&tab);
                glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
                    if let (Some(view), Some(tab)) = (view.upgrade(), tab.upgrade()) {
                        reveal_view(&view, &tab);
                    }
                });
            }
            if event == LoadEvent::Finished {
                reveal_view(view, &tab);
                this.record_visit(view, &tab);
                if tab.protection.get() {
                    apply_cosmetic_filter(view);
                }
            }
            this.refresh(&tab);
        });
        let this = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        view.connect_estimated_load_progress_notify(move |_| {
            if let (Some(this), Some(tab)) = (this.upgrade(), weak_tab.upgrade()) {
                this.refresh(&tab);
            }
        });
        let this = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        view.connect_title_notify(move |_| {
            if let (Some(this), Some(tab)) = (this.upgrade(), weak_tab.upgrade()) {
                this.refresh(&tab);
            }
        });
        let this = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        view.connect_user_message_received(move |_, message| {
            if message.name().as_deref() != Some("lume:blocked") {
                return false;
            }
            if let (Some(this), Some(tab), Some(count)) = (
                this.upgrade(),
                weak_tab.upgrade(),
                message.parameters().and_then(|value| value.get::<u32>()),
            ) {
                tab.blocked.set(count);
                this.refresh(&tab);
            }
            true
        });
        for child in tab.page.children() {
            tab.page.remove(&child);
        }
        tab.page.pack_start(&view, true, true, 0);
        view.show();
        view
    }

    #[cfg(feature = "embedded-chromium")]
    fn poll_chromium(self: &Rc<Self>) {
        use crate::chromium::Event;
        use cef::sys::cef_event_flags_t as Flags;
        if let Some(url) = crate::chromium::take_relaunch() {
            self.window.present();
            if let Some(url) = url {
                self.add_tab(false);
                self.navigate(&url);
            }
        }
        self.poll_find();
        let tabs = self.tabs.borrow().clone();
        for tab in tabs {
            self.poll_split(&tab);
            let Some(view) = tab.web_view() else { continue };
            for event in view.page.state.take_events() {
                match event {
                    Event::Changed => {
                        tab.update_badge();
                        tab.blocked.set(
                            view.page
                                .state
                                .blocked
                                .load(std::sync::atomic::Ordering::Relaxed),
                        );
                        view.show_when_ready();
                        tab.ready.set(
                            view.page
                                .state
                                .ready
                                .load(std::sync::atomic::Ordering::Relaxed),
                        );
                        if tab.ready.get() && !view.is_loading() {
                            self.record_visit(&view, &tab);
                        }
                        self.refresh(&tab);
                    }
                    Event::SiteIconChanged => self.refresh_suggestion_icons(),
                    Event::Permission(request) => self.ask_permission(request),
                    Event::ContextMenu(menu) => self.show_context_menu(menu, &view.widget),
                    Event::Copy(text) => self.copy_text(&text),
                    Event::Search(text) => self.search_web(&text),
                    Event::Open(url) => {
                        self.add_tab(false);
                        self.navigate(&url);
                    }

                    Event::InsecureFallback(url) => self.insecure_fallback(&tab, false, &url),
                    Event::Notice(text) => self.import_message(&text, gtk::MessageType::Info),
                    Event::Password {
                        origin,
                        username,
                        password,
                    } => self.report(self.offer_login(&origin, &username, &password)),
                    Event::Shortcut { key, modifiers } => {
                        let control = modifiers & Flags::EVENTFLAG_CONTROL_DOWN.0 as u32 != 0;
                        let shift = modifiers & Flags::EVENTFLAG_SHIFT_DOWN.0 as u32 != 0;
                        match (control, key) {
                            (true, 0x41) if shift => self.search_tabs(),
                            (true, 0x30 | 0x60) => self.zoom(0.0),
                            (true, 0xbb | 0x6b) => self.zoom(0.1),
                            (true, 0xbd | 0x6d) => self.zoom(-0.1),
                            (true, 0x46) => self.open_find(),
                            (false, 0x72) => self.find_step(!shift),
                            (true, 0x4c) => self.focus_address(),
                            (true, 0x54) if shift => self.reopen_closed_tab(),
                            (true, 0x44) => self.report(self.toggle_bookmark()),
                            (true, 0x4f) => self.report(self.show_bookmarks()),
                            (false, 0x7b) => view.page.toggle_dev_tools(),
                            (true, 0x54) => {
                                self.add_tab(false);
                                self.focus_address();
                            }
                            (true, 0x57) => self.close_current(),
                            (true, 0x4e) => self.launch_window(shift),
                            (true, 0x48) => self.report(self.show_history()),
                            (true, 0x4a) => self.show_downloads(),
                            (true, 0x50) => self.print_page(),
                            (true, 0x2e) if shift => self.clear_data(),
                            (true, 0xbc) => self.open_settings(),
                            (true, 0x09) => {
                                let count = self.notebook.n_pages();
                                if let Some(page) =
                                    self.notebook.current_page().filter(|_| count > 0)
                                {
                                    self.notebook.set_current_page(Some(if shift {
                                        (page + count - 1) % count
                                    } else {
                                        (page + 1) % count
                                    }));
                                }
                            }
                            (true, 0x52) | (false, 0x74) => view.reload(),
                            (false, 0x7a) => self.toggle_fullscreen(),
                            (false, 0x25) => view.go_back(),
                            (false, 0x27) => view.go_forward(),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    fn refresh(&self, tab: &Rc<Tab>) {
        if let Some(view) = tab.web_view() {
            let title = view
                .title()
                .filter(|title| !title.is_empty())
                .map(|title| title.to_string())
                .or_else(|| {
                    view.uri()
                        .and_then(|uri| web_url(uri.as_str()))
                        .and_then(|url| url.host_str().map(str::to_owned))
                });
            if let Some(title) = title {
                tab.label.set_text(&title);
            }
        }
        if self
            .current()
            .is_some_and(|active| Rc::ptr_eq(&active, tab))
            && let Some(index) = self.notebook.current_page()
        {
            self.update(index as usize, false);
        }
    }

    fn update(&self, index: usize, force: bool) {
        let Some(tab) = self.tabs.borrow().get(index).cloned() else {
            return;
        };
        let view = tab.web_view();
        let view = view.as_deref();
        let options = &self.preferences.borrow().options;
        if !self.address.has_focus() || force {
            let uri = if tab.history {
                crate::history::PAGE_URL.into()
            } else if tab.settings {
                "lume://settings".into()
            } else if let Some(uri) = view.and_then(|view| view.uri()) {
                if !self.address.has_focus() && options.enabled(Switch::MinimalAddress) {
                    web_url(&uri)
                        .and_then(|url| url.host_str().map(str::to_owned))
                        .map(Into::into)
                        .unwrap_or(uri)
                } else {
                    uri
                }
            } else if let Some(saved) = tab.saved.borrow().as_ref() {
                saved.url.as_str().into()
            } else {
                tab.address_draft.borrow().as_str().into()
            };
            if self.address.text() != uri {
                self.updating_address.set(true);
                self.address.set_text(uri.as_str());
                self.updating_address.set(false);
            }
        }
        let progress = view
            .filter(|view| view.is_loading() && options.enabled(Switch::Progress))
            .map_or(0.0, |view| view.estimated_load_progress());
        self.address.set_progress_fraction(progress);
        self.update_star();
        let style = self.address.style_context();
        if progress > 0.0 {
            style.add_class("loading");
        } else {
            style.remove_class("loading");
        }
        self.back
            .set_sensitive(view.is_some_and(|view| view.can_go_back()));
        self.forward
            .set_sensitive(view.is_some_and(|view| view.can_go_forward()));
        self.reload.set_sensitive(view.is_some());
        self.shield.set_sensitive(view.is_some());
        self.shield.set_label(&if tab.protection.get() {
            format!("Blocked · {}", tab.blocked.get())
        } else {
            "Blocking off".into()
        });
        let title = tab.label.text();
        let window_title = if tab.settings || view.is_some() {
            if self.private {
                format!("{title} — Lume Private browsing")
            } else {
                format!("{title} — Lume")
            }
        } else {
            if self.private {
                "Lume — Private browsing".into()
            } else {
                "Lume".into()
            }
        };
        if let Some(workspace) = self.workspace.borrow().as_ref() {
            self.window
                .set_title(&format!("{window_title} — {workspace}"));
        } else {
            self.window.set_title(&window_title);
        }
    }

    fn toggle(&self) {
        if let Some(tab) = self.current()
            && let Some(view) = tab.web_view()
        {
            let enabled = !tab.protection.get();
            #[cfg(not(feature = "embedded-chromium"))]
            apply_blocking(&view, enabled, true, &tab);
            #[cfg(feature = "embedded-chromium")]
            {
                tab.protection.set(enabled);
                view.set_protection(enabled);
                if let Some(split) = tab.split.borrow().as_ref() {
                    split.set_protection(enabled);
                }
                self.refresh(&tab);
            }
        }
    }

    fn open_settings(self: &Rc<Self>) {
        let index = self
            .tabs
            .borrow()
            .iter()
            .position(|tab| tab.settings && !tab.history);
        if let Some(index) = index {
            self.notebook.set_current_page(Some(index as u32));
        } else {
            self.add_tab(true);
        }
    }

    fn home_page(self: &Rc<Self>, tab: &Tab) {
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 12);
        panel.set_valign(gtk::Align::Center);
        panel.set_halign(gtk::Align::Center);
        if let Ok(icon) = packaged_path("LUME_ICON", "../share/icons/hicolor/256x256/apps/lume.png")
            && let Ok(image) = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(icon, 64, 64, true)
        {
            panel.add(&gtk::Image::from_pixbuf(Some(&image)));
        }
        let title = gtk::Label::new(Some("Lume"));
        title.style_context().add_class("brand-title");
        panel.add(&title);
        let search = control("Search the web", "Go to the address bar");
        let this = Rc::downgrade(self);
        search.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.focus_address();
            }
        });
        panel.add(&search);
        let appearance = self.preferences.borrow().options.new_tab.clone();
        let shortcuts = self.shortcuts.borrow();
        let popular = if appearance.most_visited && shortcuts.visible && !self.private {
            Shortcuts::most_visited(&self.recent_store)
        } else {
            Vec::new()
        };
        let entries = if appearance.most_visited {
            &popular
        } else {
            &shortcuts.entries
        };
        if shortcuts.visible && !self.private {
            for entry in entries {
                let button = control(&entry.name, entry.url.as_str());
                let this = Rc::downgrade(self);
                let url = entry.url.clone();
                button.connect_clicked(move |_| {
                    if let Some(this) = this.upgrade() {
                        this.navigate(url.as_str());
                    }
                });
                if !appearance.most_visited {
                    let context = Rc::downgrade(self);
                    let url = entry.url.clone();
                    button.connect_button_press_event(move |_, event| {
                        if event.button() == 3
                            && let Some(this) = context.upgrade()
                        {
                            this.report(this.remove_shortcut(url.as_str()));
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    });
                }
                panel.add(&button);
            }
            if !appearance.most_visited && entries.len() < Shortcuts::LIMIT {
                let add = gtk::Button::with_label("Add shortcut");
                let this = Rc::downgrade(self);
                add.connect_clicked(move |_| {
                    if let Some(this) = this.upgrade() {
                        this.report(this.edit_shortcut(None));
                    }
                });
                panel.add(&add);
            }
        }
        drop(shortcuts);
        customize_view::mount(self, tab, &panel, &title, &appearance);
    }

    fn settings_page(self: &Rc<Self>, tab: &Tab) {
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 16);
        panel.style_context().add_class("settings");
        let title = gtk::Label::new(Some("Settings"));
        title.style_context().add_class("settings-title");
        title.set_halign(gtk::Align::Start);
        panel.add(&title);
        let engine = gtk::ComboBoxText::new();
        for option in SearchEngine::ALL {
            engine.append_text(option.name());
        }
        let selected = SearchEngine::ALL
            .iter()
            .position(|engine| *engine == self.search.borrow().engine)
            .unwrap_or(0);
        engine.set_active(Some(selected as u32));
        let this = Rc::downgrade(self);
        engine.connect_changed(move |engine| {
            if let (Some(this), Some(option)) = (this.upgrade(), engine.active())
                && let Err(error) = this
                    .search
                    .borrow_mut()
                    .set(SearchEngine::ALL[option as usize])
            {
                show_error(&error.to_string());
            }
        });
        panel.add(&setting("Search engine", &engine));
        let layouts = gtk::ComboBoxText::new();
        for layout in BrowserLayout::ALL {
            layouts.append_text(layout.name());
        }
        layouts.set_active(Some(self.preferences.borrow().options.layout as u32));
        let this = Rc::downgrade(self);
        layouts.connect_changed(move |layout| {
            if let (Some(this), Some(index)) = (this.upgrade(), layout.active())
                && let Some(layout) = BrowserLayout::ALL.get(index as usize)
            {
                let mut next = this.preferences.borrow().options.clone();
                next.layout = *layout;
                this.report(this.save_options(next));
            }
        });
        let appearance = gtk::Box::new(gtk::Orientation::Vertical, 16);
        appearance.add(&setting("Layout", &layouts));
        for (text, option) in [
            ("Center the address bar", Switch::CenterAddress),
            (
                "Show only the domain when the address bar is inactive",
                Switch::MinimalAddress,
            ),
            ("Show loading progress in the address bar", Switch::Progress),
            ("Use rounded corners around web pages", Switch::RoundedFrame),
            ("Show shortcuts on the new tab page", Switch::Shortcuts),
            ("Show bookmarks bar", Switch::BookmarksBar),
            ("Use Brave ad blocking in new tabs", Switch::Blocking),
            #[cfg(not(feature = "embedded-chromium"))]
            (
                "Reduce memory use by limiting the WebKit page cache",
                Switch::SaveMemory,
            ),
        ] {
            if self.private && matches!(option, Switch::Shortcuts | Switch::BookmarksBar) {
                continue;
            }
            let control = gtk::Switch::new();
            control.set_active(if matches!(option, Switch::Shortcuts) {
                self.shortcuts.borrow().visible
            } else {
                self.preferences.borrow().options.enabled(option)
            });
            let this = Rc::downgrade(self);
            control.connect_state_set(move |_, enabled| {
                let Some(this) = this.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let result = if matches!(option, Switch::Shortcuts) {
                    let entries = this.shortcuts.borrow().entries.clone();
                    this.save_shortcuts(enabled, entries)
                } else {
                    let mut next = this.preferences.borrow().options.clone();
                    if enabled == next.enabled(option) {
                        return glib::Propagation::Proceed;
                    }
                    next.toggle(option);
                    this.save_options(next)
                };
                match result {
                    Ok(()) => glib::Propagation::Proceed,
                    Err(error) => {
                        this.import_message(&format!("{error:#}"), gtk::MessageType::Error);
                        glib::Propagation::Stop
                    }
                }
            });
            let row = setting(text, &control);
            if matches!(option, Switch::Blocking) {
                panel.add(&row);
            } else {
                appearance.add(&row);
            }
        }
        let reset = gtk::Button::with_label("Reset");
        let this = Rc::downgrade(self);
        reset.connect_clicked(move |_| {
            if let Some(this) = this.upgrade()
                && this.confirm("Restore the default appearance and search engine?")
            {
                this.report(this.reset_settings());
            }
        });
        appearance.add(&setting("Restore default settings", &reset));
        #[cfg(feature = "embedded-chromium")]
        if !self.private {
            let manage = gtk::Button::with_label("Manage…");
            let this = Rc::downgrade(self);
            manage.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.show_site_permissions();
                }
            });
            panel.add(&setting(
                "Site permissions: camera, microphone, location, and notifications",
                &manage,
            ));
        }
        if !self.private {
            let import = control("Open", IMPORT_DETAIL);
            let this = Rc::downgrade(self);
            import.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    match this.import_browser_data() {
                        Ok(Some(message)) => {
                            let selected = SearchEngine::ALL
                                .iter()
                                .position(|option| *option == this.search.borrow().engine);
                            engine.set_active(selected.map(|index| index as u32));
                            this.import_message(&message, gtk::MessageType::Info);
                        }
                        Ok(None) => {}
                        Err(error) => {
                            this.import_message(&format!("{error:#}"), gtk::MessageType::Error)
                        }
                    }
                }
            });
            let manage = gtk::Button::with_label("Manage…");
            let this = Rc::downgrade(self);
            manage.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.report(this.show_bookmarks());
                }
            });
            panel.add(&setting("Bookmarks", &manage));
            panel.add(&setting("Import browser data", &import));
            for (label, bookmarks) in [("Imported bookmarks", true), ("Imported history", false)] {
                let view = gtk::Button::with_label("Open");
                let this = Rc::downgrade(self);
                view.connect_clicked(move |_| {
                    if let Some(this) = this.upgrade()
                        && let Err(error) = this.show_imported(bookmarks)
                    {
                        this.import_message(&format!("{error:#}"), gtk::MessageType::Error);
                    }
                });
                panel.add(&setting(label, &view));
            }
        }
        #[cfg(feature = "embedded-chromium")]
        if !self.private {
            self.extra_settings(&panel);
        }
        panel.add(&appearance);
        scroll.add(&panel);
        tab.page.pack_start(&scroll, true, true, 0);
    }

    fn import_message(&self, message: &str, kind: gtk::MessageType) {
        let dialog = gtk::MessageDialog::new(
            Some(&self.window),
            gtk::DialogFlags::MODAL,
            kind,
            gtk::ButtonsType::Close,
            message,
        );
        dialog.run();
        dialog.close();
    }

    fn report(&self, result: Result<()>) {
        if let Err(error) = result {
            self.import_message(&format!("{error:#}"), gtk::MessageType::Error);
        }
    }

    fn confirm(&self, message: &str) -> bool {
        let dialog = gtk::MessageDialog::new(
            Some(&self.window),
            gtk::DialogFlags::MODAL,
            gtk::MessageType::Question,
            gtk::ButtonsType::OkCancel,
            message,
        );
        dialog.set_default_response(gtk::ResponseType::Cancel);
        let accepted = dialog.run() == gtk::ResponseType::Ok;
        dialog.close();
        accepted
    }

    fn launch_window(&self, private: bool) {
        #[cfg(feature = "embedded-chromium")]
        if !private
            && !self.private
            && let Some(browser) = self.new_chromium_window()
        {
            browser.focus_address();
            return;
        }
        let result = (|| {
            let executable = std::env::var_os("APPIMAGE")
                .map(PathBuf::from)
                .map_or_else(std::env::current_exe, Ok)?;
            let mut command = std::process::Command::new(executable);
            if private || self.private {
                command.arg("--private");
            }
            if std::env::var_os("APPIMAGE").is_some()
                && std::env::var_os("APPIMAGE_EXTRACT_AND_RUN").is_some()
            {
                command.env("APPIMAGE_EXTRACT_AND_RUN", "1");
            }
            let mut child = command
                .spawn()
                .context("Could not open a new Lume window")?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        })();
        self.report(result);
    }

    #[cfg(feature = "embedded-chromium")]
    fn new_chromium_window(&self) -> Option<Rc<Self>> {
        let application = self.window.application()?;
        let browser = Browser::new(&application, &self.data, self.private);
        browser.add_tab(false);
        browser.window.show_all();
        let owner = RefCell::new(Some(Rc::clone(&browser)));
        browser.window.connect_destroy(move |_| {
            owner.borrow_mut().take();
        });
        Some(browser)
    }

    fn show_downloads(self: &Rc<Self>) {
        #[cfg(feature = "embedded-chromium")]
        self.show_downloads_panel();
        #[cfg(not(feature = "embedded-chromium"))]
        self.report(self.open_downloads());
    }

    fn open_downloads(&self) -> Result<()> {
        let directory = downloads_directory();
        std::fs::create_dir_all(&directory)?;
        let uri = gio::File::for_path(directory).uri();
        gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)?;
        Ok(())
    }

    #[cfg(not(feature = "embedded-chromium"))]
    fn choose_download(&self, download: &Download, suggested: &str) {
        let dialog = gtk::FileChooserDialog::new(
            Some("Save download"),
            Some(&self.window),
            gtk::FileChooserAction::Save,
        );
        dialog.set_modal(true);
        dialog.set_do_overwrite_confirmation(true);
        dialog.add_buttons(&[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Save", gtk::ResponseType::Accept),
        ]);
        let directory = downloads_directory();
        if std::fs::create_dir_all(&directory).is_ok() {
            dialog.set_current_folder(directory);
        }
        let name = Path::new(suggested)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("download");
        dialog.set_current_name(name);
        let path = (dialog.run() == gtk::ResponseType::Accept)
            .then(|| dialog.filename())
            .flatten();
        dialog.close();
        if let Some(path) = path {
            download.set_allow_overwrite(true);
            download.set_destination(&gio::File::for_path(path).uri());
        } else {
            download.cancel();
        }
    }

    fn print_page(&self) {
        if let Some(tab) = self.current()
            && let Some(view) = tab.web_view()
        {
            #[cfg(not(feature = "embedded-chromium"))]
            PrintOperation::new(view.as_ref()).run_dialog(Some(&self.window));
            #[cfg(feature = "embedded-chromium")]
            view.print();
        }
    }

    fn toggle_fullscreen(&self) {
        if self
            .window
            .window()
            .is_some_and(|window| window.state().contains(gdk::WindowState::FULLSCREEN))
        {
            self.window.unfullscreen();
        } else {
            self.window.fullscreen();
        }
    }

    fn zoom(&self, step: f64) {
        if let Some(tab) = self.current()
            && let Some(view) = tab.web_view()
        {
            view.set_zoom_level(if step == 0.0 {
                1.0
            } else {
                (view.zoom_level() + step).clamp(0.25, 5.0)
            });
        }
    }

    fn clear_data(self: &Rc<Self>) {
        if !self.confirm("Clear browsing history, cookies, site data, and cache?") {
            return;
        }
        #[cfg(feature = "embedded-chromium")]
        crate::site_icons::clear();
        self.history.borrow_mut().clear();
        for tab in self.tabs.borrow().iter() {
            tab.last_visit.borrow_mut().clear();
        }
        if !self.private {
            self.report(self.recent_store.clear_history().map(|_| ()));
            self.report(self.import_store.clear_history().map(|_| ()));
        }
        self.dismiss_suggestions();
        self.rebuild_homes();
        self.refresh_history_tab();
        #[cfg(not(feature = "embedded-chromium"))]
        if let Some(manager) = self.context.website_data_manager() {
            manager.clear(
                WebsiteDataTypes::all(),
                glib::TimeSpan::from_seconds(0),
                gio::Cancellable::NONE,
                |result| {
                    if let Err(error) = result {
                        show_error(&error.to_string());
                    }
                },
            );
        }
        #[cfg(feature = "embedded-chromium")]
        crate::chromium_linux::clear_browsing_data();
    }

    fn record_visit(&self, view: &WebView, tab: &Tab) {
        if self.private {
            return;
        }
        let Some(url) = view.uri().and_then(|uri| web_url(&uri)) else {
            return;
        };
        let url = url.to_string();
        if *tab.last_visit.borrow() == url {
            return;
        }
        tab.last_visit.replace(url.clone());
        let name = view
            .title()
            .map(|title| title.to_string())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| url.clone());
        let _ = self.recent_store.record_visit(&url, &name);
        let mut history = self.history.borrow_mut();
        if history.len() == 40 {
            history.remove(0);
        }
        history.push(import_data::Entry {
            name,
            url,
            folder: String::new(),
            last_visit: 0,
            visit_count: 0,
        });
    }

    fn show_history(self: &Rc<Self>) -> Result<()> {
        self.open_history();
        Ok(())
    }

    fn save_options(&self, next: Options) -> Result<()> {
        self.preferences.borrow_mut().save(next)?;
        self.apply_appearance();
        #[cfg(feature = "embedded-chromium")]
        self.apply_engine_options();
        Ok(())
    }

    fn apply_appearance(&self) {
        let options = self.preferences.borrow().options.clone();
        #[cfg(not(feature = "embedded-chromium"))]
        self.context
            .set_cache_model(if options.enabled(Switch::SaveMemory) {
                CacheModel::DocumentViewer
            } else {
                CacheModel::WebBrowser
            });
        let centered = options.enabled(Switch::CenterAddress);
        if centered != self.toolbar.center_widget().is_some() {
            if centered {
                self.toolbar.remove(&self.address);
                self.address.set_width_chars(22);
                self.toolbar.set_center_widget(Some(&self.address));
            } else {
                self.toolbar.set_center_widget(gtk::Widget::NONE);
                self.address.set_width_chars(0);
                self.toolbar.pack_start(&self.address, true, true, 0);
                self.toolbar.reorder_child(&self.address, 3);
            }
        }
        for tab in self.tabs.borrow().iter() {
            let margin = if options.enabled(Switch::RoundedFrame) {
                8
            } else {
                0
            };
            tab.frame.set_margin_start(margin);
            tab.frame.set_margin_end(margin);
            tab.frame.set_margin_bottom(margin);
            tab.outline.queue_draw();
        }
        self.show_bookmarks_bar();
        self.layout_toolbar(self.window.allocated_width());
        if let Some(index) = self.notebook.current_page() {
            self.update(index as usize, false);
        }
    }

    fn layout_toolbar(&self, width: i32) {
        let layout = self.preferences.borrow().options.layout;
        let compact = width >= 700
            && (layout == BrowserLayout::Compact
                || (layout == BrowserLayout::Dynamic && self.tabs.borrow().len() == 1));
        let position = if layout == BrowserLayout::Vertical {
            gtk::PositionType::Left
        } else {
            gtk::PositionType::Top
        };
        if self.notebook.tab_pos() != position {
            self.notebook.set_tab_pos(position);
        }
        let in_header = self
            .toolbar
            .parent()
            .is_some_and(|parent| parent == self.header_actions);
        if compact != in_header {
            if compact {
                self.root.remove(&self.toolbar);
                self.header_actions.pack_end(&self.toolbar, false, false, 0);
            } else {
                self.header_actions.remove(&self.toolbar);
                self.root.pack_start(&self.toolbar, false, false, 0);
                self.root.reorder_child(&self.toolbar, 0);
            }
        }
        self.toolbar.set_width_request(if compact {
            width.saturating_sub((width / 4).clamp(170, 300) + 52)
        } else {
            -1
        });
    }

    fn reset_settings(self: &Rc<Self>) -> Result<()> {
        self.search.borrow_mut().set(SearchEngine::default())?;
        self.save_options(Options::default())?;
        if let Some(tab) = self.current().filter(|tab| tab.settings && !tab.history) {
            for child in tab.page.children() {
                tab.page.remove(&child);
            }
            self.settings_page(&tab);
            tab.page.show_all();
        }
        Ok(())
    }

    fn save_shortcuts(self: &Rc<Self>, visible: bool, entries: Vec<Shortcut>) -> Result<()> {
        self.shortcuts.borrow_mut().update(visible, entries)?;
        self.rebuild_homes();
        Ok(())
    }

    fn rebuild_home(self: &Rc<Self>, tab: &Tab) {
        if !tab.settings && tab.view.borrow().is_none() && tab.saved.borrow().is_none() {
            for child in tab.page.children() {
                tab.page.remove(&child);
            }
            self.home_page(tab);
            tab.page.show_all();
        }
    }

    fn rebuild_homes(self: &Rc<Self>) {
        for tab in self.tabs.borrow().iter() {
            self.rebuild_home(tab);
        }
    }

    fn edit_shortcut(self: &Rc<Self>, initial: Option<Shortcut>) -> Result<()> {
        let dialog = gtk::Dialog::with_buttons(
            Some("Add shortcut"),
            Some(&self.window),
            gtk::DialogFlags::MODAL,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Save", gtk::ResponseType::Accept),
            ],
        );
        let name = gtk::Entry::new();
        let address = gtk::Entry::new();
        address.set_placeholder_text(Some("https://example.org"));
        if let Some(initial) = initial {
            name.set_text(&initial.name);
            address.set_text(initial.url.as_str());
        }
        dialog.content_area().add(&setting("Name", &name));
        dialog.content_area().add(&setting("Address", &address));
        dialog.show_all();
        let accepted = dialog.run() == gtk::ResponseType::Accept;
        let title = name.text().trim().to_owned();
        let url = web_url(address.text().trim());
        dialog.close();
        if !accepted {
            return Ok(());
        }
        let url = url.context("Enter a valid HTTP or HTTPS address")?;
        let shortcuts = self.shortcuts.borrow();
        let visible = shortcuts.visible;
        let mut entries = shortcuts.entries.clone();
        drop(shortcuts);
        let name = if title.is_empty() {
            url.host_str().unwrap_or("").to_owned()
        } else {
            title
        };
        if let Some(entry) = entries.iter_mut().find(|entry| entry.url == url) {
            entry.name = name;
        } else {
            ensure!(
                entries.len() < Shortcuts::LIMIT,
                "Remove an existing shortcut before adding another"
            );
            entries.push(Shortcut { name, url });
        }
        self.save_shortcuts(visible, entries)
    }

    fn remove_shortcut(self: &Rc<Self>, url: &str) -> Result<()> {
        if !self.confirm("Remove this shortcut?") {
            return Ok(());
        }
        let (visible, entries) = {
            let shortcuts = self.shortcuts.borrow();
            (
                shortcuts.visible,
                shortcuts
                    .entries
                    .iter()
                    .filter(|entry| entry.url.as_str() != url)
                    .cloned()
                    .collect(),
            )
        };
        self.save_shortcuts(visible, entries)
    }

    fn import_browser_data(&self) -> Result<Option<String>> {
        let sources = Rc::new(import_data::sources());
        let dialog = gtk::Dialog::with_buttons(
            Some("Import browser data"),
            Some(&self.window),
            gtk::DialogFlags::MODAL,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Import", gtk::ResponseType::Accept),
            ],
        );
        dialog.style_context().add_class("lume");
        dialog.style_context().add_class("import-dialog");
        dialog.set_default_size(445, -1);
        dialog.set_default_response(gtk::ResponseType::Accept);
        if let Some(button) = dialog.widget_for_response(gtk::ResponseType::Accept) {
            button.style_context().add_class("import-submit");
        }
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 12);
        panel.set_border_width(20);
        let picker = gtk::ComboBoxText::new();
        for source in sources.iter() {
            picker.append_text(&source.label);
        }
        panel.add(&setting("Import from", &picker));
        let label = gtk::Label::new(Some("Select items to import"));
        label.set_halign(gtk::Align::Start);
        panel.add(&label);
        let choices = Item::ALL.map(|item| {
            let check = gtk::CheckButton::with_label(item.label());
            check.set_active(true);
            panel.add(&check);
            check
        });
        let weak_dialog = dialog.downgrade();
        let weak_checks = choices.each_ref().map(|check| check.downgrade());
        let options = Rc::clone(&sources);
        let update = move |picker: &gtk::ComboBoxText| {
            if let (Some(dialog), Some(index)) = (weak_dialog.upgrade(), picker.active()) {
                let kind = options[index as usize].kind;
                let mut can_import = false;
                for (item, check) in Item::ALL.into_iter().zip(&weak_checks) {
                    if let Some(check) = check.upgrade() {
                        let available = kind.supports(item);
                        can_import |= available && check.is_active();
                        check.set_sensitive(available);
                    }
                }
                dialog.set_response_sensitive(gtk::ResponseType::Accept, can_import);
            }
        };
        picker.connect_changed(update.clone());
        for check in &choices {
            let picker = picker.downgrade();
            let update = update.clone();
            check.connect_toggled(move |_| {
                if let Some(picker) = picker.upgrade() {
                    update(&picker);
                }
            });
        }
        picker.set_active(Some(0));
        dialog.content_area().add(&panel);
        dialog.show_all();
        let response = dialog.run();
        let index = picker.active().map(|index| index as usize);
        let mut selection = Selection::default();
        for (item, check) in Item::ALL.into_iter().zip(&choices) {
            selection.set(item, check.is_sensitive() && check.is_active());
        }
        dialog.close();
        let Some(source) = index.and_then(|index| sources.get(index)) else {
            return Ok(None);
        };
        if response != gtk::ResponseType::Accept || !selection.any(source.kind) {
            return Ok(None);
        }
        let path = source
            .path
            .clone()
            .or_else(|| self.choose_import_path(source.kind));
        let Some(path) = path else { return Ok(None) };
        let (_, message) = if source.kind == SourceKind::Html {
            self.import_store.import_html(&path)?
        } else {
            self.import_store
                .import(&path, &mut self.search.borrow_mut(), selection)?
        };
        Ok(Some(message))
    }

    fn choose_import_path(&self, kind: SourceKind) -> Option<PathBuf> {
        let html = kind == SourceKind::Html;
        let action = if html {
            gtk::FileChooserAction::Open
        } else {
            gtk::FileChooserAction::SelectFolder
        };
        let dialog =
            gtk::FileChooserDialog::new(Some("Import browser data"), Some(&self.window), action);
        dialog.add_buttons(&[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Import", gtk::ResponseType::Accept),
        ]);
        dialog.set_modal(true);
        dialog.set_show_hidden(true);
        if html {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Bookmarks HTML files"));
            filter.add_mime_type("text/html");
            filter.add_pattern("*.html");
            filter.add_pattern("*.htm");
            dialog.add_filter(filter);
        } else {
            let hint = gtk::Label::new(Some(PICK_PROFILE));
            hint.set_line_wrap(true);
            hint.set_max_width_chars(90);
            hint.show();
            dialog.set_extra_widget(&hint);
        }
        let path = (dialog.run() == gtk::ResponseType::Accept)
            .then(|| dialog.filename())
            .flatten();
        dialog.close();
        path
    }

    fn show_imported(self: &Rc<Self>, bookmarks: bool) -> Result<()> {
        let saved = self.import_store.load()?;
        let (title, entries) = if bookmarks {
            ("Imported bookmarks", saved.bookmarks)
        } else {
            ("Imported history", saved.history)
        };
        self.show_entries(title, entries, !bookmarks)
    }

    fn show_entries(
        self: &Rc<Self>,
        title: &str,
        entries: Vec<import_data::Entry>,
        clear_imported: bool,
    ) -> Result<()> {
        if entries.is_empty() {
            self.import_message("No entries.", gtk::MessageType::Info);
            return Ok(());
        }
        let dialog = gtk::Dialog::with_buttons(
            Some(title),
            Some(&self.window),
            gtk::DialogFlags::MODAL,
            &[("Close", gtk::ResponseType::Close)],
        );
        if clear_imported {
            dialog.add_button("Clear history…", gtk::ResponseType::Other(1));
        }
        dialog.set_default_size(710, 440);
        let model = gtk::ListStore::new(&[String::static_type(); 3]);
        for entry in entries {
            model.insert_with_values(
                None,
                &[(0, &entry.name), (1, &entry.description()), (2, &entry.url)],
            );
        }
        let list = gtk::TreeView::with_model(&model);
        list.set_search_column(0);
        for (index, label) in ["Title", "Address"].into_iter().enumerate() {
            let column = gtk::TreeViewColumn::new();
            column.set_title(label);
            column.set_resizable(true);
            let cell = gtk::CellRendererText::new();
            cell.set_ellipsize(gtk::pango::EllipsizeMode::End);
            column.set_min_width(180);
            TreeViewColumnExt::pack_start(&column, &cell, true);
            TreeViewColumnExt::add_attribute(&column, &cell, "text", index as i32);
            list.append_column(&column);
        }
        let weak_dialog = dialog.downgrade();
        list.connect_row_activated(move |_, _, _| {
            if let Some(dialog) = weak_dialog.upgrade() {
                dialog.response(gtk::ResponseType::Accept);
            }
        });
        dialog.add_button("Open", gtk::ResponseType::Accept);
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.add(&list);
        dialog.content_area().pack_start(&scroll, true, true, 0);
        dialog.show_all();
        let response = dialog.run();
        let selected = list.selection().selected().and_then(|(model, row)| {
            let url = model.value(&row, 2).get::<String>().ok()?;
            web_url(&url)
        });
        dialog.close();
        if response == gtk::ResponseType::Accept
            && let Some(url) = selected
        {
            self.navigate(url.as_str());
        } else if response == gtk::ResponseType::Other(1) {
            let confirm = gtk::MessageDialog::new(
                Some(&self.window),
                gtk::DialogFlags::MODAL,
                gtk::MessageType::Question,
                gtk::ButtonsType::OkCancel,
                "Clear imported history?",
            );
            let clear = confirm.run() == gtk::ResponseType::Ok;
            confirm.close();
            if clear {
                self.import_store.clear_history()?;
            }
        }
        Ok(())
    }
}

fn downloads_directory() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Downloads)
        .unwrap_or_else(|| glib::home_dir().join("Downloads"))
}

#[cfg(not(feature = "embedded-chromium"))]
fn apply_cosmetic_filter(view: &WebView) {
    let Some(url) = view.uri().filter(|uri| web_url(uri).is_some()) else {
        return;
    };
    let target = view.downgrade();
    let message = UserMessage::new("lume:cosmetic", None);
    view.send_message_to_page(&message, gio::Cancellable::NONE, move |reply| {
        let Some(view) = target.upgrade() else { return };
        let Some(css) = reply.ok().and_then(|message| message.parameters())
            .and_then(|value| value.get::<String>()).filter(|css| !css.is_empty()) else { return };
        if view.uri().as_ref() != Some(&url) { return; }
        let css = serde_json::Value::String(css);
        let url = serde_json::Value::String(url.to_string());
        let script = format!("if (location.href === {url}) {{ const style = document.createElement('style'); style.textContent = {css}; document.head?.append(style); }}");
        view.evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    });
}

#[cfg(not(feature = "embedded-chromium"))]
fn reveal_view(view: &WebView, tab: &Tab) {
    if !tab.ready.replace(true) {
        view.set_opacity(1.0);
    }
}

fn draw_page_outline(dc: &cairo::Context, width: f64, height: f64) {
    use std::f64::consts::FRAC_PI_2;
    let radius = 14.0_f64.min(width / 2.0).min(height / 2.0);
    if radius < 1.0 {
        return;
    }
    let _ = dc.save();
    dc.rectangle(0.0, 0.0, width, height);
    dc.new_sub_path();
    for (x, y, angle) in [
        (width - radius, radius, -1.0),
        (width - radius, height - radius, 0.0),
        (radius, height - radius, 1.0),
        (radius, radius, 2.0),
    ] {
        dc.arc(x, y, radius, angle * FRAC_PI_2, (angle + 1.0) * FRAC_PI_2);
    }
    dc.close_path();
    dc.set_fill_rule(cairo::FillRule::EvenOdd);
    dc.set_source_rgb(30.0 / 255.0, 32.0 / 255.0, 32.0 / 255.0);
    let _ = dc.fill();
    let _ = dc.restore();
}

#[cfg(not(feature = "embedded-chromium"))]
fn apply_blocking(view: &WebView, enabled: bool, reload: bool, tab: &Rc<Tab>) {
    let message = UserMessage::new("lume:set-blocking", Some(&enabled.to_variant()));
    let weak_view = view.downgrade();
    let weak_tab = Rc::downgrade(tab);
    view.send_message_to_page(&message, gio::Cancellable::NONE, move |result| {
        if result.is_ok()
            && let (Some(tab), Some(view)) = (weak_tab.upgrade(), weak_view.upgrade())
        {
            tab.protection.set(enabled);
            if reload {
                view.reload();
            }
        }
    });
}

fn control(label: &str, hint: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(label)
        .tooltip_text(hint)
        .build()
}

fn icon_control(icon: Glyph, fallback: &str, hint: &str) -> gtk::Button {
    gtk::Button::builder()
        .image(&icon_image(icon, fallback))
        .always_show_image(true)
        .tooltip_text(hint)
        .build()
}

fn icon_image(icon: Glyph, fallback: &str) -> gtk::Image {
    let image = gtk::Image::from_icon_name(Some(fallback), gtk::IconSize::Button);
    let size = match icon {
        Glyph::Back | Glyph::Forward | Glyph::Reload | Glyph::Menu => 16,
        _ => 18,
    };
    image.set_pixel_size(size);
    let paths: Vec<_> = icon
        .paths()
        .iter()
        .filter_map(|path| BezPath::from_svg(path).ok())
        .collect();
    let update = move |image: &gtk::Image| {
        if let Ok(surface) = icon_surface(&paths, size, image.scale_factor().max(1)) {
            image.set_from_surface(Some(&surface));
        }
    };
    update(&image);
    image.connect_scale_factor_notify(update);
    image
}

fn icon_surface(
    paths: &[BezPath],
    size: i32,
    scale: i32,
) -> Result<cairo::ImageSurface, cairo::Error> {
    styled_icon_surface(paths, size, scale, (0.91, 0.92, 0.92), false)
}

fn styled_icon_surface(
    paths: &[BezPath],
    size: i32,
    scale: i32,
    (red, green, blue): (f64, f64, f64),
    filled: bool,
) -> Result<cairo::ImageSurface, cairo::Error> {
    let pixels = size * scale;
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, pixels, pixels)?;
    surface.set_device_scale(f64::from(scale), f64::from(scale));
    let context = cairo::Context::new(&surface)?;
    let units = f64::from(size) / 24.0;
    context.scale(units, units);
    context.set_source_rgb(red, green, blue);
    context.set_line_width(1.9);
    context.set_line_cap(cairo::LineCap::Round);
    context.set_line_join(cairo::LineJoin::Round);
    for path in paths {
        let mut previous = Point::ZERO;
        let mut first = Point::ZERO;
        for &element in path.elements() {
            previous = match element {
                PathEl::MoveTo(to) => {
                    context.move_to(to.x, to.y);
                    first = to;
                    to
                }
                PathEl::LineTo(to) => {
                    context.line_to(to.x, to.y);
                    to
                }
                PathEl::QuadTo(control, to) => {
                    let a = previous.lerp(control, 2.0 / 3.0);
                    let b = to.lerp(control, 2.0 / 3.0);
                    context.curve_to(a.x, a.y, b.x, b.y, to.x, to.y);
                    to
                }
                PathEl::CurveTo(a, b, to) => {
                    context.curve_to(a.x, a.y, b.x, b.y, to.x, to.y);
                    to
                }
                PathEl::ClosePath => {
                    context.close_path();
                    first
                }
            };
        }
    }
    if filled {
        context.fill_preserve()?;
    }
    context.stroke()?;
    Ok(surface)
}

const CLOSED_TAB_LIMIT: usize = 25;

fn setting(title: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.style_context().add_class("setting");
    let label = gtk::Label::new(Some(title));
    label.set_line_wrap(true);
    label.set_xalign(0.0);
    row.pack_start(&label, true, true, 0);
    row.pack_end(control, false, false, 0);
    row
}
