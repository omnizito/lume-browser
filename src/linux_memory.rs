use std::time::Duration;

use super::*;
use crate::{chromium::HeapSample, memory};

struct Row {
    tab: Rc<Tab>,
    primary: Option<HeapSample>,
    secondary: Option<HeapSample>,
}

impl Row {
    fn heap(&self) -> memory::TabHeap {
        memory::TabHeap {
            primary: self.primary.as_ref().and_then(HeapSample::bytes),
            secondary: self.secondary.as_ref().and_then(HeapSample::bytes),
        }
    }
}

impl Browser {
    pub(super) fn show_memory_panel(self: &Rc<Self>) {
        let dialog = gtk::Dialog::with_buttons(
            Some("Memory panel"),
            Some(&self.window),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            &[("Close", gtk::ResponseType::Close)],
        );
        dialog.style_context().add_class("lume");
        dialog.style_context().add_class("memory-panel");
        dialog.set_default_size(565, 420);
        let content = dialog.content_area();
        content.set_spacing(12);
        content.set_border_width(16);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let total = gtk::Label::new(None);
        total.style_context().add_class("memory-total");
        total.set_halign(gtk::Align::Start);
        header.pack_start(&total, true, true, 0);
        let refresh = gtk::Button::with_label("Refresh");
        header.pack_end(&refresh, false, false, 0);
        content.pack_start(&header, false, false, 0);
        let note = gtk::Label::new(Some(&format!(
            "{} {} {}",
            memory::RESIDENT_NOTE,
            memory::HEAP_NOTE,
            memory::SUSPENSION_NOTE
        )));
        note.style_context().add_class("memory-note");
        note.set_line_wrap(true);
        note.set_xalign(0.0);
        content.pack_start(&note, false, false, 0);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.add(&list);
        content.pack_start(&scroll, true, true, 0);
        let browser = Rc::downgrade(self);
        let list_ref = list.downgrade();
        let total_ref = total.downgrade();
        refresh.connect_clicked(move |button| {
            if let (Some(browser), Some(list), Some(total)) =
                (browser.upgrade(), list_ref.upgrade(), total_ref.upgrade())
            {
                browser.refresh_memory_panel(&list, &total, button);
            }
        });
        dialog.connect_response(|dialog, _| {
            // The dialog owns the panel widgets and is no longer used after this response.
            unsafe { dialog.destroy() };
        });
        dialog.show_all();
        self.refresh_memory_panel(&list, &total, &refresh);
    }

    fn refresh_memory_panel(
        self: &Rc<Self>,
        list: &gtk::ListBox,
        total: &gtk::Label,
        refresh: &gtk::Button,
    ) {
        refresh.set_sensitive(false);
        let samples: Vec<_> = self
            .tabs
            .borrow()
            .iter()
            .filter_map(|tab| {
                if tab.settings
                    || (tab.view.borrow().is_none()
                        && tab
                            .saved
                            .borrow()
                            .as_ref()
                            .is_none_or(|saved| saved.url.is_empty()))
                {
                    return None;
                }
                Some(Row {
                    tab: Rc::clone(tab),
                    primary: tab.web_view().and_then(|view| view.page.sample_heap()),
                    secondary: tab
                        .split
                        .borrow()
                        .as_ref()
                        .and_then(|view| view.page.sample_heap()),
                })
            })
            .collect();
        let browser = Rc::downgrade(self);
        let list = list.downgrade();
        let total = total.downgrade();
        let refresh = refresh.downgrade();
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            let (Some(browser), Some(list), Some(total), Some(refresh)) = (
                browser.upgrade(),
                list.upgrade(),
                total.upgrade(),
                refresh.upgrade(),
            ) else {
                return;
            };
            for child in list.children() {
                list.remove(&child);
            }
            total.set_text(&memory::process_summary());
            refresh.set_sensitive(true);
            let mut rows: Vec<_> = samples.iter().map(|row| (&row.tab, row.heap())).collect();
            rows.sort_by_key(|(tab, heap)| {
                std::cmp::Reverse((tab.view.borrow().is_some(), heap.largest()))
            });
            if rows.is_empty() {
                list.add(&gtk::Label::new(Some("No web pages in this window.")));
            }
            let active = browser.current();
            for (tab, heap) in rows {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                row.set_margin_start(10);
                row.set_margin_end(10);
                row.set_margin_top(5);
                row.set_margin_bottom(5);
                let name = gtk::Label::new(Some(&tab.label.text()));
                name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                name.set_xalign(0.0);
                row.pack_start(&name, true, true, 0);
                let loaded = tab.view.borrow().is_some();
                let bytes = if loaded {
                    heap.label()
                } else {
                    "Unloaded".into()
                };
                let size = gtk::Label::new(Some(&bytes));
                size.set_width_chars(17);
                row.pack_start(&size, false, false, 0);
                let is_active = active
                    .as_ref()
                    .is_some_and(|active| Rc::ptr_eq(active, tab));
                let suspend = gtk::Button::with_label(if is_active { "Active" } else { "Suspend" });
                suspend.set_sensitive(loaded && !is_active);
                let tab = Rc::downgrade(tab);
                let browser = Rc::downgrade(&browser);
                let refresh = refresh.downgrade();
                suspend.connect_clicked(move |button| {
                    if let (Some(browser), Some(tab)) = (browser.upgrade(), tab.upgrade()) {
                        browser.suspend_tab(&tab);
                        button.set_sensitive(false);
                        if let Some(refresh) = refresh.upgrade() {
                            refresh.emit_clicked();
                        }
                    }
                });
                row.pack_end(&suspend, false, false, 0);
                list.add(&row);
            }
            list.show_all();
        });
    }

    pub(super) fn suspend_tab(&self, tab: &Rc<Tab>) {
        if self
            .current()
            .is_some_and(|active| Rc::ptr_eq(&active, tab))
        {
            return;
        }
        let saved = tab.snapshot();
        if saved.url.is_empty() {
            return;
        }
        let Some(view) = tab.view.take() else {
            return;
        };
        tab.saved.replace(Some(saved));
        if let Some(split) = tab.split.take() {
            let widget = split.widget.clone();
            drop(split);
            tab.split_box.remove(&widget);
        }
        tab.split_box.hide();
        tab.split_url.take();
        let widget = view.widget.clone();
        drop(view);
        tab.page.remove(&widget);
        tab.ready.set(false);
        tab.blocked.set(0);
    }
}
