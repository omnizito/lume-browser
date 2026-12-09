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
    height: i32,
    dpi: i32,
    font: HFONT,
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

    pub fn show(&mut self, anchor: RECT, theme: &Theme, items: Vec<Suggestion>) {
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
            height: theme.s(42),
            dpi: theme.dpi,
            font: theme.normal,
        };
        self.place(anchor);
    }

    pub fn place(&self, anchor: RECT) {
        if !self.is_open() {
            return;
        }
        let rows = self.rows.borrow();
        let height = rows.items.len() as i32 * rows.height;
        drop(rows);
        unsafe {
            let mut point = POINT {
                x: anchor.left,
                y: anchor.bottom + 3,
            };
            ClientToScreen(self.owner, &mut point);
            SetWindowPos(
                self.window,
                HWND_TOP,
                point.x,
                point.y,
                anchor.right - anchor.left,
                height,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
            );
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

    pub fn target(&self, index: Option<usize>) -> Option<String> {
        let rows = self.rows.borrow();
        rows.items
            .get(index.or(rows.selected)?)
            .map(|row| row.url.clone())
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
            let y = (lp >> 16) as i16 as i32;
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
                    let y = (lp >> 16) as i16 as i32;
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
                    paint::fill(dc, bounds, 0x00343434);
                    let scale = |px| px * rows.dpi / 96;
                    for (index, item) in rows.items.iter().enumerate() {
                        let top = index as i32 * rows.height;
                        if rows.selected == Some(index) || rows.hovered == Some(index) {
                            paint::fill(
                                dc,
                                rect(0, top, bounds.right, top + rows.height),
                                0x004b4440,
                            );
                        }
                        let icon = match item.kind {
                            Kind::Search => Glyph::Find,
                            Kind::Address | Kind::Shortcut => Glyph::Globe,
                            Kind::History => Glyph::History,
                            Kind::Bookmark => Glyph::Star,
                        };
                        glyph::draw(
                            dc,
                            icon,
                            scale(18),
                            top + rows.height / 2,
                            scale(15),
                            0x00dedada,
                        );
                        let font = SelectObject(dc, rows.font);
                        SetBkMode(dc, TRANSPARENT as i32);
                        let middle = top + rows.height / 2;
                        for (value, color, mut area) in [
                            (
                                &item.title,
                                0x00f5f2ee,
                                rect(scale(34), top, bounds.right - scale(9), middle + scale(3)),
                            ),
                            (
                                &item.detail,
                                0x00dbc9bd,
                                rect(
                                    scale(34),
                                    middle,
                                    bounds.right - scale(9),
                                    top + rows.height,
                                ),
                            ),
                        ] {
                            SetTextColor(dc, color);
                            let text = wide(value);
                            DrawTextW(
                                dc,
                                text.as_ptr(),
                                -1,
                                &mut area,
                                DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );
                        }
                        SelectObject(dc, font);
                    }
                    EndPaint(window, &paint);
                    return 0;
                }
                _ => {}
            }
        }
        DefWindowProcW(window, message, wp, lp)
    }
}
