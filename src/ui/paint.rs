use super::{
    App, Tab, branding,
    glyph::{self, Glyph},
    settings, wide, window_text,
};
use crate::preferences::{BrowserLayout, Options, Switch};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::{Gdi::*, GdiPlus::*},
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::GetFocus,
        Shell::SHCreateMemStream,
        WindowsAndMessaging::{
            DI_NORMAL, DrawIconEx, GetClientRect, GetPropW, HICON, IsZoomed, RemovePropW, SetPropW,
        },
    },
};

pub(super) const FRAME: u32 = rgb(30, 32, 32);
const PANEL: u32 = rgb(37, 39, 39);
pub(super) const LINE: u32 = rgb(54, 57, 57);
const OMNIBOX: u32 = rgb(51, 53, 53);
pub(super) const OMNIBOX_FOCUS: u32 = rgb(58, 60, 60);
const TEXT: u32 = rgb(238, 239, 239);
const MUTED: u32 = rgb(191, 194, 194);
const DIM: u32 = rgb(103, 107, 107);
const ACCENT: u32 = rgb(186, 195, 255);
const CHIP: u32 = rgb(65, 69, 89);

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | g << 8 | b << 16
}

pub(super) fn from_rgb(color: u32) -> u32 {
    rgb(color >> 16, (color >> 8) & 255, color & 255)
}

const WALLPAPER_COLOR: windows_sys::core::PCWSTR = windows_sys::w!("LumeWallpaperColor");

pub(super) fn set_wallpaper_color(window: HWND, color: Option<u32>) {
    unsafe {
        if let Some(color) = color {
            SetPropW(window, WALLPAPER_COLOR, (color as usize + 1) as _);
        } else {
            RemovePropW(window, WALLPAPER_COLOR);
        }
    }
}

pub(super) fn wallpaper_color(window: HWND) -> Option<u32> {
    (unsafe { GetPropW(window, WALLPAPER_COLOR) } as usize)
        .checked_sub(1)
        .map(|color| color as u32)
}

pub(super) fn chrome_tint(base: u32, color: Option<u32>, strength: u32) -> u32 {
    from_rgb(crate::customize::tint(from_rgb(base), color, strength))
}

pub(super) fn address_surface(window: HWND, focused: bool) -> u32 {
    chrome_tint(
        if focused { OMNIBOX_FOCUS } else { OMNIBOX },
        wallpaper_color(window),
        26,
    )
}

pub(super) struct Raster {
    stream: *mut std::ffi::c_void,
    image: *mut GpImage,
    width: i32,
    height: i32,
}

impl Raster {
    pub fn dominant_color(&self) -> Option<u32> {
        let size = crate::customize::WALLPAPER_SAMPLE;
        unsafe {
            let mut image = std::ptr::null_mut();
            if GdipGetImageThumbnail(
                self.image,
                size as u32,
                size as u32,
                &mut image,
                0,
                std::ptr::null_mut(),
            ) != Ok
            {
                return None;
            }
            let color = crate::customize::dominant_color((0..size).flat_map(|y| {
                (0..size).filter_map(move |x| {
                    let mut argb = 0u32;
                    if GdipBitmapGetPixel(image.cast(), x, y, &mut argb) != Ok {
                        return None;
                    }
                    let [a, r, g, b] = argb.to_be_bytes();
                    Some([r, g, b, a])
                })
            }));
            GdipDisposeImage(image);
            color
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if !glyph::renderer_ready() {
            return None;
        }
        unsafe {
            let stream = SHCreateMemStream(bytes.as_ptr(), u32::try_from(bytes.len()).ok()?);
            if stream.is_null() {
                return None;
            }
            let mut raster = Self {
                stream,
                image: std::ptr::null_mut(),
                width: 0,
                height: 0,
            };
            let mut width = 0;
            let mut height = 0;
            if GdipLoadImageFromStream(stream, &mut raster.image) != Ok
                || GdipGetImageWidth(raster.image, &mut width) != Ok
                || GdipGetImageHeight(raster.image, &mut height) != Ok
                || !(1..=8192).contains(&width)
                || !(1..=8192).contains(&height)
                || width * height > 32_000_000
            {
                return None;
            }
            raster.width = width as i32;
            raster.height = height as i32;
            Some(raster)
        }
    }

    fn draw(&self, dc: HDC, x: i32, y: i32, width: i32, height: i32) -> bool {
        unsafe {
            let mut graphics = std::ptr::null_mut();
            if GdipCreateFromHDC(dc, &mut graphics) != Ok {
                return false;
            }
            GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
            let drawn = GdipDrawImageRectI(graphics, self.image, x, y, width, height) == Ok;
            GdipDeleteGraphics(graphics);
            drawn
        }
    }

    fn cover(&self, dc: HDC, area: RECT, radius: i32) {
        let w = area.right - area.left;
        let h = area.bottom - area.top;
        if w <= 2 || h <= 2 {
            return;
        }
        let scale =
            (f64::from(w) / f64::from(self.width)).max(f64::from(h) / f64::from(self.height));
        let iw = (f64::from(self.width) * scale).ceil() as i32;
        let ih = (f64::from(self.height) * scale).ceil() as i32;
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return;
            }
            let region = CreateRoundRectRgn(
                area.left,
                area.top,
                area.right,
                area.bottom,
                radius * 2,
                radius * 2,
            );
            if !region.is_null() {
                ExtSelectClipRgn(dc, region, RGN_AND);
                self.draw(
                    dc,
                    area.left + (w - iw) / 2,
                    area.top + (h - ih) / 2,
                    iw,
                    ih,
                );
                DeleteObject(region);
            }
            RestoreDC(dc, saved);
        }
    }
}

