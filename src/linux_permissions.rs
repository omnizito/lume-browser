use super::*;
use crate::{chromium, site_permissions};

const ALLOW: gtk::ResponseType = gtk::ResponseType::Other(1);
const BLOCK: gtk::ResponseType = gtk::ResponseType::Other(2);

impl Browser {
    /// Asks whether a site may use what it requested. Allow and Block are remembered for the site;
    /// closing the question blocks this request only.
    pub(super) fn ask_permission(&self, request: u64) {
        let Some(details) = chromium::permission_request(request) else {
            return;
        };
        let dialog = gtk::MessageDialog::new(
            Some(&self.window),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            gtk::MessageType::Question,
            gtk::ButtonsType::None,
            &site_permissions::question(&details.origin, &details.kinds),
        );
        dialog.set_title("Site permission");
        dialog.add_button("Block", BLOCK);
        dialog.add_button("Allow", ALLOW);
        dialog.set_default_response(BLOCK);
        let response = dialog.run();
        dialog.close();
        match response {
            ALLOW => chromium::answer_permission(request, true, true),
            BLOCK => chromium::answer_permission(request, false, true),
            _ => chromium::answer_permission(request, false, false),
        }
    }

    /// Lists the sites with remembered answers, each with a button that makes it ask again.
    pub(super) fn show_site_permissions(&self) {
        let dialog = gtk::Dialog::with_buttons(
            Some("Site permissions"),
            Some(&self.window),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            &[("Close", gtk::ResponseType::Close)],
        );
        dialog.set_default_size(560, 380);
        dialog.style_context().add_class("downloads-panel");
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        fill_site_permissions(&list);
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_vexpand(true);
        scroll.add(&list);
        dialog.content_area().pack_start(&scroll, true, true, 0);
        dialog.show_all();
        dialog.run();
        dialog.close();
    }
}

fn fill_site_permissions(list: &gtk::ListBox) {
    for row in list.children() {
        list.remove(&row);
    }
    let sites = site_permissions::sites();
    if sites.is_empty() {
        let empty = gtk::Label::new(Some(
            "No site permissions yet. Sites you allow or block appear here.",
        ));
        empty.set_margin_top(24);
        empty.set_margin_bottom(24);
        empty.set_line_wrap(true);
        list.add(&empty);
    }
    for (origin, kinds) in sites {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.set_margin_top(8);
        row.set_margin_bottom(8);
        row.set_margin_start(12);
        row.set_margin_end(12);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let name = gtk::Label::new(Some(&origin));
        name.set_xalign(0.0);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let detail = gtk::Label::new(Some(&site_permissions::summary(&kinds)));
        detail.set_xalign(0.0);
        detail.set_line_wrap(true);
        detail.style_context().add_class("download-status");
        text.add(&name);
        text.add(&detail);
        row.pack_start(&text, true, true, 0);
        let reset = gtk::Button::with_label("Reset");
        reset.set_valign(gtk::Align::Center);
        let list_ref = list.downgrade();
        reset.connect_clicked(move |_| {
            if let Err(error) = site_permissions::reset(&origin) {
                show_error(&format!("{error:#}"));
            }
            if let Some(list) = list_ref.upgrade() {
                fill_site_permissions(&list);
            }
        });
        row.pack_end(&reset, false, false, 0);
        list.add(&row);
    }
    list.show_all();
}
