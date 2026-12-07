use super::{App, Tab, branding, settings, wide};
use crate::preferences::{BrowserLayout, Options, Switch};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::*,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::GetFocus,
        WindowsAndMessaging::{DI_NORMAL, DrawIconEx, GetClientRect, HICON, IsZoomed},
    },
};

const FRAME: u32 = rgb(30, 32, 32);
const PANEL: u32 = rgb(37, 39, 39);
const LINE: u32 = rgb(54, 57, 57);
const OMNIBOX: u32 = rgb(51, 53, 53);
const OMNIBOX_FOCUS: u32 = rgb(58, 60, 60);
const TEXT: u32 = rgb(238, 239, 239);
const MUTED: u32 = rgb(191, 194, 194);
const DIM: u32 = rgb(103, 107, 107);
const ACCENT: u32 = rgb(186, 195, 255);
const CHIP: u32 = rgb(65, 69, 89);

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | g << 8 | b << 16
}

pub(super) fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

pub(super) fn inside(area: RECT, x: i32, y: i32) -> bool {
    x >= area.left && x < area.right && y >= area.top && y < area.bottom
}

fn inset(area: RECT, margin: i32) -> RECT {
    rect(
        area.left + margin,
        area.top + margin,
        area.right - margin,
        area.bottom - margin,
    )
}

fn center(area: RECT) -> (i32, i32) {
    ((area.left + area.right) / 2, (area.top + area.bottom) / 2)
}

pub(super) struct TabLayout {
    pub index: usize,
    pub area: RECT,
    pub close: RECT,
}

pub(super) struct Layout {
    pub client: RECT,
    pub body: RECT,
    pub content: RECT,
    pub caption: [RECT; 3],
    pub back: RECT,
    pub forward: RECT,
    pub reload: RECT,
    pub address: RECT,
    pub address_edit: RECT,
    pub shield: RECT,
    pub extensions: RECT,
    pub profile: RECT,
    pub menu: RECT,
    pub tabs: Vec<TabLayout>,
    pub add: RECT,
    pub customize: RECT,
    pub shortcuts: Vec<RECT>,
    pub fullscreen: bool,
    pub dialog: RECT,
    pub dialog_name: RECT,
    pub dialog_url: RECT,
    pub dialog_cancel: RECT,
    pub dialog_ok: RECT,
}