impl Drop for Raster {
    fn drop(&mut self) {
        unsafe {
            if !self.image.is_null() {
                GdipDisposeImage(self.image);
            }
            let vtable = *self
                .stream
                .cast::<*const windows_sys::core::IUnknown_Vtbl>();
            ((*vtable).Release)(self.stream);
        }
    }
}

pub(super) fn site_icon(dc: HDC, png: &[u8], x: i32, y: i32, size: i32) -> bool {
    Raster::from_bytes(png).is_some_and(|image| {
        let longest = image.width.max(image.height);
        let w = (size * image.width / longest).max(1);
        let h = (size * image.height / longest).max(1);
        image.draw(dc, x - w / 2, y - h / 2, w, h)
    })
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
    /// Speaker that mutes the tab; drawn only while it plays sound or is muted.
    pub sound: RECT,
    pub pinned: bool,
    top_hit_end: i32,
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
    /// Star at the right end of the address field.
    pub star: RECT,
    /// Zoom level left of the star; shown only when the page is not at 100%.
    pub zoom: RECT,
    /// Strip under the toolbar with bookmarks; empty while hidden.
    pub bookmarks_bar: RECT,
    pub bookmark_items: Vec<RECT>,
    /// Button listing the bookmarks that do not fit; empty when all fit.
    pub bookmarks_more: RECT,
    pub shield: RECT,
    pub extensions: RECT,
    pub profile: RECT,
    pub menu: RECT,
    pub tabs: Vec<TabLayout>,
    pub add: RECT,
    pub customize: RECT,
    pub home: RECT,
    pub customization: RECT,
    pub shortcuts: Vec<RECT>,
    pub fullscreen: bool,
    pub dialog: RECT,
    pub dialog_name: RECT,
    pub dialog_url: RECT,
    pub dialog_cancel: RECT,
    pub dialog_ok: RECT,
    /// Strip under the page that holds the find controls; empty while the bar is closed.
    pub find: RECT,
    pub find_field: RECT,
    pub find_prev: RECT,
    pub find_next: RECT,
    pub find_close: RECT,
}

impl Layout {
    pub(super) fn toolbar_buttons(&self) -> [RECT; 7] {
        [
            self.back,
            self.forward,
            self.reload,
            self.shield,
            self.extensions,
            self.profile,
            self.menu,
        ]
    }

    pub(super) fn tab_at(&self, x: i32, y: i32) -> Option<&TabLayout> {
        self.tabs.iter().find(|tab| {
            inside(tab.area, x, y)
                || (y >= 0 && y < tab.top_hit_end && x >= tab.area.left && x < tab.area.right)
        })
    }

