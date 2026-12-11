//! Find-in-page bar for the GTK window (Chromium engine).
use std::rc::Weak;

use super::*;

pub(super) struct FindBar {
    pub bar: gtk::Box,
    entry: gtk::SearchEntry,
    count: gtk::Label,
    previous: gtk::Button,
    next: gtk::Button,
    close: gtk::Button,
    /// Tab whose page the bar is searching.
    tab: RefCell<Weak<Tab>>,
    /// `(total matches, active match)` shown in the counter.
    result: Cell<(u32, u32)>,
}

impl FindBar {
    pub fn new() -> Self {
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.style_context().add_class("find-bar");
        bar.set_no_show_all(true);
        let entry = gtk::SearchEntry::new();
        entry.style_context().add_class("address");
        entry.set_placeholder_text(Some("Find in page"));
        entry.set_width_chars(28);
        let count = gtk::Label::new(None);
        count.style_context().add_class("find-count");
        count.set_width_chars(10);
        count.set_xalign(1.0);
        let previous = gtk::Button::from_icon_name(Some("go-up-symbolic"), gtk::IconSize::Button);
        previous.set_tooltip_text(Some("Previous match (Shift+Enter)"));
        let next = gtk::Button::from_icon_name(Some("go-down-symbolic"), gtk::IconSize::Button);
        next.set_tooltip_text(Some("Next match (Enter)"));
        let close = icon_control(Glyph::Close, "window-close-symbolic", "Close (Esc)");
        close.style_context().add_class("tab-close");
        bar.pack_start(&entry, false, false, 0);
        bar.pack_start(&count, false, false, 0);
        bar.pack_start(&previous, false, false, 0);
        bar.pack_start(&next, false, false, 0);
        bar.pack_end(&close, false, false, 0);
        for child in bar.children() {
            child.show_all();
        }
        Self {
            bar,
            entry,
            count,
            previous,
            next,
            close,
            tab: RefCell::default(),
            result: Cell::new((0, 0)),
        }
    }

    fn view(&self) -> Option<Rc<WebView>> {
        self.tab.borrow().upgrade().and_then(|tab| tab.web_view())
    }

    fn show_result(&self) {
        let (total, active) = self.result.get();
        let text = if self.entry.text().is_empty() {
            String::new()
        } else if total == 0 {
            "No results".into()
        } else if active == 0 {
            format!("{total} matches")
        } else {
            format!("{active}/{total}")
        };
        self.count.set_text(&text);
    }
}

impl Browser {
    pub(super) fn connect_find(self: &Rc<Self>) {
        let find = &self.find;
        let this = Rc::downgrade(self);
        find.entry.connect_search_changed(move |_| {
            if let Some(this) = this.upgrade() {
                this.find_changed();
            }
        });
        // Handle Enter here: GtkSearchEntry does not emit `activate` for Shift+Enter.
        let this = Rc::downgrade(self);
        find.entry.connect_key_press_event(move |_, event| {
            use gdk::keys::constants as key;
            if matches!(event.keyval(), key::Return | key::KP_Enter)
                && let Some(this) = this.upgrade()
            {
                let shift = event.state().contains(gdk::ModifierType::SHIFT_MASK);
                this.find_step(!shift);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        let this = Rc::downgrade(self);
        find.entry.connect_stop_search(move |_| {
            if let Some(this) = this.upgrade() {
                this.close_find();
            }
        });
        for (button, forward) in [(&find.next, true), (&find.previous, false)] {
            let this = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.find_step(forward);
                }
            });
        }
        let this = Rc::downgrade(self);
        find.close.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.close_find();
            }
        });
    }

    /// Shows the bar for the current page and focuses its field.
    pub(super) fn open_find(self: &Rc<Self>) {
        let Some(tab) = self.current().filter(|tab| tab.web_view().is_some()) else {
            return;
        };
        let same = self
            .find
            .tab
            .borrow()
            .upgrade()
            .is_some_and(|current| Rc::ptr_eq(&current, &tab));
        if !same {
            self.end_find();
            self.find.tab.replace(Rc::downgrade(&tab));
        }
        self.find.bar.show();
        self.find.entry.grab_focus();
        self.find.entry.select_region(0, -1);
        if !same && !self.find.entry.text().is_empty() {
            self.find_changed();
        }
    }

    /// Clears highlights and hides the bar without moving focus.
    pub(super) fn end_find(&self) {
        if let Some(view) = self.find.view() {
            view.page.stop_find();
        }
        self.find.tab.replace(Weak::new());
        self.find.result.set((0, 0));
        self.find.show_result();
        self.find.bar.hide();
    }

    pub(super) fn close_find(&self) {
        let view = self.find.view();
        self.end_find();
        if let Some(view) = view {
            view.grab_focus();
        }
    }

    fn find_changed(&self) {
        let Some(view) = self.find.view() else { return };
        let text = self.find.entry.text();
        if text.is_empty() {
            view.page.stop_find();
        } else {
            view.page.find(&text, true, false);
        }
        self.find.result.set((0, 0));
        self.find.show_result();
    }

    pub(super) fn find_step(self: &Rc<Self>, forward: bool) {
        let Some(view) = self.find.view().filter(|_| self.find.bar.is_visible()) else {
            self.open_find();
            return;
        };
        let text = self.find.entry.text();
        if !text.is_empty() {
            view.page.find(&text, forward, true);
        }
    }

    /// Mirrors Chromium's match counter into the bar; called from the CEF poll loop.
    pub(super) fn poll_find(&self) {
        if !self.find.bar.is_visible() {
            return;
        }
        let Some(view) = self.find.view() else {
            self.end_find();
            return;
        };
        let result = view.page.find_result();
        if result != self.find.result.get() {
            self.find.result.set(result);
            self.find.show_result();
        }
    }
}