impl Layout {
    pub(super) fn new(
        window: HWND,
        dpi: i32,
        count: usize,
        active: usize,
        shortcut_count: usize,
        options: &Options,
        fullscreen: bool,
    ) -> Self {
        let s = |value| value * dpi / 96;
        let mut client = RECT::default();
        unsafe { GetClientRect(window, &mut client) };
        let w = client.right;
        let h = client.bottom;
        let caption = std::array::from_fn(|i| {
            rect(
                w - s(146) + s(i as i32 * 46),
                0,
                w - s(100) + s(i as i32 * 46),
                s(33),
            )
        });
        let mode = if w < s(690) && options.layout == BrowserLayout::Compact {
            BrowserLayout::Classic
        } else {
            options.layout
        };
        let vertical = mode == BrowserLayout::Vertical;
        let compact = mode == BrowserLayout::Compact
            || (mode == BrowserLayout::Dynamic && count == 1 && w >= s(690));
        let reversed = mode == BrowserLayout::Dynamic && !compact;
        let w_tabs = if compact {
            (w / 4).clamp(s(154), s(294))
        } else {
            (caption[0].left - s(62)).max(s(90))
        };
        let slots = if vertical {
            ((h - s(111)) / s(32)).max(1)
        } else {
            (w_tabs / s(94)).max(1)
        };
        let visible = (slots as usize).min(count);
        let first = active.saturating_sub(visible.saturating_sub(1));
        let tab_width = if vertical {
            s(168)
        } else {
            (w_tabs / visible.max(1) as i32).clamp(s(94), s(201))
        };
        let tabs_y = s(if reversed { 35 } else { 4 });
        let tabs: Vec<_> = (first..count)
            .take(visible)
            .enumerate()
            .map(|(i, index)| {
                let x = s(12) + if vertical { 0 } else { i as i32 * tab_width };
                let y = if vertical {
                    s(68) + i as i32 * s(32)
                } else {
                    tabs_y
                };
                let area = rect(x, y, x + tab_width - s(3), y + s(28));
                let close = rect(area.right - s(24), y + s(1), area.right - s(2), y + s(27));
                TabLayout { index, area, close }
            })
            .collect();
        let add_x = if vertical {
            s(13)
        } else {
            s(14) + tabs.len() as i32 * tab_width
        };
        let add_y = if vertical {
            s(68) + tabs.len() as i32 * s(32)
        } else {
            tabs_y
        };
        let radius = options.enabled(Switch::RoundedFrame);
        let margin = if radius { s(11) } else { 0 };
        let body = if fullscreen {
            client
        } else {
            rect(
                if vertical { s(187) } else { margin },
                s(if compact { 36 } else { 66 }),
                w - margin,
                h - margin,
            )
        };
        let (cx, cy) = center(body);
        let per_row = ((body.right - body.left - s(32)) / s(88)).clamp(1, 8) as usize;
        let rows = shortcut_count.div_ceil(per_row);
        let shortcuts = (0..shortcut_count)
            .map(|i| {
                let row = i / per_row;
                let columns = (shortcut_count - row * per_row).min(per_row) as i32;
                let x = cx - columns * s(88) / 2 + (i % per_row) as i32 * s(88);
                let y = cy - s(32) + row as i32 * s(76) - rows.saturating_sub(1) as i32 * s(38);
                rect(x, y, x + s(88), y + s(78))
            })
            .collect();
        let toolbar_y = if compact || reversed { s(3) } else { s(34) };
        let nav_origin = if compact { add_x + s(24) } else { 0 };
        let actions_right = w - if compact || reversed { s(146) } else { 0 };
        let (mut address_start, mut address_end) = (nav_origin + s(110), actions_right - s(139));
        if options.enabled(Switch::CenterAddress)
            && !compact
            && address_end - address_start > s(696)
        {
            let width = s(696);
            address_start = (w / 2 - width / 2).clamp(address_start, address_end - width);
            address_end = address_start + width;
        }
        let dialog_half = ((body.right - body.left - s(24)) / 2).clamp(0, s(200));
        let dialog = rect(cx - dialog_half, cy - s(111), cx + dialog_half, cy + s(111));
        Self {
            client,
            body,
            content: inset(body, 1),
            caption,
            tabs,
            shortcuts,
            dialog,
            fullscreen,
            back: rect(
                nav_origin + s(13),
                toolbar_y,
                nav_origin + s(43),
                toolbar_y + s(30),
            ),
            forward: rect(
                nav_origin + s(44),
                toolbar_y,
                nav_origin + s(74),
                toolbar_y + s(30),
            ),
            reload: rect(
                nav_origin + s(75),
                toolbar_y,
                nav_origin + s(105),
                toolbar_y + s(30),
            ),
            address: rect(
                address_start,
                toolbar_y + s(1),
                address_end,
                toolbar_y + s(29),
            ),
            address_edit: rect(
                address_start + s(30),
                toolbar_y + s(5),
                address_end - s(11),
                toolbar_y + s(25),
            ),
            shield: rect(
                actions_right - s(134),
                toolbar_y,
                actions_right - s(104),
                toolbar_y + s(30),
            ),
            extensions: rect(
                actions_right - s(103),
                toolbar_y,
                actions_right - s(73),
                toolbar_y + s(30),
            ),
            profile: rect(
                actions_right - s(73),
                toolbar_y,
                actions_right - s(43),
                toolbar_y + s(30),
            ),
            menu: rect(
                actions_right - s(43),
                toolbar_y,
                actions_right - s(13),
                toolbar_y + s(30),
            ),
            add: rect(add_x, add_y, add_x + s(24), add_y + s(28)),
            customize: rect(
                body.right - s(49),
                body.bottom - s(49),
                body.right - s(17),
                body.bottom - s(17),
            ),
            dialog_name: rect(
                dialog.left + s(34),
                dialog.top + s(62),
                dialog.right - s(34),
                dialog.top + s(86),
            ),
            dialog_url: rect(
                dialog.left + s(34),
                dialog.top + s(119),
                dialog.right - s(34),
                dialog.top + s(143),
            ),
            dialog_cancel: rect(
                dialog.right - s(190),
                dialog.bottom - s(52),
                dialog.right - s(108),
                dialog.bottom - s(18),
            ),
            dialog_ok: rect(
                dialog.right - s(97),
                dialog.bottom - s(52),
                dialog.right - s(24),
                dialog.bottom - s(18),
            ),
        }
    }
}