    pub(super) fn new(
        window: HWND,
        dpi: i32,
        count: usize,
        // Pinned tabs come first and are drawn narrow.
        pinned: usize,
        active: usize,
        shortcut_count: usize,
        options: &Options,
        fullscreen: bool,
        customization_open: bool,
        find_open: bool,
        // Width of each bookmark label in pixels, when the bookmarks bar is shown.
        bookmarks: Option<&[i32]>,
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
        // In a horizontal strip pinned tabs keep a narrow slot each and stay visible.
        let narrow = if vertical { 0 } else { pinned.min(count) };
        let pin_width = s(42);
        let pinned_span = narrow as i32 * pin_width;
        let slots = if vertical {
            ((h - s(111)) / s(32)).max(1)
        } else {
            ((w_tabs - pinned_span) / s(94)).max(1)
        };
        let visible = (slots as usize).min(count - narrow);
        let first = narrow
            + active
                .saturating_sub(narrow)
                .saturating_sub(visible.saturating_sub(1));
        let tab_width = if vertical {
            s(168)
        } else {
            ((w_tabs - pinned_span) / visible.max(1) as i32).clamp(s(94), s(201))
        };
        let tabs_y = s(if reversed { 35 } else { 4 });
        let top_hit_end = |y| {
            if vertical {
                0
            } else if reversed {
                s(3)
            } else {
                y
            }
        };
        let mut tabs: Vec<_> = (0..narrow)
            .map(|index| {
                let x = s(12) + index as i32 * pin_width;
                let area = rect(x, tabs_y, x + pin_width - s(3), tabs_y + s(28));
                TabLayout {
                    index,
                    area,
                    close: RECT::default(),
                    sound: RECT::default(),
                    pinned: true,
                    top_hit_end: top_hit_end(tabs_y),
                }
            })
            .collect();
        tabs.extend((first..count).take(visible).enumerate().map(|(i, index)| {
            let x = s(12) + pinned_span + if vertical { 0 } else { i as i32 * tab_width };
            let y = if vertical {
                s(68) + i as i32 * s(32)
            } else {
                tabs_y
            };
            let area = rect(x, y, x + tab_width - s(3), y + s(28));
            let close = rect(area.right - s(24), y + s(1), area.right - s(2), y + s(27));
            TabLayout {
                index,
                area,
                close,
                sound: rect(close.left - s(22), y + s(1), close.left, y + s(27)),
                pinned: index < pinned,
                top_hit_end: top_hit_end(y),
            }
        }));
        let add_x = if vertical {
            s(13)
        } else {
            s(14) + pinned_span + (tabs.len() - narrow) as i32 * tab_width
        };
        let add_y = if vertical {
            s(68) + (tabs.len() - narrow) as i32 * s(32)
        } else {
            tabs_y
        };
        let radius = options.enabled(Switch::RoundedFrame);
        let margin = if radius { s(11) } else { 0 };
        let mut body = if fullscreen {
            client
        } else {
            rect(
                if vertical { s(187) } else { margin },
                s(if compact { 36 } else { 66 }),
                w - margin,
                h - margin,
            )
        };
        let (mut bookmarks_bar, mut bookmark_items, mut bookmarks_more) =
            (RECT::default(), Vec::new(), RECT::default());
        if let Some(labels) = bookmarks.filter(|_| !fullscreen) {
            bookmarks_bar = rect(body.left, body.top - s(2), body.right, body.top + s(28));
            body.top += s(30);
            let end = bookmarks_bar.right - s(36);
            let mut x = bookmarks_bar.left + s(4);
            for &label in labels {
                let width = (s(37) + label).clamp(s(56), s(180));
                if x + width > end {
                    bookmarks_more = rect(
                        end + s(4),
                        bookmarks_bar.top + s(2),
                        end + s(32),
                        bookmarks_bar.bottom - s(2),
                    );
                    break;
                }
                bookmark_items.push(rect(
                    x,
                    bookmarks_bar.top + s(2),
                    x + width,
                    bookmarks_bar.bottom - s(2),
                ));
                x += width + s(2);
            }
        }
        let mut home = body;
        let customization = if customization_open {
            let width = ((body.right - body.left) * 2 / 3).min(s(318));
            home.right -= width + s(8);
            rect(home.right + s(8), body.top, body.right, body.bottom)
        } else {
            RECT::default()
        };
        let (cx, cy) = center(home);
        let per_row = ((home.right - home.left - s(16)) / s(88)).clamp(1, 8) as usize;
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
        let (dx, dy) = center(body);
        let dialog_half = ((body.right - body.left - s(24)) / 2).clamp(0, s(200));
        let dialog = rect(dx - dialog_half, dy - s(111), dx + dialog_half, dy + s(111));
        let mut content = inset(body, 1);
        let (mut find, mut find_field, mut find_prev, mut find_next, mut find_close) =
            Default::default();
        if find_open {
            let top = (body.bottom - s(44)).max(body.top);
            find = rect(body.left, top, body.right, body.bottom);
            content.bottom = top;
            let (y0, y1) = (top + s(7), body.bottom - s(7));
            let left = body.left + s(14);
            let width = (body.right - body.left - s(14 + 3 * 30 + 24)).clamp(s(80), s(320));
            find_field = rect(left, y0, left + width, y1);
            find_prev = rect(find_field.right + s(8), y0, find_field.right + s(38), y1);
            find_next = rect(find_prev.right, y0, find_prev.right + s(30), y1);
            find_close = rect(find_next.right, y0, find_next.right + s(30), y1);
        }
        Self {
            client,
            body,
            home,
            customization,
            content,
            find,
            find_field,
            find_prev,
            find_next,
            find_close,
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
            star: rect(
                address_end - s(34),
                toolbar_y + s(1),
                address_end - s(6),
                toolbar_y + s(29),
            ),
            zoom: rect(
                address_end - s(88),
                toolbar_y + s(4),
                address_end - s(36),
                toolbar_y + s(26),
            ),
            bookmarks_bar,
            bookmark_items,
            bookmarks_more,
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
                home.right - s(49),
                home.bottom - s(49),
                home.right - s(17),
                home.bottom - s(17),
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
    pub(super) search: HFONT,
    search_line_height: i32,
    pub(super) tab: HFONT,
    tab_line_height: i32,
    pub(super) heading: HFONT,
    pub(super) settings_title: HFONT,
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

pub(super) fn edit_color(
    dc: HDC,
    window: HWND,
    settings_field: bool,
    address: bool,
    address_focused: bool,
) -> HBRUSH {
    if address && wallpaper_color(window).is_some() {
        let color = address_surface(window, address_focused);
        unsafe {
            SetTextColor(dc, TEXT);
            SetBkColor(dc, color);
            SetDCBrushColor(dc, color);
            return GetStockObject(DC_BRUSH).cast();
        }
    }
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
        let font = |height, weight| branding::font("Segoe UI", height * dpi / 96, weight);
        let search = font(14, 400);
        let tab = font(13, 500);
        Self {
            dpi,
            app_icon: branding::icon(16 * dpi / 96),
            normal: font(14, 400),
            search,
            search_line_height: measure_line_height(window, search, 19 * dpi / 96),
            tab,
            tab_line_height: measure_line_height(window, tab, 16 * dpi / 96),
            heading: branding::font("Inter", 22 * dpi / 96, 700),
            settings_title: font(22, 500),
            bold: font(14, 600),
        }
    }

    pub(super) fn s(&self, value: i32) -> i32 {
        value * self.dpi / 96
    }

    /// Width of alue in pixels when drawn in the tab font.
    pub(super) fn text_width(&self, value: &str) -> i32 {
        let value = wide(value);
        let mut size = windows_sys::Win32::Foundation::SIZE::default();
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return value.len() as i32 * self.s(7);
            }
            let old = SelectObject(dc, self.tab);
            GetTextExtentPoint32W(dc, value.as_ptr(), value.len() as i32 - 1, &mut size);
            SelectObject(dc, old);
            DeleteDC(dc);
        }
        size.cx
    }

