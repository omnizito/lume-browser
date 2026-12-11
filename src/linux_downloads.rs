use std::time::Duration;

use super::*;
use crate::chromium::{self, DownloadAction, DownloadEntry, DownloadState};

impl Browser {
    pub(super) fn show_downloads_panel(self: &Rc<Self>) {
        let dialog = gtk::Dialog::with_buttons(
            Some("Downloads"),
            Some(&self.window),
            gtk::DialogFlags::DESTROY_WITH_PARENT,
            &[("Close", gtk::ResponseType::Close)],
        );
        dialog.style_context().add_class("lume");
        dialog.style_context().add_class("downloads-panel");
        dialog.set_default_size(520, 380);
        let content = dialog.content_area();
        content.set_spacing(12);
        content.set_border_width(16);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let folder = gtk::Button::with_label("Open Downloads folder");
        let clear = gtk::Button::with_label("Clear finished");
        header.pack_start(&folder, false, false, 0);
        header.pack_end(&clear, false, false, 0);
        content.pack_start(&header, false, false, 0);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.add(&list);
        content.pack_start(&scroll, true, true, 0);

        let browser = Rc::downgrade(self);
        folder.connect_clicked(move |_| {
            if let Some(browser) = browser.upgrade() {
                browser.report(browser.open_downloads());
            }
        });
        clear.connect_clicked(|_| chromium::clear_finished_downloads());
        dialog.connect_response(|dialog, _| {
            // The dialog owns the panel widgets and is no longer used after this response.
            unsafe { dialog.destroy() };
        });
        dialog.show_all();

        let shown = std::cell::Cell::new(u64::MAX);
        let browser = Rc::downgrade(self);
        let list = list.downgrade();
        let clear = clear.downgrade();
        let refresh = move || {
            let (Some(browser), Some(list), Some(clear)) =
                (browser.upgrade(), list.upgrade(), clear.upgrade())
            else {
                return glib::ControlFlow::Break;
            };
            let version = chromium::downloads_version();
            if shown.replace(version) != version {
                let entries = chromium::downloads();
                clear.set_sensitive(entries.iter().any(DownloadEntry::finished));
                fill_downloads(&browser, &list, &entries);
            }
            glib::ControlFlow::Continue
        };
        refresh();
        glib::timeout_add_local(Duration::from_millis(500), refresh);
    }
}

fn fill_downloads(browser: &Rc<Browser>, list: &gtk::ListBox, entries: &[DownloadEntry]) {
    for child in list.children() {
        list.remove(&child);
    }
    if entries.is_empty() {
        list.add(&gtk::Label::new(Some("No downloads in this session.")));
    }
    for entry in entries {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_margin_start(10);
        row.set_margin_end(10);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let name = gtk::Label::new(Some(&entry.name));
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        name.set_xalign(0.0);
        let status = gtk::Label::new(Some(&entry.status()));
        status.style_context().add_class("download-status");
        status.set_xalign(0.0);
        text.pack_start(&name, false, false, 0);
        text.pack_start(&status, false, false, 0);
        if entry.state == DownloadState::Active && entry.total > 0 {
            let progress = gtk::ProgressBar::new();
            progress.set_fraction((entry.received as f64 / entry.total as f64).clamp(0.0, 1.0));
            text.pack_start(&progress, false, false, 2);
        }
        row.pack_start(&text, true, true, 0);
        let buttons: &[(&str, u8)] = match entry.state {
            DownloadState::Done => &[("Open", 0), ("Show in folder", 1)],
            DownloadState::Active => &[("Pause", 2), ("Cancel", 4)],
            DownloadState::Paused => &[("Resume", 3), ("Cancel", 4)],
            DownloadState::Canceled | DownloadState::Failed => &[],
        };
        for &(label, action) in buttons.iter().rev() {
            let button = gtk::Button::with_label(label);
            button.set_valign(gtk::Align::Center);
            let browser = Rc::downgrade(browser);
            let (id, path) = (entry.id, entry.path.clone());
            button.connect_clicked(move |_| {
                let Some(browser) = browser.upgrade() else {
                    return;
                };
                match action {
                    0 => browser.report(open_path(Path::new(&path))),
                    1 => browser.report(open_path(
                        Path::new(&path).parent().unwrap_or(Path::new("/")),
                    )),
                    2 => chromium::download_action(id, DownloadAction::Pause),
                    3 => chromium::download_action(id, DownloadAction::Resume),
                    _ => chromium::download_action(id, DownloadAction::Cancel),
                }
            });
            row.pack_end(&button, false, false, 0);
        }
        list.add(&row);
    }
    list.show_all();
}

fn open_path(path: &Path) -> Result<()> {
    let uri = gio::File::for_path(path).uri();
    gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)?;
    Ok(())
}