pub(super) struct Theme {
    pub dpi: i32,
    app_icon: HICON,
    pub normal: HFONT,
    pub(super) tab: HFONT,
    pub(super) heading: HFONT,
    pub(super) bold: HFONT,
}

thread_local! {
    static EDIT_BRUSHES: EditBrushes = EditBrushes(
        [OMNIBOX, OMNIBOX_FOCUS, settings::SEARCH_FIELD].map(|color| unsafe { CreateSolidBrush(color) }),
    );
}

struct EditBrushes([HBRUSH; 3]);

impl Drop for EditBrushes {
    fn drop(&mut self) {
        for brush in self.0 {
            unsafe { DeleteObject(brush) };
        }
    }
}

pub(super) fn edit_color(dc: HDC, settings_field: bool, address_focused: bool) -> HBRUSH {
    let (brush, color) = if settings_field {
        (2, settings::SEARCH_FIELD)
    } else if address_focused {
        (1, OMNIBOX_FOCUS)
    } else {
        (0, OMNIBOX)
    };
    unsafe {
        SetTextColor(dc, TEXT);
        SetBkColor(dc, color);
    }
    EDIT_BRUSHES.with(|brushes| brushes.0[brush])
}

impl Theme {
    pub(super) fn new(window: HWND) -> Self {
        let dpi = unsafe { GetDpiForWindow(window) }.max(96) as i32;
        let font = |height, weight| branding::font(height * dpi / 96, weight);
        Self {
            dpi,
            app_icon: branding::icon(16 * dpi / 96),
            normal: font(14, 400),
            tab: font(12, 400),
            heading: font(21, 700),
            bold: font(14, 700),
        }
    }

    pub(super) fn s(&self, value: i32) -> i32 {
        value * self.dpi / 96
    }