    pub(super) fn address_edit_rect(&self, field: RECT) -> RECT {
        self.edit_rect(field, 30, 38, self.search_line_height)
    }

    pub(super) fn settings_search_rect(&self, field: RECT) -> RECT {
        self.edit_rect(field, 40, 12, self.tab_line_height)
    }

    /// Leaves room on the right of the find field for the match counter.
    pub(super) fn find_edit_rect(&self, field: RECT) -> RECT {
        self.edit_rect(field, 14, 82, self.tab_line_height)
    }

    fn find_bar(&self, dc: HDC, app: &App, layout: &Layout) {
        let s = |value| self.s(value);
        let field = layout.find_field;
        rounded(dc, field, s(18), settings::SEARCH_FIELD, LINE);
        let query = !window_text(app.find_edit).is_empty();
        let (total, active) = app.find_result;
        let status = if !query {
            String::new()
        } else if total == 0 {
            "No results".to_string()
        } else if active == 0 {
            format!("{total} matches")
        } else {
            format!("{active}/{total}")
        };
        self.text(
            dc,
            &status,
            rect(
                field.right - s(80),
                field.top,
                field.right - s(12),
                field.bottom,
            ),
            MUTED,
            self.tab,
            DT_RIGHT,
        );
        let tint = if query && total > 0 { TEXT } else { MUTED };
        let (x, y) = center(layout.find_prev);
        self.icon(dc, x, y, &[(-4, 2), (0, -2), (4, 2)], tint);
        let (x, y) = center(layout.find_next);
        self.icon(dc, x, y, &[(-4, -2), (0, 2), (4, -2)], tint);
        let (x, y) = center(layout.find_close);
        self.cross(dc, x, y, 3, MUTED);
    }

