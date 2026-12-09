use super::{Browser, Tab, control, icon_control, setting};
use crate::{
    customize::{self, COLORS, Mode, NewTab},
    icon_paths::Glyph,
    preferences::{BrowserLayout, Switch},
};
use anyhow::{Result, ensure};
use gtk::{gdk_pixbuf, gio, glib, prelude::*};
use std::rc::Rc;

pub(super) fn mount(
    browser: &Rc<Browser>,
    tab: &Tab,
    content: &gtk::Box,
    title: &gtk::Label,
    appearance: &NewTab,
) {
    let split = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let home = gtk::Overlay::new();
    let canvas = gtk::EventBox::new();
    canvas.style_context().add_class("home-canvas");
    canvas.add(content);
    home.add(&canvas);
    split.pack_start(&home, true, true, 0);
    tab.page.pack_start(&split, true, true, 0);
    if browser.private {
        return;
    }

    let wallpaper = browser.preferences.borrow().wallpaper_path();
    let has_wallpaper = wallpaper.is_file();
    let settings = gtk::Settings::default();
    let system_is_light = settings.is_some_and(|settings| {
        !settings.is_gtk_application_prefer_dark_theme()
            && !settings
                .property::<String>("gtk-theme-name")
                .to_ascii_lowercase()
                .contains("dark")
    });
    let is_light = appearance.mode.is_light(system_is_light);
    let (base, mut foreground) = if is_light {
        ("#f5f6fa", "#20232c")
    } else {
        ("#252727", "#f0eff7")
    };
    let accent = customize::tint(appearance.accent(), browser.wallpaper_color.get(), 42);
    let proportion = if appearance.color == 0 { 0.0 } else { 0.15 };
    let background = if has_wallpaper {
        foreground = "#f4f3ff";
        let uri = gio::File::for_path(wallpaper).uri();
        format!(
            "background-image: url(\"{uri}\"); background-size: cover; background-position: center;"
        )
    } else {
        String::new()
    };
    let style = gtk::CssProvider::new();
    let _ = style.load_from_data(format!(
        ".home-canvas {{ background-color: mix({base}, #{accent:06x}, {proportion}); border-radius: 10px; {background} }}
         label.brand-title {{ color: {foreground}; }}
         button.home-pencil {{ background-color: #{accent:06x}; color: #242735; }}"
    ).as_bytes());
    canvas
        .style_context()
        .add_provider(&style, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    title
        .style_context()
        .add_provider(&style, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    if has_wallpaper {
        title.style_context().add_class("on-wallpaper");
    }
    let pencil = icon_control(Glyph::Edit, "document-edit-symbolic", "Customize Lume");
    pencil.style_context().add_class("home-pencil");
    pencil
        .style_context()
        .add_provider(&style, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    pencil.set_halign(gtk::Align::End);
    pencil.set_valign(gtk::Align::End);
    pencil.set_margin_end(16);
    pencil.set_margin_bottom(16);
    let weak = Rc::downgrade(browser);
    pencil.connect_clicked(move |_| {
        if let Some(browser) = weak.upgrade() {
            change_panel(&browser, !browser.customization_open.get());
        }
    });
    home.add_overlay(&pencil);
    if browser.customization_open.get() {
        split.pack_end(&panel(browser, appearance, has_wallpaper), false, false, 0);
    }
}

pub(super) fn change_panel(browser: &Rc<Browser>, open: bool) {
    browser.customization_open.set(open);
    browser.customization_scroll.set(0.0);
    browser.rebuild_homes();
}

fn panel(browser: &Rc<Browser>, appearance: &NewTab, has_wallpaper: bool) -> gtk::Box {
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    panel.style_context().add_class("customize-panel");
    panel.set_width_request(296);
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    header.style_context().add_class("customize-header");
    let title = gtk::Label::new(Some("Customize Lume"));
    title.set_halign(gtk::Align::Start);
    header.pack_start(&title, true, true, 0);
    let close = icon_control(Glyph::Close, "window-close-symbolic", "Close customization");
    let weak = Rc::downgrade(browser);
    close.connect_clicked(move |_| {
        if let Some(browser) = weak.upgrade() {
            change_panel(&browser, false);
        }
    });
    header.pack_end(&close, false, false, 0);
    panel.pack_start(&header, false, false, 0);
    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    body.style_context().add_class("customize-body");
    scroll.add(&body);
    panel.pack_start(&scroll, true, true, 0);
    let adjustment = scroll.vadjustment();
    let wanted = browser.customization_scroll.get();
    let initial = adjustment.clone();
    glib::idle_add_local_once(move || {
        initial.set_value(wanted.min((initial.upper() - initial.page_size()).max(0.0)));
    });
    let weak = Rc::downgrade(browser);
    adjustment.connect_value_changed(move |adjustment| {
        if let Some(browser) = weak.upgrade() {
            browser.customization_scroll.set(adjustment.value());
        }
    });

    let appearance_box = section("New tab appearance", &body);
    let modes = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    modes.set_homogeneous(true);
    for (mode, name) in Mode::CHOICES {
        let button = gtk::Button::with_label(name);
        if appearance.mode == mode {
            button.style_context().add_class("customize-selected");
        }
        let weak = Rc::downgrade(browser);
        button.connect_clicked(move |_| {
            if let Some(browser) = weak.upgrade() {
                edit_appearance(&browser, |options| options.mode = mode);
            }
        });
        modes.pack_start(&button, true, true, 0);
    }
    appearance_box.add(&modes);
    let swatches = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    swatches.set_homogeneous(true);
    for (index, (name, _)) in COLORS.into_iter().enumerate() {
        let button = control(if appearance.color == index { "✓" } else { "" }, name);
        button.set_width_request(23);
        button.style_context().add_class("customize-swatch");
        if appearance.color == index {
            button.style_context().add_class("customize-swatch-active");
        }
        button
            .style_context()
            .add_class(&format!("customize-color-{index}"));
        SWATCH_STYLE.with(|css| {
            button
                .style_context()
                .add_provider(css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1)
        });
        let weak = Rc::downgrade(browser);
        button.connect_clicked(move |_| {
            if let Some(browser) = weak.upgrade() {
                edit_appearance(&browser, |options| options.color = index);
            }
        });
        swatches.pack_start(&button, true, true, 0);
    }
    appearance_box.add(&swatches);
    let wallpaper = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let choose = gtk::Button::with_label("Choose wallpaper…");
    let weak = Rc::downgrade(browser);
    choose.connect_clicked(move |_| {
        if let Some(browser) = weak.upgrade() {
            browser.report(choose_wallpaper(&browser));
        }
    });
    wallpaper.pack_start(&choose, true, true, 0);
    if has_wallpaper {
        let remove = gtk::Button::with_label("Remove");
        let weak = Rc::downgrade(browser);
        remove.connect_clicked(move |_| {
            if let Some(browser) = weak.upgrade() {
                let result =
                    customize::remove_wallpaper(&browser.preferences.borrow().wallpaper_path());
                if result.is_ok() {
                    browser.use_wallpaper_color(None);
                    browser.rebuild_homes();
                }
                browser.report(result);
            }
        });
        wallpaper.pack_end(&remove, false, false, 0);
    }
    appearance_box.add(&wallpaper);

    let toolbar = section("Toolbar", &body);
    let layout = gtk::ComboBoxText::new();
    for option in BrowserLayout::ALL {
        layout.append_text(option.name());
    }
    layout.set_active(Some(browser.preferences.borrow().options.layout as u32));
    let weak = Rc::downgrade(browser);
    layout.connect_changed(move |layout| {
        if let (Some(browser), Some(index)) = (weak.upgrade(), layout.active()) {
            let mut options = browser.preferences.borrow().options.clone();
            options.layout = BrowserLayout::ALL[index as usize];
            browser.report(browser.save_options(options));
        }
    });
    toolbar.add(&setting("Layout", &layout));
    for (name, field) in [
        ("Center address bar", Switch::CenterAddress),
        ("Show loading progress", Switch::Progress),
    ] {
        let toggle = gtk::Switch::new();
        toggle.set_active(browser.preferences.borrow().options.enabled(field));
        let weak = Rc::downgrade(browser);
        toggle.connect_state_set(move |_, enabled| {
            let Some(browser) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let mut options = browser.preferences.borrow().options.clone();
            if options.enabled(field) != enabled {
                options.toggle(field);
                let result = browser.save_options(options);
                let success = result.is_ok();
                browser.report(result);
                if !success {
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        toolbar.add(&setting(name, &toggle));
    }
    let shortcuts = section("Shortcuts", &body);
    let toggle = gtk::Switch::new();
    toggle.set_active(browser.shortcuts.borrow().visible);
    let weak = Rc::downgrade(browser);
    toggle.connect_state_set(move |_, enabled| {
        let Some(browser) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let entries = browser.shortcuts.borrow().entries.clone();
        browser.report(browser.save_shortcuts(enabled, entries));
        glib::Propagation::Stop
    });
    shortcuts.add(&setting("Show shortcuts", &toggle));
    let mine = gtk::RadioButton::with_label("My shortcuts");
    let popular = gtk::RadioButton::with_label_from_widget(&mine, "Most visited sites");
    if appearance.most_visited {
        popular.set_active(true);
    } else {
        mine.set_active(true);
    }
    let weak = Rc::downgrade(browser);
    popular.connect_toggled(move |button| {
        if let Some(browser) = weak.upgrade() {
            edit_appearance(&browser, |options| {
                options.most_visited = button.is_active()
            });
        }
    });
    shortcuts.add(&mine);
    shortcuts.add(&popular);
    panel
}

fn section(title: &str, parent: &gtk::Box) -> gtk::Box {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    column.style_context().add_class("customize-section");
    let label = gtk::Label::new(Some(title));
    label.set_halign(gtk::Align::Start);
    column.add(&label);
    parent.add(&column);
    column
}

thread_local! {
    static SWATCH_STYLE: gtk::CssProvider = {
        let provider = gtk::CssProvider::new();
        let css: String = COLORS.iter().enumerate().map(|(index, (_, color))| {
            format!("button.customize-color-{index} {{ background-color: #{color:06x}; }}\n")
        }).collect();
        let _ = provider.load_from_data(css.as_bytes());
        provider
    };
}

fn edit_appearance(browser: &Rc<Browser>, edit: impl FnOnce(&mut NewTab)) {
    let mut options = browser.preferences.borrow().options.clone();
    edit(&mut options.new_tab);
    if options.new_tab == browser.preferences.borrow().options.new_tab {
        return;
    }
    let result = browser.save_options(options);
    if result.is_ok() {
        browser.rebuild_homes();
    }
    browser.report(result);
}

fn choose_wallpaper(browser: &Rc<Browser>) -> Result<()> {
    let picker = gtk::FileChooserDialog::new(
        Some("Choose new tab wallpaper"),
        Some(&browser.window),
        gtk::FileChooserAction::Open,
    );
    picker.set_modal(true);
    picker.add_buttons(&[
        ("Cancel", gtk::ResponseType::Cancel),
        ("Open", gtk::ResponseType::Accept),
    ]);
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("PNG and JPEG images"));
    filter.add_mime_type("image/png");
    filter.add_mime_type("image/jpeg");
    picker.add_filter(filter);
    let path = (picker.run() == gtk::ResponseType::Accept)
        .then(|| picker.filename())
        .flatten();
    picker.close();
    if let Some(path) = path {
        let bytes = customize::read_wallpaper(&path)?;
        let color = sample_wallpaper(&bytes)?;
        let path = browser.preferences.borrow().wallpaper_path();
        customize::save_wallpaper(&path, &bytes)?;
        browser.use_wallpaper_color(customize::wallpaper_color(&path, || color));
        browser.rebuild_homes();
    }
    Ok(())
}

pub(super) fn sample_wallpaper(bytes: &[u8]) -> Result<Option<u32>> {
    let loader = gdk_pixbuf::PixbufLoader::new();
    let valid = Rc::new(std::cell::Cell::new(false));
    let dimensions = Rc::clone(&valid);
    loader.connect_size_prepared(move |loader, width, height| {
        dimensions.set(
            (1..=8192).contains(&width)
                && (1..=8192).contains(&height)
                && i64::from(width) * i64::from(height) <= 32_000_000,
        );
        let size = if dimensions.get() {
            customize::WALLPAPER_SAMPLE
        } else {
            1
        };
        loader.set_size(size, size);
    });
    let written = loader.write(bytes);
    let closed = loader.close();
    ensure!(
        written.is_ok() && closed.is_ok() && valid.get(),
        "Choose a PNG or JPEG up to 8192 pixels per side and 32 megapixels."
    );
    let Some(image) = loader.pixbuf() else {
        return Ok(None);
    };
    let pixels = image.read_pixel_bytes();
    let stride = image.rowstride() as usize;
    let channels = image.n_channels() as usize;
    Ok(customize::dominant_color(
        pixels.as_ref().chunks(stride).flat_map(|row| {
            row.chunks_exact(channels)
                .take(image.width() as usize)
                .map(|p| [p[0], p[1], p[2], p.get(3).copied().unwrap_or(255)])
        }),
    ))
}