    pub(super) fn paint(&self, app: &App) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(app.window, &mut ps);
            let layout = app.layout();
            let tab = &app.tabs[app.active];
            let w = layout.client.right;
            let h = layout.client.bottom;
            if w > 0 && h > 0 && tab.page.is_none() {
                let buffer = CreateCompatibleDC(dc);
                let bitmap = CreateCompatibleBitmap(dc, w, h);
                if buffer.is_null() || bitmap.is_null() {
                    self.draw(dc, app, &layout, tab);
                } else {
                    let old = SelectObject(buffer, bitmap);
                    self.draw(buffer, app, &layout, tab);
                    BitBlt(dc, 0, 0, w, h, buffer, 0, 0, SRCCOPY);
                    SelectObject(buffer, old);
                }
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                if !buffer.is_null() {
                    DeleteDC(buffer);
                }
            } else if w > 0 && h > 0 {
                self.draw(dc, app, &layout, tab);
            }
            EndPaint(app.window, &ps);
        }
    }

    fn draw(&self, dc: HDC, app: &App, layout: &Layout, tab: &Tab) {
        let s = |value| self.s(value);
        fill(dc, layout.client, FRAME);
        rounded(
            dc,
            layout.body,
            if app.preferences.options.enabled(Switch::RoundedFrame) {
                s(18)
            } else {
                0
            },
            if tab.settings {
                settings::BACKGROUND
            } else {
                PANEL
            },
            LINE,
        );
        if layout.fullscreen {
            return;
        }
        for item in &layout.tabs {
            let active = item.index == app.active;
            let current = &app.tabs[item.index];
            if active {
                rounded(dc, item.area, s(15), OMNIBOX, OMNIBOX);
            } else if item.index.abs_diff(app.active) > 1 {
                let edge = item.area.right + s(1);
                fill(dc, rect(edge, s(10), edge + 1, s(26)), DIM);
            }
            let x = item.area.left + s(14);
            let y = center(item.area).1;
            let tint = if active { TEXT } else { MUTED };
            if current.is_blank() || current.settings {
                self.brand_icon(dc, x, y);
            } else {
                self.circle(dc, x, y, 6, if active { OMNIBOX } else { FRAME }, MUTED);
                self.icon(dc, x, y, &[(-5, -1), (-1, -3), (3, 0), (2, 5)], MUTED);
            }
            self.text(
                dc,
                &current.title,
                rect(
                    item.area.left + s(28),
                    item.area.top,
                    item.close.left - s(3),
                    item.area.bottom,
                ),
                tint,
                self.tab,
                DT_LEFT,
            );
            if active {
                let (x, y) = center(item.close);
                self.cross(dc, x, y, 3, tint);
            }
        }
        self.plus(dc, center(layout.add), MUTED);
        self.window_controls(dc, app, layout);
        self.toolbar(dc, app, layout, tab);
        if tab.settings {
            settings::View::new(app, layout.body).draw(dc, app);
        } else if tab.is_blank() {
            self.new_tab(dc, app, layout);
            if app.editing_shortcut {
                self.shortcut_dialog(dc, layout);
            }
        }
    }

    fn window_controls(&self, dc: HDC, app: &App, layout: &Layout) {
        for (index, (&area, &opacity)) in
            layout.caption.iter().zip(&app.caption_opacity).enumerate()
        {
            if opacity == 0 {
                continue;
            }
            let hover = if index == 2 {
                rgb(232, 17, 35)
            } else {
                rgb(55, 57, 57)
            };
            fill(dc, area, blend(FRAME, hover, opacity));
        }
        let (x, y) = center(layout.caption[0]);
        self.icon(dc, x, y, &[(-5, 0), (5, 0)], MUTED);
        let (x, y) = center(layout.caption[1]);
        if unsafe { IsZoomed(app.window) } != 0 {
            self.icon(
                dc,
                x,
                y,
                &[(-2, -3), (-2, -6), (6, -6), (6, 2), (3, 2)],
                TEXT,
            );
            self.icon(
                dc,
                x,
                y,
                &[(-5, -3), (3, -3), (3, 5), (-5, 5), (-5, -3)],
                TEXT,
            );
        } else {
            self.icon(
                dc,
                x,
                y,
                &[(-4, -4), (5, -4), (5, 5), (-4, 5), (-4, -4)],
                TEXT,
            );
        }
        let (x, y) = center(layout.caption[2]);
        self.cross(dc, x, y, 5, TEXT);
    }

    fn toolbar(&self, dc: HDC, app: &App, layout: &Layout, tab: &Tab) {
        let s = |value| self.s(value);
        let mut back = windows::core::BOOL(0);
        let mut forward = windows::core::BOOL(0);
        if let Some(page) = &tab.page {
            unsafe {
                let _ = page.web.CanGoBack(&mut back);
                let _ = page.web.CanGoForward(&mut forward);
            }
        }
        let (x, y) = center(layout.back);
        self.icon(
            dc,
            x,
            y,
            &[(0, -5), (-5, 0), (0, 5), (-5, 0), (6, 0)],
            if back.as_bool() { MUTED } else { DIM },
        );
        let (x, y) = center(layout.forward);
        self.icon(
            dc,
            x,
            y,
            &[(0, -5), (5, 0), (0, 5), (5, 0), (-6, 0)],
            if forward.as_bool() { MUTED } else { DIM },
        );
        let (x, y) = center(layout.reload);
        self.icon(
            dc,
            x,
            y,
            &[
                (5, -2),
                (3, -5),
                (-2, -6),
                (-6, -3),
                (-6, 2),
                (-2, 6),
                (3, 5),
                (5, 2),
            ],
            MUTED,
        );
        self.icon(dc, x, y, &[(6, -6), (6, -1), (1, -1)], MUTED);

        let focused = unsafe { GetFocus() } == app.address;
        let field = if focused { OMNIBOX_FOCUS } else { OMNIBOX };
        if focused {
            rounded(dc, inset(layout.address, -s(1)), s(19), ACCENT, ACCENT);
        }
        rounded(
            dc,
            layout.address,
            s(17),
            field,
            if focused { ACCENT } else { field },
        );
        if app.preferences.options.enabled(Switch::Progress)
            && tab
                .page
                .as_ref()
                .is_some_and(|page| page.state.loading.get())
        {
            let left = layout.address.left + s(7);
            fill(
                dc,
                rect(
                    left,
                    layout.address.bottom - s(2),
                    left + (layout.address.right - left) / 5,
                    layout.address.bottom - s(1),
                ),
                ACCENT,
            );
        }
        let x = layout.address.left + s(14);
        let y = center(layout.address).1;
        self.circle(
            dc,
            x - s(1),
            y - s(1),
            if tab.is_blank() { 4 } else { 6 },
            field,
            MUTED,
        );
        if tab.is_blank() {
            self.icon(dc, x, y, &[(2, 2), (6, 6)], MUTED);
        } else {
            self.icon(dc, x - s(1), y - s(1), &[(0, 0), (0, 4)], MUTED);
            fill(dc, rect(x - s(1), y - s(4), x - s(1) + 1, y - s(3)), MUTED);
        }

        self.protection(dc, layout.shield, tab);
        let (x, y) = center(layout.extensions);
        self.icon(
            dc,
            x,
            y,
            &[
                (-7, -5),
                (-2, -5),
                (-2, -7),
                (0, -8),
                (2, -7),
                (2, -5),
                (6, -5),
                (6, -2),
                (8, -1),
                (8, 1),
                (6, 2),
                (6, 6),
                (-7, 6),
                (-7, 2),
                (-5, 2),
                (-4, 0),
                (-5, -2),
                (-7, -2),
                (-7, -5),
            ],
            MUTED,
        );
        let (x, y) = center(layout.profile);
        self.circle(dc, x, y, 7, FRAME, MUTED);
        self.circle(dc, x, y - s(2), 2, FRAME, MUTED);
        self.icon(dc, x, y, &[(-4, 4), (-2, 2), (2, 2), (4, 4)], MUTED);
        let (x, y) = center(layout.menu);
        for offset in [-5, 0, 5] {
            self.circle(dc, x, y + s(offset), 1, MUTED, MUTED);
        }
    }

    fn protection(&self, dc: HDC, area: RECT, tab: &Tab) {
        let (x, y) = center(area);
        let count = tab.page.as_ref().map_or(0, |page| page.state.blocked.get());
        let color = if !tab.protection {
            DIM
        } else if count == 0 {
            rgb(255, 202, 25)
        } else {
            rgb(171, 29, 34)
        };
        let points = [
            (0, -8),
            (7, -5),
            (7, 2),
            (5, 5),
            (0, 8),
            (-5, 5),
            (-7, 2),
            (-7, -5),
        ];
        let points = self.points(x, y, &points);
        unsafe {
            let brush = CreateSolidBrush(color);
            let pen = CreatePen(PS_SOLID, 1, color);
            let old_brush = SelectObject(dc, brush);
            let old_pen = SelectObject(dc, pen);
            Polygon(dc, points.as_ptr(), points.len() as i32);
            SelectObject(dc, old_brush);
            SelectObject(dc, old_pen);
            DeleteObject(brush);
            DeleteObject(pen);
        }
        self.icon(
            dc,
            x,
            y,
            &[(-2, 4), (-2, -4), (3, -4), (3, -1), (-2, -1)],
            if count == 0 && tab.protection {
                FRAME
            } else {
                TEXT
            },
        );
    }

    fn new_tab(&self, dc: HDC, app: &App, layout: &Layout) {
        let s = |value| self.s(value);
        for (index, area) in layout.shortcuts.iter().enumerate() {
            let x = center(*area).0;
            let y = area.top + s(23);
            let tile = rect(x - s(23), y - s(23), x + s(23), y + s(23));
            rounded(dc, tile, s(16), CHIP, CHIP);
            let title = if let Some(link) = app.shortcuts.entries.get(index) {
                let initial: String = link
                    .name
                    .chars()
                    .take(1)
                    .flat_map(char::to_uppercase)
                    .collect();
                self.text(dc, &initial, tile, TEXT, self.heading, DT_CENTER);
                link.name.as_str()
            } else {
                self.plus(dc, (x, y), TEXT);
                "Add shortcut"
            };
            self.text(
                dc,
                title,
                rect(
                    area.left - s(7),
                    area.top + s(57),
                    area.right + s(7),
                    area.bottom + s(5),
                ),
                TEXT,
                self.normal,
                DT_CENTER,
            );
        }
        let (x, y) = center(layout.customize);
        rounded(dc, layout.customize, s(32), CHIP, CHIP);
        self.icon(
            dc,
            x,
            y,
            &[(-6, 6), (-6, 2), (3, -7), (7, -3), (-2, 6), (-6, 6)],
            TEXT,
        );
        self.icon(dc, x, y, &[(1, -5), (5, -1)], TEXT);
    }

    fn shortcut_dialog(&self, dc: HDC, layout: &Layout) {
        let s = |value| self.s(value);
        let area = layout.dialog;
        rounded(dc, area, s(24), FRAME, LINE);
        self.text(
            dc,
            "Add shortcut",
            rect(
                area.left + s(25),
                area.top + s(10),
                area.right - s(25),
                area.top + s(42),
            ),
            TEXT,
            self.heading,
            DT_LEFT,
        );
        for (field, label) in [(layout.dialog_name, "Name"), (layout.dialog_url, "URL")] {
            rounded(
                dc,
                rect(
                    field.left - s(8),
                    field.top - s(4),
                    field.right + s(8),
                    field.bottom + s(4),
                ),
                s(8),
                OMNIBOX,
                LINE,
            );
            self.text(
                dc,
                label,
                rect(
                    field.left - s(8),
                    field.top - s(23),
                    field.right,
                    field.top - s(5),
                ),
                MUTED,
                self.tab,
                DT_LEFT,
            );
        }
        rounded(dc, layout.dialog_cancel, s(34), FRAME, DIM);
        self.text(
            dc,
            "Cancel",
            layout.dialog_cancel,
            ACCENT,
            self.normal,
            DT_CENTER,
        );
        rounded(dc, layout.dialog_ok, s(34), ACCENT, ACCENT);
        self.text(dc, "Done", layout.dialog_ok, CHIP, self.bold, DT_CENTER);
    }

    pub(super) fn text(
        &self,
        dc: HDC,
        value: &str,
        mut area: RECT,
        color: u32,
        font: HFONT,
        align: u32,
    ) {
        let value = wide(value);
        unsafe {
            let old = SelectObject(dc, font);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, color);
            DrawTextW(
                dc,
                value.as_ptr(),
                -1,
                &mut area,
                align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(dc, old);
        }
    }

    fn points(&self, x: i32, y: i32, points: &[(i32, i32)]) -> Vec<POINT> {
        points
            .iter()
            .map(|&(dx, dy)| POINT {
                x: x + self.s(dx),
                y: y + self.s(dy),
            })
            .collect()
    }

    fn icon(&self, dc: HDC, x: i32, y: i32, points: &[(i32, i32)], color: u32) {
        let points = self.points(x, y, points);
        unsafe {
            let pen = CreatePen(PS_SOLID, self.s(1).max(1), color);
            let old = SelectObject(dc, pen);
            Polyline(dc, points.as_ptr(), points.len() as i32);
            SelectObject(dc, old);
            DeleteObject(pen);
        }
    }

    fn brand_icon(&self, dc: HDC, x: i32, y: i32) {
        let size = self.s(16);
        unsafe {
            DrawIconEx(
                dc,
                x - size / 2,
                y - size / 2,
                self.app_icon,
                size,
                size,
                0,
                std::ptr::null_mut(),
                DI_NORMAL,
            )
        };
    }

    fn circle(&self, dc: HDC, x: i32, y: i32, radius: i32, base: u32, line: u32) {
        let r = self.s(radius);
        rounded(
            dc,
            rect(x - r, y - r, x + r + 1, y + r + 1),
            r * 2 + 1,
            base,
            line,
        );
    }

    fn cross(&self, dc: HDC, x: i32, y: i32, size: i32, color: u32) {
        self.icon(dc, x, y, &[(-size, -size), (size, size)], color);
        self.icon(dc, x, y, &[(-size, size), (size, -size)], color);
    }

    fn plus(&self, dc: HDC, (x, y): (i32, i32), color: u32) {
        self.icon(dc, x, y, &[(-5, 0), (6, 0)], color);
        self.icon(dc, x, y, &[(0, -5), (0, 6)], color);
    }
}

fn blend(base: u32, hover: u32, opacity: u8) -> u32 {
    let alpha = u32::from(opacity);
    let channel = |shift: u32| -> u32 {
        let base = (base >> shift) & 255u32;
        let hover = (hover >> shift) & 255u32;
        (base * (255 - alpha) + hover * alpha + 127) / 255
    };
    rgb(channel(0), channel(8), channel(16))
}

impl Drop for Theme {
    fn drop(&mut self) {
        unsafe {
            for object in [self.normal, self.tab, self.heading, self.bold] {
                DeleteObject(object);
            }
        }
    }
}

pub(super) fn fill(dc: HDC, area: RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, &area, brush);
        DeleteObject(brush);
    }
}

pub(super) fn rounded(dc: HDC, area: RECT, radius: i32, base: u32, line: u32) {
    unsafe {
        let brush = CreateSolidBrush(base);
        let pen = CreatePen(PS_SOLID, 1, line);
        let old_brush = SelectObject(dc, brush);
        let old_pen = SelectObject(dc, pen);
        RoundRect(
            dc,
            area.left,
            area.top,
            area.right,
            area.bottom,
            radius,
            radius,
        );
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        DeleteObject(pen);
        DeleteObject(brush);
    }
}