    fn edit_rect(&self, field: RECT, left: i32, right: i32, font_height: i32) -> RECT {
        let field_height = (field.bottom - field.top).max(0);
        let line_height = font_height.min(field_height);
        let top = field.top + (field_height - line_height) / 2;
        rect(
            field.left + self.s(left),
            top,
            field.right - self.s(right),
            top + line_height,
        )
    }

    pub(super) fn paint(&self, app: &App) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(app.window, &mut ps);
            let layout = app.layout();
            let tab = &app.tabs[app.active];
            let dirty = ps.rcPaint;
            let w = dirty.right - dirty.left;
            let h = dirty.bottom - dirty.top;
            if w > 0 && h > 0 {
                let buffer = CreateCompatibleDC(dc);
                let bitmap = CreateCompatibleBitmap(dc, layout.client.right, layout.client.bottom);
                if buffer.is_null() || bitmap.is_null() {
                    self.draw(dc, app, &layout, tab);
                } else {
                    let old = SelectObject(buffer, bitmap);
                    IntersectClipRect(buffer, dirty.left, dirty.top, dirty.right, dirty.bottom);
                    self.draw(buffer, app, &layout, tab);
                    BitBlt(
                        dc, dirty.left, dirty.top, w, h, buffer, dirty.left, dirty.top, SRCCOPY,
                    );
                    SelectObject(buffer, old);
                }
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                if !buffer.is_null() {
                    DeleteDC(buffer);
                }
            }
            EndPaint(app.window, &ps);
        }
    }

    fn draw(&self, dc: HDC, app: &App, layout: &Layout, tab: &Tab) {
        let s = |value| self.s(value);
        let color = wallpaper_color(app.window);
        let frame = chrome_tint(FRAME, color, 33);
        fill(dc, layout.client, frame);
        if !tab.is_blank() {
            smooth_frame(
                dc,
                layout.body,
                self.frame_radius(app, layout),
                if tab.settings {
                    settings::BACKGROUND
                } else {
                    PANEL
                },
                LINE,
            );
        }
        if layout.fullscreen {
            return;
        }
        for item in &layout.tabs {
            let active = item.index == app.active;
            let current = &app.tabs[item.index];
            let hovered = app.hovered_tab == Some(current.id);
            let opacity = app.tab_open_opacity(current.id);
            let surface = if active || hovered {
                let mut face = item.area;
                if hovered {
                    face.bottom -= s(1);
                }
                let shade = rgb(19, 20, 20);
                if hovered {
                    rounded(dc, item.area, s(18), shade, shade);
                }
                let surface = blend(
                    frame,
                    if active && hovered {
                        chrome_tint(rgb(62, 65, 66), color, 29)
                    } else {
                        chrome_tint(OMNIBOX, color, 32)
                    },
                    opacity,
                );
                rounded(dc, face, s(18), surface, surface);
                surface
            } else {
                frame
            };
            let x = item.area.left + s(14);
            let rise = (s(3) * i32::from(255 - opacity) + 127) / 255;
            let y = center(item.area).1 + rise;
            let tint = blend(
                surface,
                if active || hovered { TEXT } else { MUTED },
                opacity,
            );
            let x = if item.close.right == 0 {
                center(item.area).0
            } else {
                x
            };
            let icon = (!current.is_blank() && !current.settings)
                .then(|| crate::site_icons::for_url(&current.url))
                .flatten();
            if current.is_blank() || current.settings {
                self.brand_icon(dc, x, y);
            } else if !icon.is_some_and(|icon| site_icon(dc, &icon, x, y, s(16))) {
                glyph::draw(dc, Glyph::Globe, x, y, s(14), tint);
            }
            let sound = App::tab_sound(current);
            if item.close.right == 0 {
                // A narrow pinned tab shows only its icon, with a small speaker badge.
                if let Some(muted) = sound {
                    let glyph = if muted { Glyph::Muted } else { Glyph::Volume };
                    glyph::draw(dc, glyph, x + s(9), y + s(7), s(10), tint);
                }
                continue;
            }
            let mut title_end = item.close.left - s(3);
            if let Some(muted) = sound {
                let (sx, sy) = center(item.sound);
                let glyph = if muted { Glyph::Muted } else { Glyph::Volume };
                glyph::draw(dc, glyph, sx, sy + rise, s(14), tint);
                title_end = item.sound.left - s(2);
            }
            if item.pinned {
                let (px, py) = (item.area.left + s(4), item.area.top + s(5));
                glyph::draw(dc, Glyph::Pin, px + s(3), py + s(3), s(9), MUTED);
            }
            self.text(
                dc,
                &current.title,
                rect(
                    item.area.left + s(28),
                    item.area.top + rise,
                    title_end,
                    item.area.bottom + rise,
                ),
                tint,
                self.tab,
                DT_LEFT,
            );
            if active {
                let (x, y) = center(item.close);
                self.cross(dc, x, y + rise, 3, tint);
            }
        }
        self.plus(dc, center(layout.add), MUTED);
        self.window_controls(dc, app, layout);
        self.toolbar(dc, app, layout, tab);
        if layout.bookmarks_bar.bottom > layout.bookmarks_bar.top {
            self.bookmarks_bar(dc, app, layout);
        }
        if layout.find.bottom > layout.find.top {
            self.find_bar(dc, app, layout);
        }
        if tab.settings {
            settings::View::new(app, layout.body).draw(dc, app);
        } else if tab.is_blank() {
            if unsafe { RectVisible(dc, &layout.home) } != 0 {
                self.new_tab(dc, app, layout);
            }
            if unsafe { RectVisible(dc, &layout.customization) } != 0 {
                super::customize_panel::Panel::new(app, layout.customization).draw(dc, app);
            }
            if app.editing_shortcut {
                self.shortcut_dialog(dc, layout);
            }
        }
    }

    pub(super) fn frame_radius(&self, app: &App, layout: &Layout) -> i32 {
        if !layout.fullscreen && app.preferences.options.enabled(Switch::RoundedFrame) {
            self.s(15)
                .min((layout.body.right - layout.body.left) / 2)
                .min((layout.body.bottom - layout.body.top) / 2)
                .max(0)
        } else {
            0
        }
    }

    fn window_controls(&self, dc: HDC, app: &App, layout: &Layout) {
        let frame = chrome_tint(FRAME, wallpaper_color(app.window), 33);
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
            fill(dc, area, blend(frame, hover, opacity));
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
        if let Some(index) = app.hovered_toolbar_button {
            let surface = inset(layout.toolbar_buttons()[index], s(3));
            let mut shadow = inset(surface, -s(1));
            shadow.top += s(1);
            shadow.bottom += s(2);
            let outer_shade = blend(FRAME, rgb(9, 10, 10), 80);
            rounded(dc, shadow, s(11), outer_shade, outer_shade);
            let shade = rgb(19, 20, 20);
            let inner = rect(
                surface.left,
                surface.top + s(2),
                surface.right,
                surface.bottom + s(2),
            );
            rounded(dc, inner, s(9), shade, shade);
            let tint = rgb(51, 54, 54);
            rounded(dc, surface, s(9), tint, tint);
        }

        let back = tab.page.as_ref().is_some_and(super::Page::can_go_back);
        let forward = tab.page.as_ref().is_some_and(super::Page::can_go_forward);
        for (area, icon, enabled) in [
            (layout.back, Glyph::Back, back),
            (layout.forward, Glyph::Forward, forward),
            (layout.reload, Glyph::Reload, true),
        ] {
            let (x, y) = center(area);
            glyph::draw(dc, icon, x, y, s(16), if enabled { TEXT } else { DIM });
        }

        let focused = unsafe { GetFocus() } == app.address;
        let field = address_surface(app.window, focused);
        let joined = focused && app.suggestions.is_open();
        let outline = if focused && !joined {
            chrome_tint(rgb(70, 73, 73), wallpaper_color(app.window), 29)
        } else {
            field
        };
        rounded(dc, layout.address, s(18), field, outline);
        if joined {
            let area = layout.address;
            fill(
                dc,
                rect(area.left, area.bottom - s(9), area.right, area.bottom),
                field,
            );
        }
        if app.preferences.options.enabled(Switch::Progress)
            && tab
                .page
                .as_ref()
                .is_some_and(|page| page.state.loading.get())
        {
            let left = layout.address.left + s(12);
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
        let x = layout.address.left + s(15);
        let y = center(layout.address).1;
        let address_icon = if tab.is_blank() {
            Glyph::Find
        } else {
            Glyph::Info
        };
        let icon = app
            .inline_address
            .completion
            .as_ref()
            .and_then(|completion| crate::site_icons::for_url(&completion.source_url));
        if !icon.is_some_and(|icon| site_icon(dc, &icon, x, y, s(16))) {
            glyph::draw(dc, address_icon, x, y, s(14), MUTED);
        }

        if !app.private && crate::address::web_url(&tab.url).is_some() && !tab.settings {
            let (x, y) = center(layout.star);
            let (color, size) = if app.is_bookmarked(&tab.url) {
                (rgb(255, 202, 25), s(16))
            } else {
                (MUTED, s(15))
            };
            glyph::draw(dc, Glyph::Star, x, y, size, color);
        }
        if let Some(percent) = app.zoom_percent() {
            let chip = layout.zoom;
            let tint = rgb(51, 54, 54);
            rounded(dc, chip, s(11), tint, tint);
            self.text(dc, &format!("{percent}%"), chip, TEXT, self.tab, DT_CENTER);
        }
        self.protection(dc, layout.shield, tab);
        for (area, icon) in [
            (layout.extensions, Glyph::Extensions),
            (layout.profile, Glyph::Profile),
            (layout.menu, Glyph::Menu),
        ] {
            let (x, y) = center(area);
            glyph::draw(dc, icon, x, y, s(16), MUTED);
        }
    }

    fn bookmarks_bar(&self, dc: HDC, app: &App, layout: &Layout) {
        let s = |value| self.s(value);
        if app.bookmarks.is_empty() {
            let bar = layout.bookmarks_bar;
            self.text(
                dc,
                "Press Ctrl+D or click the star to add bookmarks here",
                rect(bar.left + s(14), bar.top, bar.right, bar.bottom),
                DIM,
                self.tab,
                DT_LEFT,
            );
            return;
        }
        for (index, (area, (label, item))) in layout
            .bookmark_items
            .iter()
            .zip(app.bar_items())
            .enumerate()
        {
            if app.hovered_bookmark == Some(index) {
                let tint = rgb(51, 54, 54);
                rounded(dc, *area, s(12), tint, tint);
            }
            let (x, y) = (area.left + s(14), center(*area).1);
            match item {
                super::extras::BarItem::Bookmark(bookmark) => {
                    let icon = crate::site_icons::for_url(&app.bookmarks[bookmark].url);
                    if !icon.is_some_and(|icon| site_icon(dc, &icon, x, y, s(14))) {
                        glyph::draw(dc, Glyph::Globe, x, y, s(13), MUTED);
                    }
                }
                super::extras::BarItem::Folder(_) => {
                    glyph::draw(dc, Glyph::Folder, x, y, s(14), MUTED);
                }
            }
            self.text(
                dc,
                &label,
                rect(area.left + s(27), area.top, area.right - s(8), area.bottom),
                TEXT,
                self.tab,
                DT_LEFT,
            );
        }
        if layout.bookmarks_more.right > layout.bookmarks_more.left {
            let (x, y) = center(layout.bookmarks_more);
            glyph::draw(dc, Glyph::ChevronDown, x, y, s(14), MUTED);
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
            rgb(255, 131, 117)
        };
        glyph::draw(dc, Glyph::Shield, x, y, self.s(17), color);
    }

    fn new_tab(&self, dc: HDC, app: &App, layout: &Layout) {
        let s = |value| self.s(value);
        let appearance = &app.preferences.options.new_tab;
        let light = !app.private && super::customize_panel::is_light(appearance.mode);
        let accent = from_rgb(appearance.accent());
        let text = if light { rgb(32, 35, 44) } else { TEXT };
        let neutral = if light { rgb(245, 246, 250) } else { PANEL };
        let surface = if app.private {
            PANEL
        } else {
            blend(neutral, accent, if appearance.color == 0 { 0 } else { 23 })
        };
        let chip = if app.private || (!light && appearance.color == 0) {
            CHIP
        } else {
            blend(surface, accent, if light { 112 } else { 78 })
        };
        let radius = self.frame_radius(app, layout);
        smooth_frame(dc, layout.home, radius, surface, LINE);
        if let Some(wallpaper) = &app.wallpaper {
            wallpaper.cover(dc, inset(layout.home, 1), radius.saturating_sub(1));
        }
        for (index, area) in layout.shortcuts.iter().enumerate() {
            let x = center(*area).0;
            let y = area.top + s(23);
            let tile = rect(x - s(23), y - s(23), x + s(23), y + s(23));
            rounded(dc, tile, s(16), chip, chip);
            let title = if let Some(link) = app.home_shortcuts().get(index) {
                let initial: String = link
                    .name
                    .chars()
                    .take(1)
                    .flat_map(char::to_uppercase)
                    .collect();
                self.text(dc, &initial, tile, text, self.heading, DT_CENTER);
                link.name.as_str()
            } else {
                self.plus(dc, (x, y), text);
                "Add shortcut"
            };
            let label = rect(
                area.left - s(7),
                area.top + s(57),
                area.right + s(7),
                area.bottom + s(5),
            );
            if app.wallpaper.is_some() {
                rounded(dc, label, s(12), surface, surface);
            }
            self.text(dc, title, label, text, self.normal, DT_CENTER);
        }
        if !app.private {
            let (x, y) = center(layout.customize);
            rounded(dc, layout.customize, s(32), chip, chip);
            glyph::draw(dc, Glyph::Edit, x, y, s(18), text);
        }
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

    fn icon(&self, dc: HDC, x: i32, y: i32, points: &[(i32, i32)], color: u32) {
        let scale = self.dpi as f32 / 96.0;
        glyph::stroke(dc, (x, y), scale, scale * 1.4, color, &[points]);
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

    fn cross(&self, dc: HDC, x: i32, y: i32, size: i32, color: u32) {
        glyph::draw(dc, Glyph::Close, x, y, self.s(size * 2 + 4), color);
    }

    fn plus(&self, dc: HDC, (x, y): (i32, i32), color: u32) {
        glyph::draw(dc, Glyph::Plus, x, y, self.s(17), color);
    }
}

pub(super) fn search_focus_outline(base: u32, opacity: u8) -> u32 {
    blend(base, ACCENT, opacity)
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
            for object in [
                self.normal,
                self.search,
                self.tab,
                self.heading,
                self.settings_title,
                self.bold,
            ] {
                DeleteObject(object);
            }
        }
    }
}

