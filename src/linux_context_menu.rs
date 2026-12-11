use super::*;
use crate::chromium::{self, MenuEntry};

impl Browser {
    /// Shows a page's context menu where it was opened and runs the chosen command.
    pub(super) fn show_context_menu(&self, menu_id: u64, page: &gtk::DrawingArea) {
        let Some(menu) = chromium::context_menu(menu_id) else {
            return;
        };
        let Some(window) = page.window() else {
            chromium::answer_context_menu(menu_id, None);
            return;
        };
        let popup = gtk::Menu::new();
        popup.style_context().add_class("page-menu");
        for entry in menu.entries {
            match entry {
                MenuEntry::Divider => popup.append(&gtk::SeparatorMenuItem::new()),
                MenuEntry::Item {
                    id,
                    label,
                    hint,
                    enabled,
                } => {
                    let item = gtk::MenuItem::new();
                    let row = gtk::Box::new(gtk::Orientation::Horizontal, 24);
                    let text = gtk::Label::new(Some(&label));
                    text.set_xalign(0.0);
                    row.pack_start(&text, true, true, 0);
                    if !hint.is_empty() {
                        let shortcut = gtk::Label::new(Some(hint));
                        shortcut.style_context().add_class("dim-label");
                        row.pack_end(&shortcut, false, false, 0);
                    }
                    item.add(&row);
                    item.set_sensitive(enabled);
                    item.connect_activate(move |_| {
                        chromium::answer_context_menu(menu_id, Some(id));
                    });
                    popup.append(&item);
                }
            }
        }
        // GTK closes the menu before activating the chosen item: wait a turn before cancelling.
        popup.connect_deactivate(move |_| {
            glib::idle_add_local_once(move || chromium::answer_context_menu(menu_id, None));
        });
        popup.show_all();
        let point = gdk::Rectangle::new(menu.x, menu.y, 1, 1);
        popup.popup_at_rect(
            &window,
            &point,
            gdk::Gravity::NorthWest,
            gdk::Gravity::NorthWest,
            None,
        );
    }

    pub(super) fn copy_text(&self, text: &str) {
        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_text(text);
    }

    pub(super) fn search_web(self: &Rc<Self>, text: &str) {
        let url = self.search.borrow().engine.url(text);
        self.add_tab(false);
        self.navigate(url.as_str());
    }
}
