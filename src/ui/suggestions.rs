use std::{
    cell::RefCell,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        WindowsAndMessaging::*,
    },
};

use crate::address_suggestions::{Kind, Suggestion};

use super::{
    Event,
    glyph::{self, Glyph},
    paint::{self, Theme, rect},
    post, wide,
};

#[derive(Default)]
struct Rows {
    items: Vec<Suggestion>,
    selected: Option<usize>,
    hovered: Option<usize>,
    preview_first: bool,
    height: i32,
    padding: i32,
    dpi: i32,
    font: HFONT,
    surface: u32,
}

pub(super) struct Panel {
    owner: HWND,
    window: HWND,
    rows: Box<RefCell<Rows>>,
}

impl Panel {
    pub fn new(owner: HWND) -> Self {
        Self {
            owner,
            window: null_mut(),
            rows: Box::default(),
        }
    }

    pub fn is_open(&self) -> bool {
        !self.rows.borrow().items.is_empty() && !self.window.is_null()
    }

    pub fn close(&self) {
        *self.rows.borrow_mut() = Rows::default();
        if !self.window.is_null() {
            unsafe { ShowWindow(self.window, SW_HIDE) };
        }
    }

    #[cfg(feature = "embedded-chromium")]
    pub fn invalidate(&self) {
        if self.is_open() {
            unsafe { InvalidateRect(self.window, null(), 0) };
        }
    }

    pub fn show(
        &mut self,
        anchor: RECT,
        theme: &Theme,
        items: Vec<Suggestion>,
        preview_first: bool,
        surface: u32,
    ) {
        if items.is_empty() || anchor.right <= anchor.left {
            self.close();
            return;
        }
        if self.window.is_null() {
            let class = wide("LumeAddressSuggestions");
            let instance = unsafe { GetModuleHandleW(null()) };
            let definition = WNDCLASSW {
                lpfnWndProc: Some(panel_proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
                ..Default::default()
            };
            unsafe {
                RegisterClassW(&definition);
                self.window = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    class.as_ptr(),
                    null(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    self.owner,
                    null_mut(),
                    instance,
                    (&*self.rows as *const RefCell<Rows>).cast(),
                );
            }
        }
        if self.window.is_null() {
            return;
        }
        *self.rows.borrow_mut() = Rows {
            items,
            selected: None,
            hovered: None,
            preview_first,
            height: theme.s(29),
            padding: theme.s(4),
            dpi: theme.dpi,
            font: theme.search,
            surface,
        };
        self.place(anchor);
    }

    pub fn place(&self, anchor: RECT) {
        if !self.is_open() {
            return;
        }
        let rows = self.rows.borrow();
        let padding = rows.padding;
        let height = rows.items.len() as i32 * rows.height + 2 * padding;
        let width = anchor.right - anchor.left;
        let diameter = 11 * rows.dpi / 96;
        drop(rows);
        unsafe {
            let mut point = POINT {
                x: anchor.left,
                y: anchor.bottom,
            };
            ClientToScreen(self.owner, &mut point);
            SetWindowPos(
                self.window,
                HWND_TOP,
                point.x,
                point.y,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
            );
            let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, diameter, diameter);
            if !region.is_null() {
                let top = CreateRectRgn(0, 0, width, diameter);
                if !top.is_null() {
                    CombineRgn(region, region, top, RGN_OR);
                    DeleteObject(top);
                }
                if SetWindowRgn(self.window, region, 1) == 0 {
                    DeleteObject(region);
                }
            }
            InvalidateRect(self.window, null(), 0);
        }
    }

    pub fn step(&self, forward: bool) {
        let mut rows = self.rows.borrow_mut();
        let len = rows.items.len();
        if len != 0 {
            rows.selected = Some(match (rows.selected, forward) {
                (Some(index), true) => (index + 1) % len,
                (Some(index), false) => (index + len - 1) % len,
                (None, true) => 0,
                (None, false) => len - 1,
            });
            unsafe { InvalidateRect(self.window, null(), 0) };
        }
    }

    pub fn target(&self, index: Option<usize>) -> Option<(Kind, String)> {
        let rows = self.rows.borrow();
        rows.items
            .get(index.or(rows.selected)?)
            .map(|row| (row.kind, row.url.clone()))
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        if !self.window.is_null() && unsafe { IsWindow(self.window) } != 0 {
            unsafe { DestroyWindow(self.window) };
        }
    }
}