fn measure_line_height(window: HWND, font: HFONT, fallback: i32) -> i32 {
    let mut metrics = TEXTMETRICW::default();
    unsafe {
        let dc = GetDC(window);
        if !dc.is_null() {
            let old = SelectObject(dc, font);
            GetTextMetricsW(dc, &mut metrics);
            SelectObject(dc, old);
            ReleaseDC(window, dc);
        }
    }
    if metrics.tmHeight > 0 {
        metrics.tmHeight
    } else {
        fallback
    }
}

pub(super) fn fill(dc: HDC, area: RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, &area, brush);
        DeleteObject(brush);
    }
}

pub(super) fn rounded(dc: HDC, area: RECT, diameter: i32, base: u32, line: u32) {
    smooth_frame(dc, area, diameter / 2, base, line);
}

fn rounded_gdi(dc: HDC, area: RECT, diameter: i32, base: u32, line: u32) {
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
            diameter,
            diameter,
        );
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        DeleteObject(pen);
        DeleteObject(brush);
    }
}

fn smooth_frame(dc: HDC, area: RECT, radius: i32, base: u32, border: u32) {
    let width = area.right - area.left;
    let height = area.bottom - area.top;
    if width <= 0 || height <= 0 {
        return;
    }
    let radius = radius.min(width / 2).min(height / 2);
    if radius < 2 {
        fill(dc, area, border);
        if base != border && width > 2 && height > 2 {
            fill(dc, inset(area, 1), base);
        }
        return;
    }

    unsafe {
        let mut graphics = std::ptr::null_mut();
        if !glyph::renderer_ready() || GdipCreateFromHDC(dc, &mut graphics) != Ok {
            rounded_gdi(dc, area, radius * 2, base, border);
            return;
        }
        GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
        let layers = [(area, radius, border), (inset(area, 1), radius - 1, base)];
        for &(area, radius, color) in &layers[..if base == border { 1 } else { 2 }] {
            let mut path = std::ptr::null_mut();
            if GdipCreatePath(FillModeWinding, &mut path) != Ok {
                continue;
            }
            let diameter = (radius * 2) as f32;
            let left = area.left as f32;
            let right = area.right as f32 - diameter;
            let top = area.top as f32;
            let bottom = area.bottom as f32 - diameter;
            for (x, y, angle) in [
                (left, top, 180.0),
                (right, top, 270.0),
                (right, bottom, 0.0),
                (left, bottom, 90.0),
            ] {
                GdipAddPathArc(path, x, y, diameter, diameter, angle, 90.0);
            }
            GdipClosePathFigure(path);
            let mut brush = std::ptr::null_mut();
            if GdipCreateSolidFill(glyph::argb(color), &mut brush) == Ok {
                GdipFillPath(graphics, brush.cast(), path);
                GdipDeleteBrush(brush.cast());
            }
            GdipDeletePath(path);
        }
        GdipDeleteGraphics(graphics);
    }
}
