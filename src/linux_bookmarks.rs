use super::*;

const EDIT: gtk::ResponseType = gtk::ResponseType::Other(3);
const REMOVE: gtk::ResponseType = gtk::ResponseType::Other(2);

/// The address bar star: outlined grey, or filled gold for a bookmarked page.
fn star_icon(filled: bool) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    thread_local! {
        static STARS: RefCell<[Option<gtk::gdk_pixbuf::Pixbuf>; 2]> = RefCell::default();
    }
    STARS.with_borrow_mut(|stars| {
        let slot = &mut stars[usize::from(filled)];
        if slot.is_none() {
            let paths: Vec<_> = Glyph::Star
                .paths()
                .iter()
                .filter_map(|path| BezPath::from_svg(path).ok())
                .collect();
            let color = if filled {
                (1.0, 0.79, 0.1)
            } else {
                (0.62, 0.64, 0.64)
            };
            let surface = styled_icon_surface(&paths, 16, 1, color, filled).ok()?;
            *slot = gdk::pixbuf_get_from_surface(&surface, 0, 0, 16, 16);
        }
        slot.clone()
    })
}

impl Browser {
    /// Wires the star in the address bar and fills the bookmarks bar.
    pub(super) fn connect_bookmarks(self: &Rc<Self>) {
        if !self.private {
            self.bookmarks.replace(
                self.recent_store
                    .load()
                    .map(|saved| saved.bookmarks)
                    .unwrap_or_default(),
            );
        }
        let this = Rc::downgrade(self);
        self.address.connect_icon_press(move |_, position, _| {
            if position == gtk::EntryIconPosition::Secondary
                && let Some(this) = this.upgrade()
            {
                this.report(this.toggle_bookmark());
            }
        });
        self.refresh_bookmarks_bar();
    }

