use super::*;

impl Browser {
    /// Shows the history tab, opening it when none is open.
    pub(super) fn open_history(self: &Rc<Self>) {
        let index = self.tabs.borrow().iter().position(|tab| tab.history);
        match index {
            Some(index) => self.notebook.set_current_page(Some(index as u32)),
            None => {
                self.build_tab(true, true, None);
            }
        }
    }

    pub(super) fn history_page(self: &Rc<Self>, tab: &Tab) {
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 12);
        panel.style_context().add_class("settings");
        panel.style_context().add_class("history-page");
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some("History"));
        title.style_context().add_class("settings-title");
        header.pack_start(&title, false, false, 0);
        let clear = gtk::Button::with_label("Clear browsing data…");
        header.pack_end(&clear, false, false, 0);
        if !self.private {
            let imported = gtk::Button::with_label("Imported history");
            let this = Rc::downgrade(self);
            imported.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.report(this.show_imported(false));
                }
            });
            header.pack_end(&imported, false, false, 0);
        }
        panel.pack_start(&header, false, false, 0);
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search history"));
        panel.pack_start(&search, false, false, 0);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.style_context().add_class("history-list");
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.add(&list);
        panel.pack_start(&scroll, true, true, 0);
        tab.page.pack_start(&panel, true, true, 0);

        let this = Rc::downgrade(self);
        clear.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.clear_data();
            }
        });
        let this = Rc::downgrade(self);
        list.connect_row_activated(move |_, row| {
            if let Some(this) = this.upgrade()
                && let Some(url) = row.widget_name().strip_prefix("visit:").map(str::to_owned)
            {
                this.navigate(&url);
            }
        });
        let this = Rc::downgrade(self);
        let weak_list = list.downgrade();
        search.connect_search_changed(move |search| {
            if let (Some(this), Some(list)) = (this.upgrade(), weak_list.upgrade()) {
                this.fill_history(&list, &search.text());
            }
        });
        self.fill_history(&list, "");
    }

    /// Lists saved visits matching `query`, grouped by day.
    fn fill_history(&self, list: &gtk::ListBox, query: &str) {
        for child in list.children() {
            list.remove(&child);
        }
        let entries = if self.private {
            Vec::new()
        } else {
            self.recent_store
                .load()
                .map(|saved| saved.history)
                .unwrap_or_default()
        };
        let days = crate::history::days(&entries, query);
        if days.is_empty() {
            let text = if self.private {
                "History isn't saved in private windows."
            } else if query.trim().is_empty() {
                "No history yet. Pages you visit appear here."
            } else {
                "No results. Try a different search."
            };
            let empty = gtk::Label::new(Some(text));
            empty.set_margin_top(24);
            empty.set_margin_bottom(24);
            list.add(&empty);
        }
        for day in days {
            let heading = gtk::Label::new(Some(&day.label));
            heading.style_context().add_class("history-day");
            heading.set_xalign(0.0);
            let row = gtk::ListBoxRow::new();
            row.set_activatable(false);
            row.add(&heading);
            list.add(&row);
            for visit in day.visits {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                line.set_margin_start(12);
                line.set_margin_end(12);
                line.set_margin_top(6);
                line.set_margin_bottom(6);
                let time = gtk::Label::new(Some(&visit.time));
                time.style_context().add_class("history-time");
                line.pack_start(&time, false, false, 0);
                let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
                let name = gtk::Label::new(Some(&visit.entry.name));
                name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                name.set_xalign(0.0);
                let url = gtk::Label::new(Some(&visit.entry.url));
                url.style_context().add_class("download-status");
                url.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                url.set_xalign(0.0);
                text.pack_start(&name, false, false, 0);
                text.pack_start(&url, false, false, 0);
                line.pack_start(&text, true, true, 0);
                let row = gtk::ListBoxRow::new();
                row.set_widget_name(&format!("visit:{}", visit.entry.url));
                row.set_tooltip_text(Some(&visit.entry.url));
                row.add(&line);
                list.add(&row);
            }
        }
        list.show_all();
    }

    /// Rebuilds the open history tab, for example after a visit or after clearing data.
    pub(super) fn refresh_history_tab(self: &Rc<Self>) {
        let tab = self.tabs.borrow().iter().find(|tab| tab.history).cloned();
        if let Some(tab) = tab {
            for child in tab.page.children() {
                tab.page.remove(&child);
            }
            self.history_page(&tab);
            tab.page.show_all();
        }
    }
}
