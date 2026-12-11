use crate::{chromium, site_permissions};

use super::{
    glyph::Glyph,
    popup::{self, Choice, Row},
    *,
};

const ALLOW: u32 = 1;
const BLOCK: u32 = 2;

impl App {
    /// Asks whether a site may use what it requested. Allow and Block are remembered for the site;
    /// closing the question blocks this request only.
    pub(super) fn ask_permission(&mut self, request: u64) {
        let Some(details) = chromium::permission_request(request) else {
            return;
        };
        let rows = vec![
            Row::item(
                0,
                site_permissions::question(&details.origin, &details.kinds),
                Glyph::Shield,
                "",
            )
            .disabled(true),
            Row::Divider,
            Row::item(ALLOW, "Allow", Glyph::Check, ""),
            Row::item(BLOCK, "Block", Glyph::Close, ""),
        ];
        let anchor = self.layout().address;
        let answer = popup::show(self.window, anchor, rows, 460);
        match answer {
            Some(Choice::Item(ALLOW)) => chromium::answer_permission(request, true, true),
            Some(Choice::Item(BLOCK)) => chromium::answer_permission(request, false, true),
            _ => chromium::answer_permission(request, false, false),
        }
    }
}