    /// The address and title of the page in the current tab.
    fn current_page(&self) -> Option<(String, String)> {
        let view = self.current()?.web_view()?;
        let url = view.uri().and_then(|uri| web_url(&uri))?.to_string();
        let title = view
            .title()
            .map(|title| title.to_string())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| url.clone());
        Some((url, title))
    }

    pub(super) fn current_page_bookmarked(&self) -> Option<bool> {
        if self.private {
            return None;
        }
        let (url, _) = self.current_page()?;
        Some(self.bookmarks.borrow().iter().any(|entry| entry.url == url))
    }

    /// Bookmarks the current page, or removes its bookmark.
    pub(super) fn toggle_bookmark(self: &Rc<Self>) -> Result<()> {
        if self.private {
            return Ok(());
        }
        let Some((url, title)) = self.current_page() else {
            return Ok(());
        };
        let (saved, added) = self.recent_store.toggle_bookmark(&url, &title)?;
        self.changed_bookmarks(saved, (!added).then_some(url.as_str()))
    }

    fn remove_bookmark(self: &Rc<Self>, url: &str) -> Result<()> {
        let saved = self.recent_store.remove_bookmark(url)?;
        self.changed_bookmarks(saved, Some(url))
    }

    fn changed_bookmarks(
        self: &Rc<Self>,
        saved: import_data::Collections,
        removed: Option<&str>,
    ) -> Result<()> {
        self.set_bookmarks(saved.bookmarks);
        #[cfg(feature = "embedded-chromium")]
        {
            if let Some(url) = removed {
                crate::sync::record_removal(&self.data, url);
            }
            self.sync_now()?;
        }
        Ok(())
    }

    fn edit_bookmark(self: &Rc<Self>, url: &str) -> Result<()> {
        let Some(entry) = self
            .bookmarks
            .borrow()
            .iter()
            .find(|e| e.url == url)
            .cloned()
        else {
            return Ok(());
        };
        let d = gtk::Dialog::with_buttons(
            Some("Edit bookmark"),
            Some(&self.window),
            gtk::DialogFlags::MODAL,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Save", gtk::ResponseType::Accept),
            ],
        );
        d.content_area().set_border_width(14);
        d.content_area().set_spacing(8);
        let field = |label: &str, value: &str| {
            let input = gtk::Entry::new();
            input.set_text(value);
            input.set_width_chars(40);
            input.set_activates_default(true);
            d.content_area().add(&setting(label, &input));
            input
        };
        let name = field("Name", &entry.name);
        let address = field("Address", url);
        let folder = field("Folder", &entry.folder);
        d.set_default_response(gtk::ResponseType::Accept);
        d.show_all();
        let response = d.run();
        d.close();
        if response == gtk::ResponseType::Accept {
            let saved = self.recent_store.edit_bookmark(
                url,
                &name.text(),
                &address.text(),
                &folder.text(),
            )?;
            let removed = !saved.bookmarks.iter().any(|e| e.url == url);
            self.changed_bookmarks(saved, removed.then_some(url))?;
        }
        Ok(())
    }

    pub(super) fn set_bookmarks(self: &Rc<Self>, bookmarks: Vec<import_data::Entry>) {
        self.bookmarks.replace(bookmarks);
        self.suggestion_sources.borrow_mut().take();
        self.refresh_bookmarks_bar();
        self.update_star();
    }

    pub(super) fn update_star(&self) {
        let (icon, hint) = match self.current_page_bookmarked() {
            Some(true) => (star_icon(true), Some("Remove bookmark (Ctrl+D)")),
            Some(false) => (star_icon(false), Some("Bookmark this page (Ctrl+D)")),
            None => (None, None),
        };
        let position = gtk::EntryIconPosition::Secondary;
        self.address.set_icon_from_pixbuf(position, icon.as_ref());
        self.address.set_icon_activatable(position, icon.is_some());
        self.address.set_icon_tooltip_text(position, hint);
    }

    /// Shows or hides the bookmarks bar to match the preference.
    pub(super) fn show_bookmarks_bar(&self) {
        let visible = !self.private
            && self
                .preferences
                .borrow()
                .options
                .enabled(Switch::BookmarksBar);
        if visible {
            self.bookmarks_bar.show();
            for child in self.bookmarks_bar.children() {
                child.show_all();
            }
            self.bookmarks_more
                .set_visible(!self.bookmarks.borrow().is_empty());
        } else {
            self.bookmarks_bar.hide();
        }
    }

    fn refresh_bookmarks_bar(self: &Rc<Self>) {
        for child in self.bookmark_items.children() {
            self.bookmark_items.remove(&child);
        }
        let bookmarks = self.bookmarks.borrow().clone();
        if bookmarks.is_empty() {
            let hint =
                gtk::Label::new(Some("Press Ctrl+D or click the star to add bookmarks here"));
            hint.style_context().add_class("dim-label");
            hint.set_margin_start(8);
            self.bookmark_items.add(&hint);
        }
        let more = gtk::Menu::new();
        let mut folders = std::collections::BTreeMap::new();
        for entry in &bookmarks {
            if !entry.folder.is_empty() {
                let menu = folders.entry(entry.folder.clone()).or_insert_with(|| {
                    let menu = gtk::Menu::new();
                    let folder = gtk::MenuButton::new();
                    folder.set_label(&entry.folder);
                    folder.set_popup(Some(&menu));
                    self.bookmark_items.add(&folder);
                    menu
                });
                let item = gtk::MenuItem::with_label(&entry.name);
                let weak = Rc::downgrade(self);
                let url = entry.url.clone();
                item.connect_activate(move |_| {
                    if let Some(b) = weak.upgrade() {
                        b.navigate(&url)
                    }
                });
                menu.append(&item);
                item.show();
            } else {
                let button = gtk::Button::new();
                button.set_relief(gtk::ReliefStyle::None);
                button.set_focus_on_click(false);
                button.set_tooltip_text(Some(&format!("{}\n{}", entry.name, entry.url)));
                let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let icon = crate::site_icons::for_url(&entry.url)
                    .and_then(|bytes| site_pixbuf(&bytes))
                    .or_else(|| suggestion_glyph(Glyph::Globe));
                content.add(&gtk::Image::from_pixbuf(icon.as_ref()));
                let label = gtk::Label::new(Some(&entry.name));
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                label.set_max_width_chars(20);
                content.add(&label);
                button.add(&content);
                let this = Rc::downgrade(self);
                let url = entry.url.clone();
                button.connect_clicked(move |_| {
                    if let Some(this) = this.upgrade() {
                        this.navigate(&url);
                    }
                });
                let this = Rc::downgrade(self);
                let url = entry.url.clone();
                button.connect_button_press_event(move |_, event| {
                    if event.button() == 3
                        && let Some(this) = this.upgrade()
                    {
                        this.bookmark_menu(&url, event);
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
                self.bookmark_items.add(&button);
            }

            let item = gtk::MenuItem::with_label(&entry.name);
            let this = Rc::downgrade(self);
            let url = entry.url.clone();
            item.connect_activate(move |_| {
                if let Some(this) = this.upgrade() {
                    this.navigate(&url);
                }
            });
            more.append(&item);
        }
        more.show_all();
        self.bookmarks_more.set_popup(Some(&more));
        self.show_bookmarks_bar();
    }

    fn bookmark_menu(self: &Rc<Self>, url: &str, event: &gdk::EventButton) {
        let menu = gtk::Menu::new();
        for (label, action) in [
            ("Open in new tab", 0),
            ("Edit bookmark", 1),
            ("Remove bookmark", 2),
        ] {
            let item = gtk::MenuItem::with_label(label);
            let this = Rc::downgrade(self);
            let url = url.to_owned();
            item.connect_activate(move |_| {
                let Some(this) = this.upgrade() else { return };
                if action == 1 {
                    this.report(this.edit_bookmark(&url));
                } else if action == 2 {
                    this.report(this.remove_bookmark(&url));
                } else {
                    this.add_tab(false);
                    this.navigate(&url);
                }
            });
            menu.append(&item);
        }
        menu.show_all();
        menu.popup_at_pointer(Some(event));
    }

    /// Lists the bookmarks with Open and Remove.
    pub(super) fn show_bookmarks(self: &Rc<Self>) -> Result<()> {
        if self.private {
            self.import_message(
                "Private windows don't keep bookmarks. Open a normal window to manage them.",
                gtk::MessageType::Info,
            );
            return Ok(());
        }
        let dialog = gtk::Dialog::with_buttons(
            Some("Bookmarks"),
            Some(&self.window),
            gtk::DialogFlags::MODAL,
            &[("Close", gtk::ResponseType::Close)],
        );
        dialog.add_button("Edit", EDIT);
        dialog.add_button("Remove", REMOVE);
        dialog.add_button("Open", gtk::ResponseType::Accept);
        dialog.set_default_size(710, 440);
        let empty = gtk::Label::new(Some(
            "No bookmarks yet. Press Ctrl+D or click the star in the address bar to bookmark a page.",
        ));
        empty.set_line_wrap(true);
        empty.set_margin_top(12);
        empty.set_margin_bottom(12);
        let model = gtk::ListStore::new(&[String::static_type(); 3]);
        let list = gtk::TreeView::with_model(&model);
        list.set_search_column(0);
        for (index, label) in ["Title", "Address", "Folder"].into_iter().enumerate() {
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
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.add(&list);
        dialog.content_area().pack_start(&empty, false, false, 0);
        dialog.content_area().pack_start(&scroll, true, true, 0);
        dialog.show_all();
        let fill = |model: &gtk::ListStore| {
            model.clear();
            let bookmarks = self.bookmarks.borrow();
            for entry in bookmarks.iter() {
                model.insert_with_values(
                    None,
                    &[(0, &entry.name), (1, &entry.url), (2, &entry.folder)],
                );
            }
            empty.set_visible(bookmarks.is_empty());
            if let Some(first) = model.iter_first() {
                list.selection().select_iter(&first);
            }
        };
        fill(&model);
        let result = loop {
            let response = dialog.run();
            let selected = list
                .selection()
                .selected()
                .and_then(|(model, row)| model.value(&row, 1).get::<String>().ok());
            match (response, selected) {
                (gtk::ResponseType::Accept, Some(url)) => {
                    self.navigate(&url);
                    break Ok(());
                }
                (EDIT, Some(url)) => {
                    self.report(self.edit_bookmark(&url));
                    fill(&model);
                }
                (REMOVE, Some(url)) => {
                    if let Err(error) = self.remove_bookmark(&url) {
                        break Err(error);
                    }
                    fill(&model);
                }
                (gtk::ResponseType::Accept | EDIT | REMOVE, None) => {}
                _ => break Ok(()),
            }
        };
        dialog.close();
        result
    }
}