unsafe extern "system" fn panel_proc(
    window: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lp as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        if message == WM_MOUSEACTIVATE {
            return MA_NOACTIVATE as LRESULT;
        }
        let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *const RefCell<Rows>;
        if matches!(message, WM_MOUSEMOVE | WM_MOUSELEAVE)
            && let Some(state) = state.as_ref()
            && let Ok(mut rows) = state.try_borrow_mut()
        {
            let y = (lp >> 16) as i16 as i32 - rows.padding;
            let next = if message == WM_MOUSEMOVE && rows.height > 0 && y >= 0 {
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: window,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tracking);
                Some((y / rows.height) as usize).filter(|index| *index < rows.items.len())
            } else {
                None
            };
            if rows.hovered != next {
                rows.hovered = next;
                InvalidateRect(window, null(), 0);
            }
            return 0;
        }
        if let Some(state) = state.as_ref()
            && let Ok(rows) = state.try_borrow()
        {
            match message {
                WM_LBUTTONUP if rows.height > 0 => {
                    let y = (lp >> 16) as i16 as i32 - rows.padding;
                    if y >= 0 {
                        post(
                            GetWindow(window, GW_OWNER),
                            Event::PickSuggestion((y / rows.height) as usize),
                        );
                    }
                    return 0;
                }
                WM_PAINT => {
                    let mut paint = PAINTSTRUCT::default();
                    let dc = BeginPaint(window, &mut paint);
                    let mut bounds = RECT::default();
                    GetClientRect(window, &mut bounds);
                    paint::fill(dc, bounds, rows.surface);
                    let scale = |px| px * rows.dpi / 96;
                    let font = SelectObject(dc, rows.font);
                    SetBkMode(dc, TRANSPARENT as i32);
                    for (index, item) in rows.items.iter().enumerate() {
                        let top = rows.padding + index as i32 * rows.height;
                        let bottom = top + rows.height;
                        let selected = rows.selected.or_else(|| rows.preview_first.then_some(0));
                        if selected == Some(index) || rows.hovered == Some(index) {
                            paint::rounded(
                                dc,
                                rect(scale(4), top, bounds.right - scale(4), bottom),
                                scale(10),
                                0x00504a45,
                                0x00504a45,
                            );
                        }
                        if selected == Some(index) {
                            paint::fill(
                                dc,
                                rect(scale(5), top + scale(7), scale(7), bottom - scale(7)),
                                0x00ffd2bb,
                            );
                        }
                        let icon = match item.kind {
                            Kind::Search => Glyph::Find,
                            Kind::Address | Kind::Shortcut | Kind::StarterSite => Glyph::Globe,
                            Kind::History => Glyph::History,
                            Kind::Bookmark => Glyph::Star,
                            Kind::OpenTab => Glyph::Tab,
                        };
                        let x = scale(18);
                        let y = top + rows.height / 2;
                        if !item
                            .site_icon()
                            .is_some_and(|png| paint::site_icon(dc, &png, x, y, scale(16)))
                        {
                            glyph::draw(dc, icon, x, y, scale(15), 0x00dedada);
                        }
                        let right = bounds.right - scale(12);
                        let badge_width = if item.kind == Kind::OpenTab {
                            scale(105)
                        } else {
                            0
                        };
                        let text_right = (right - badge_width).max(scale(36));
                        let left = scale(34);
                        let title = wide(&item.title);
                        let mut size = SIZE::default();
                        GetTextExtentPoint32W(
                            dc,
                            title.as_ptr(),
                            title.len() as i32 - 1,
                            &mut size,
                        );
                        let title_right =
                            (left + size.cx).min(left + (text_right - left) * 55 / 100);
                        line_text(dc, &title, rect(left, top, title_right, bottom), 0x00f5f2ee);
                        let detail = wide(&format!("· {}", item.detail));
                        line_text(
                            dc,
                            &detail,
                            rect(title_right + scale(7), top, text_right - scale(5), bottom),
                            0x00ffd8bf,
                        );
                        if badge_width != 0 && right - badge_width > left {
                            let badge = rect(
                                right - badge_width,
                                top + scale(4),
                                right,
                                bottom - scale(4),
                            );
                            paint::rounded(dc, badge, scale(9), 0x0047413c, 0x006e6359);
                            line_text(
                                dc,
                                &wide("Switch to tab"),
                                rect(badge.left + scale(10), badge.top, badge.right, badge.bottom),
                                0x00f5f2ee,
                            );
                        }
                    }
                    SelectObject(dc, font);
                    EndPaint(window, &paint);
                    return 0;
                }
                _ => {}
            }
        }
        DefWindowProcW(window, message, wp, lp)
    }
}

unsafe fn line_text(dc: HDC, text: &[u16], mut area: RECT, color: u32) {
    if area.right <= area.left {
        return;
    }
    unsafe {
        SetTextColor(dc, color);
        DrawTextW(
            dc,
            text.as_ptr(),
            -1,
            &mut area,
            DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
    }
}
