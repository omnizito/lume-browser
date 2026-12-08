use std::{
    cell::{Cell, OnceCell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
};

use anyhow::{Context, Result, ensure};
use gtk::{
    cairo, gdk, gio,
    glib::{self, variant::ToVariant},
    prelude::*,
};
use kurbo::{BezPath, PathEl, Point};
use webkit2gtk::{
    CookieManagerExt, CookiePersistentStorage, LoadEvent, NavigationPolicyDecision,
    NavigationPolicyDecisionExt, PolicyDecisionExt, PolicyDecisionType, URIRequestExt, UserMessage,
    UserMessageExt, WebContext, WebContextExt, WebView, WebViewExt, WebsiteDataManager,
};

use crate::{
    address::{interpret_address, web_url},
    icon_paths::Glyph,
    preferences::{Preferences, Switch},
    search::{SearchEngine, SearchPreference},
    shortcuts::Shortcuts,
};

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
        println!("Lume {} (Linux, WebKitGTK)", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let extension = packaged_path("LUME_WEB_EXTENSIONS", "../lib/lume/web-extensions")?;
    ensure!(
        extension.join("liblume_web_extension.so").is_file(),
        "Could not find the blocking extension in {}",
        extension.display()
    );
    let data = data_path("XDG_DATA_HOME");
    let cache = data_path("XDG_CACHE_HOME");
    std::fs::create_dir_all(data.join("profile"))?;
    std::fs::create_dir_all(&cache)?;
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
        let browser = Browser::new(app, &data, &cache, &extension);
        browser.add_tab(false);
        browser.window.show_all();
        if let Some(url) = &startup {
            browser.navigate(url.as_str());
        } else {
            browser.focus_address();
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
    page: gtk::Box,
    label: gtk::Label,
    view: OnceCell<WebView>,
    settings: bool,
    protection: Cell<bool>,
    blocked: Cell<u32>,
}

struct Browser {
    window: gtk::ApplicationWindow,
    notebook: gtk::Notebook,
    address: gtk::Entry,
    back: gtk::Button,
    forward: gtk::Button,
    reload: gtk::Button,
    shield: gtk::Button,
    context: WebContext,
    tabs: RefCell<Vec<Rc<Tab>>>,
    search: RefCell<SearchPreference>,
    preferences: RefCell<Preferences>,
    shortcuts: Shortcuts,
}

impl Browser {
    fn new(app: &gtk::Application, data: &Path, cache: &Path, extension: &Path) -> Rc<Self> {
        let profile = data.join("profile");
        let manager = WebsiteDataManager::builder()
            .base_data_directory(profile.to_string_lossy())
            .base_cache_directory(cache.to_string_lossy())
            .build();
        let context = WebContext::with_website_data_manager(&manager);
        if let Some(cookies) = context.cookie_manager() {
            cookies.set_persistent_storage(
                &profile.join("cookies.sqlite").to_string_lossy(),
                CookiePersistentStorage::Sqlite,
            );
        }
        let extension = extension.to_path_buf();
        context.connect_initialize_web_extensions(move |context| {
            context.set_web_extensions_directory(&extension.to_string_lossy())
        });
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
        address.style_context().add_class("address");
        address.set_placeholder_text(Some("Search or enter an address"));
        let shield = control("Protection", "Toggle ad blocking for this tab");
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
        toolbar.pack_start(&shield, false, false, 0);
        toolbar.pack_start(&menu, false, false, 0);
        let notebook = gtk::Notebook::new();
        notebook.style_context().add_class("tabs");
        notebook.set_scrollable(true);
        let plus = icon_control(Glyph::Plus, "list-add-symbolic", "New tab");
        notebook.set_action_widget(&plus, gtk::PackType::End);
        root.pack_start(&toolbar, false, false, 0);
        root.pack_start(&notebook, true, true, 0);
        window.add(&root);
        let browser = Rc::new(Self {
            window,
            notebook,
            address,
            back,
            forward,
            reload,
            shield,
            context,
            tabs: RefCell::new(Vec::new()),
            search: RefCell::new(SearchPreference::load(data)),
            preferences: RefCell::new(Preferences::load(data)),
            shortcuts: Shortcuts::load(data),
        });

        let popover = gtk::Popover::new(Some(&menu));
        let actions = gtk::Box::new(gtk::Orientation::Vertical, 3);
        for (text, action) in [("New tab", 0), ("Settings", 1), ("Close tab", 2)] {
            let button = gtk::Button::with_label(text);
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
                    1 => this.open_settings(),
                    _ => this.close_current(),
                }
            });
        }
        popover.add(&actions);
        actions.show_all();
        menu.set_popover(Some(&popover));
        browser.connect_controls(&plus);
        browser
    }

    fn connect_controls(self: &Rc<Self>, plus: &gtk::Button) {
        let this = Rc::downgrade(self);
        self.address.connect_activate(move |entry| {
            if let Some(this) = this.upgrade() {
                this.submit(entry.text().as_str());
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
                this.update(index as usize, true);
            }
        });
        for (button, action) in [(&self.back, 0), (&self.forward, 1), (&self.reload, 2)] {
            let this = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(tab) = this.upgrade().and_then(|this| this.current())
                    && let Some(view) = tab.view.get()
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
            match (ctrl, event.keyval()) {
                (true, key::l) => this.focus_address(),
                (true, key::t) => {
                    this.add_tab(false);
                    this.focus_address();
                }
                (true, key::w) => this.close_current(),
                (true, key::comma) => this.open_settings(),
                (true, key::r) | (false, key::F5) => this.reload.clicked(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
    }

    fn add_tab(self: &Rc<Self>, settings: bool) -> Rc<Tab> {
        let label = gtk::Label::new(Some(if settings { "Settings" } else { "New tab" }));
        label.set_max_width_chars(23);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let close = icon_control(Glyph::Close, "window-close-symbolic", "Close tab");
        close.style_context().add_class("tab-close");
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.style_context().add_class("tab-enter");
        header.pack_start(&label, true, true, 0);
        header.pack_end(&close, false, false, 0);
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let tab = Rc::new(Tab {
            page,
            label,
            view: OnceCell::new(),
            settings,
            protection: Cell::new(self.preferences.borrow().options.enabled(Switch::Blocking)),
            blocked: Cell::new(0),
        });
        let this = Rc::downgrade(self);
        let tab_ref = Rc::downgrade(&tab);
        close.connect_clicked(move |_| {
            if let (Some(this), Some(tab)) = (this.upgrade(), tab_ref.upgrade()) {
                this.close_tab(&tab);
            }
        });
        if settings {
            self.settings_page(&tab);
        } else {
            self.home_page(&tab);
        }
        self.tabs.borrow_mut().push(Rc::clone(&tab));
        let index = self.notebook.append_page(&tab.page, Some(&header));
        header.show_all();
        tab.page.show_all();
        self.notebook.set_current_page(Some(index));
        self.update(index as usize, true);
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
        self.tabs.borrow_mut().remove(index);
        self.notebook.remove_page(Some(index as u32));
        if let Some(index) = self.notebook.current_page() {
            self.update(index as usize, true);
        }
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

    fn submit(self: &Rc<Self>, input: &str) {
        if input.trim().trim_end_matches('/') == "lume://settings" {
            self.open_settings();
            return;
        }
        let target = interpret_address(input, self.search.borrow().engine);
        if let Some(target) = target {
            self.navigate(target.as_str());
        }
    }

    fn navigate(self: &Rc<Self>, uri: &str) {
        let tab = match self.current() {
            Some(tab) if !tab.settings => tab,
            _ => self.add_tab(false),
        };
        let view = tab.view.get_or_init(|| self.create_view(&tab));
        view.load_uri(uri);
        view.grab_focus();
    }

    fn create_view(self: &Rc<Self>, tab: &Rc<Tab>) -> WebView {
        let view = WebView::with_context(&self.context);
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
            this.refresh(&tab);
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

    fn refresh(&self, tab: &Rc<Tab>) {
        if let Some(view) = tab.view.get() {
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
        let view = tab.view.get();
        if !self.address.has_focus() || force {
            let uri = if tab.settings {
                "lume://settings".into()
            } else {
                view.and_then(WebViewExt::uri).unwrap_or_default()
            };
            if self.address.text() != uri {
                self.address.set_text(uri.as_str());
            }
        }
        self.back
            .set_sensitive(view.is_some_and(WebViewExt::can_go_back));
        self.forward
            .set_sensitive(view.is_some_and(WebViewExt::can_go_forward));
        self.reload.set_sensitive(view.is_some());
        self.shield.set_sensitive(view.is_some());
        self.shield.set_label(&if tab.protection.get() {
            format!("Blocked · {}", tab.blocked.get())
        } else {
            "Blocking off".into()
        });
        let title = tab.label.text();
        let window_title = if tab.settings || view.is_some() {
            format!("{title} — Lume")
        } else {
            "Lume".into()
        };
        self.window.set_title(&window_title);
    }

    fn toggle(&self) {
        if let Some(tab) = self.current()
            && let Some(view) = tab.view.get()
        {
            let enabled = !tab.protection.get();
            apply_blocking(view, enabled, true, &tab);
        }
    }

    fn open_settings(self: &Rc<Self>) {
        let index = self.tabs.borrow().iter().position(|tab| tab.settings);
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
        if self.shortcuts.visible {
            for entry in &self.shortcuts.entries {
                let button = control(&entry.name, entry.url.as_str());
                let this = Rc::downgrade(self);
                let url = entry.url.clone();
                button.connect_clicked(move |_| {
                    if let Some(this) = this.upgrade() {
                        this.navigate(url.as_str());
                    }
                });
                panel.add(&button);
            }
        }
        tab.page.pack_start(&panel, true, true, 0);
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
        let blocking = gtk::Switch::new();
        blocking.set_active(self.preferences.borrow().options.enabled(Switch::Blocking));
        let this = Rc::downgrade(self);
        blocking.connect_state_set(move |_, enabled| {
            if let Some(this) = this.upgrade() {
                let mut options = this.preferences.borrow().options.clone();
                if options.enabled(Switch::Blocking) != enabled {
                    options.toggle(Switch::Blocking);
                }
                if let Err(error) = this.preferences.borrow_mut().save(options) {
                    show_error(&error.to_string());
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        panel.add(&setting("Use Brave ad blocking in new tabs", &blocking));
        scroll.add(&panel);
        tab.page.pack_start(&scroll, true, true, 0);
    }
}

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
    let pixels = size * scale;
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, pixels, pixels)?;
    surface.set_device_scale(f64::from(scale), f64::from(scale));
    let context = cairo::Context::new(&surface)?;
    let units = f64::from(size) / 24.0;
    context.scale(units, units);
    context.set_source_rgb(0.91, 0.92, 0.92);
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
    context.stroke()?;
    Ok(surface)
}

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
