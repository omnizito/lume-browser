use std::{
    cell::RefCell,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

use super::{
    branding,
    glyph::{self, Glyph},
    paint::{fill, inside, rect, rounded},
    wide,
};

#[derive(Clone)]
pub(super) enum Row {
    Item {
        label: String,
        hint: String,
        icon: Option<Glyph>,
        action: u32,
        enabled: bool,
        submenu: Vec<Row>,
    },
    Divider,
    Zoom(u16),
}

impl Row {
    pub fn item(action: u32, label: impl Into<String>, icon: Glyph, hint: &'static str) -> Self {
        Self::Item {
            action,
            label: label.into(),
            hint: hint.into(),
            icon: Some(icon),
            enabled: true,
            submenu: Vec::new(),
        }
    }

    pub fn submenu(label: impl Into<String>, icon: Glyph, children: Vec<Self>) -> Self {
        Self::Item {
            action: 0,
            label: label.into(),
            hint: String::new(),
            icon: Some(icon),
            enabled: true,
            submenu: children,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        if let Self::Item { enabled, .. } = &mut self {
            *enabled = !disabled;
        }
        self
    }

    fn height(&self) -> i32 {
        match self {
            Self::Divider => 16,
            Self::Zoom(_) => 28,
            _ => 28,
        }
    }

    fn accepts_focus(&self) -> bool {
        matches!(self, Self::Item { enabled: true, .. } | Self::Zoom(_))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Choice {
    Item(u32),
    ZoomOut,
    ZoomReset,
    ZoomIn,
    FullScreen,
}

struct Panel {
    bounds: RECT,
    rows: Vec<Row>,
    selected: Option<usize>,
}

impl Panel {
    fn hit(&self, x: i32, y: i32, dpi: i32) -> Option<usize> {
        if !inside(self.bounds, x, y) {
            return None;
        }
        let mut edge = self.bounds.top + 6 * dpi / 96;
        self.rows.iter().position(|row| {
            let top = edge;
            edge += row.height() * dpi / 96;
            y >= top && y < edge
        })
    }

    fn row_top(&self, index: usize, dpi: i32) -> i32 {
        self.bounds.top
            + 6 * dpi / 96
            + self.rows[..index]
                .iter()
                .map(|row| row.height() * dpi / 96)
                .sum::<i32>()
    }
}

struct Menu {
    root: Panel,
    child: Option<Panel>,
    work: RECT,
    origin: RECT,
    dpi: i32,
    font: HFONT,
    done: bool,
    result: Option<Choice>,
    started: bool,
}

impl Menu {
    fn s(&self, pixels: i32) -> i32 {
        pixels * self.dpi / 96
    }

    fn panel(rows: Vec<Row>, x: i32, y: i32, width: i32, dpi: i32, work: RECT) -> Panel {
        let height = 12 * dpi / 96 + rows.iter().map(|row| row.height() * dpi / 96).sum::<i32>();
        let x = x.clamp(work.left, (work.right - width).max(work.left));
        let y = y.clamp(work.top, (work.bottom - height).max(work.top));
        Panel {
            bounds: rect(x, y, x + width, y + height),
            rows,
            selected: None,
        }
    }

    fn place(&mut self, window: HWND) {
        let mut bounds = self.root.bounds;
        if let Some(child) = &self.child {
            bounds = rect(
                bounds.left.min(child.bounds.left),
                bounds.top.min(child.bounds.top),
                bounds.right.max(child.bounds.right),
                bounds.bottom.max(child.bounds.bottom),
            );
        }
        self.origin = bounds;
        unsafe {
            SetWindowPos(
                window,
                HWND_TOP,
                bounds.left,
                bounds.top,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
            let shape = |panel: &Panel| {
                let area = panel.bounds;
                CreateRoundRectRgn(
                    area.left - bounds.left,
                    area.top - bounds.top,
                    area.right - bounds.left,
                    area.bottom - bounds.top,
                    self.s(19),
                    self.s(19),
                )
            };
            let region = shape(&self.root);
            if !region.is_null() {
                if let Some(child) = &self.child {
                    let extra = shape(child);
                    if !extra.is_null() {
                        CombineRgn(region, region, extra, RGN_OR);
                        DeleteObject(extra);
                    }
                }
                if SetWindowRgn(window, region, 1) == 0 {
                    DeleteObject(region);
                }
            }
            InvalidateRect(window, null(), 0);
        }
    }

    fn select_root(&mut self, index: Option<usize>, open: bool, window: HWND) {
        if self.root.selected == index && (self.child.is_some() || !open) {
            return;
        }
        self.root.selected = index;
        let submenu = index.and_then(|index| match &self.root.rows[index] {
            Row::Item {
                enabled: true,
                submenu,
                ..
            } if open && !submenu.is_empty() => Some((index, submenu.clone())),
            _ => None,
        });
        let had_child = self.child.is_some();
        self.child = submenu.map(|(index, rows)| {
            let width = self.s(264);
            let left = self.root.bounds.left - width + self.s(4);
            let left = if left < self.work.left {
                self.root.bounds.right - self.s(4)
            } else {
                left
            };
            Self::panel(
                rows,
                left,
                self.root.row_top(index, self.dpi) - self.s(6),
                width,
                self.dpi,
                self.work,
            )
        });
        if had_child || self.child.is_some() {
            self.place(window);
        } else {
            unsafe { InvalidateRect(window, null(), 0) };
        }
    }

    fn hover(&mut self, window: HWND, x: i32, y: i32) {
        if let Some(child) = &mut self.child
            && inside(child.bounds, x, y)
        {
            let selected = child.hit(x, y, self.dpi);
            if child.selected != selected {
                child.selected = selected;
                unsafe { InvalidateRect(window, null(), 0) };
            }
        } else if inside(self.root.bounds, x, y) {
            self.select_root(self.root.hit(x, y, self.dpi), true, window);
        }
    }

    fn click(&mut self, window: HWND, x: i32, y: i32) {
        if let Some(child) = &self.child
            && inside(child.bounds, x, y)
        {
            let index = child.hit(x, y, self.dpi);
            if let Some(Row::Item {
                enabled: true,
                action,
                ..
            }) = index.and_then(|i| child.rows.get(i))
            {
                self.complete(Some(Choice::Item(*action)));
            }
            return;
        }
        if !inside(self.root.bounds, x, y) {
            self.complete(None);
            return;
        }
        if let Some(index) = self.root.hit(x, y, self.dpi) {
            match &self.root.rows[index] {
                Row::Item {
                    enabled: true,
                    action,
                    submenu,
                    ..
                } => {
                    if submenu.is_empty() {
                        self.complete(Some(Choice::Item(*action)));
                    } else {
                        self.select_root(Some(index), true, window);
                    }
                }
                Row::Zoom(_) => {
                    let from_right = self.root.bounds.right - x;
                    let choice = if from_right < self.s(46) {
                        Choice::FullScreen
                    } else if from_right < self.s(94) {
                        Choice::ZoomIn
                    } else if from_right < self.s(136) {
                        Choice::ZoomReset
                    } else if from_right < self.s(172) {
                        Choice::ZoomOut
                    } else {
                        return;
                    };
                    self.complete(Some(choice));
                }
                _ => {}
            }
        }
    }

    fn key(&mut self, window: HWND, key: u16) {
        if matches!(key, VK_ESCAPE | VK_LEFT) {
            if self.child.take().is_some() {
                self.place(window);
            } else if key == VK_ESCAPE {
                self.complete(None);
            }
            return;
        }
        let child_active = self.child.is_some();
        let active = self.child.as_mut().unwrap_or(&mut self.root);
        if matches!(key, VK_UP | VK_DOWN | VK_HOME | VK_END) {
            let end = active.rows.len();
            let index = match key {
                VK_HOME => (0..end).find(|i| active.rows[*i].accepts_focus()),
                VK_END => (0..end).rev().find(|i| active.rows[*i].accepts_focus()),
                VK_UP => {
                    let start = active.selected.unwrap_or(0);
                    (1..=end)
                        .map(|offset| (start + end - offset) % end)
                        .find(|i| active.rows[*i].accepts_focus())
                }
                _ => {
                    let start = active.selected.unwrap_or(end - 1);
                    (1..=end)
                        .map(|offset| (start + offset) % end)
                        .find(|i| active.rows[*i].accepts_focus())
                }
            };
            active.selected = index;
            unsafe { InvalidateRect(window, null(), 0) };
        } else if let Some(index) = active.selected
            && matches!(key, VK_RIGHT | VK_RETURN | VK_SPACE)
        {
            match &active.rows[index] {
                Row::Item {
                    enabled: true,
                    submenu,
                    ..
                } if !submenu.is_empty() && !child_active => {
                    self.select_root(Some(index), true, window);
                    self.key(window, VK_HOME);
                }
                Row::Item {
                    action,
                    enabled: true,
                    ..
                } if key != VK_RIGHT => {
                    let action = *action;
                    self.complete(Some(Choice::Item(action)));
                }
                Row::Zoom(_) if key == VK_RIGHT => self.complete(Some(Choice::ZoomIn)),
                Row::Zoom(_) => self.complete(Some(Choice::ZoomReset)),
                _ => {}
            }
        }
    }

    fn complete(&mut self, choice: Option<Choice>) {
        self.result = choice;
        self.done = true;
    }

    fn draw(&self, dc: HDC) {
        let old = unsafe { SelectObject(dc, self.font) };
        for panel in std::iter::once(&self.root).chain(&self.child) {
            let outer = panel.bounds;
            let x = outer.left - self.origin.left;
            let right = outer.right - self.origin.left;
            let top = outer.top - self.origin.top;
            let bottom = outer.bottom - self.origin.top;
            rounded(
                dc,
                rect(x, top, right, bottom),
                self.s(19),
                0x00242422,
                0x00343432,
            );
            for (index, row) in panel.rows.iter().enumerate() {
                let y = panel.row_top(index, self.dpi) - self.origin.top;
                let h = self.s(row.height());
                let center = y + h / 2;
                let hover = panel.selected == Some(index) && row.accepts_focus();
                if hover {
                    rounded(
                        dc,
                        rect(x + self.s(5), y, right - self.s(5), y + h),
                        self.s(10),
                        0x00383836,
                        0x00383836,
                    );
                }
                match row {
                    Row::Divider => {
                        fill(dc, rect(x + 1, center, right - 1, center + 1), 0x0040403e)
                    }
                    Row::Item {
                        label,
                        hint,
                        icon,
                        enabled,
                        submenu,
                        ..
                    } => {
                        let color = if *enabled { 0x00e3e3e3 } else { 0x00757575 };
                        if let Some(icon) = icon {
                            glyph::draw(dc, *icon, x + self.s(28), center, self.s(14), color);
                        }
                        self.text(
                            dc,
                            label,
                            rect(
                                x + self.s(48),
                                y,
                                right - self.s(if hint.is_empty() { 30 } else { 104 }),
                                y + h,
                            ),
                            color,
                            DT_LEFT,
                        );
                        self.text(
                            dc,
                            hint,
                            rect(right - self.s(114), y, right - self.s(22), y + h),
                            if *enabled { 0x00b8b8b8 } else { color },
                            DT_RIGHT,
                        );
                        if !submenu.is_empty() {
                            glyph::draw(
                                dc,
                                Glyph::Arrow,
                                right - self.s(28),
                                center,
                                self.s(12),
                                color,
                            );
                        }
                    }
                    Row::Zoom(percent) => {
                        glyph::draw(
                            dc,
                            Glyph::Zoom,
                            x + self.s(28),
                            center,
                            self.s(14),
                            0x00d0d0d0,
                        );
                        self.text(
                            dc,
                            "Zoom",
                            rect(x + self.s(48), y, right - self.s(170), y + h),
                            0x00e3e3e3,
                            DT_LEFT,
                        );
                        for (offset, icon) in [
                            (158, Glyph::Minus),
                            (78, Glyph::Plus),
                            (27, Glyph::Fullscreen),
                        ] {
                            let cx = right - self.s(offset);
                            rounded(
                                dc,
                                rect(cx - self.s(14), y, cx + self.s(14), y + h),
                                self.s(14),
                                0x002b2b29,
                                0x002b2b29,
                            );
                            glyph::draw(dc, icon, cx, center, self.s(14), 0x00e3e3e3);
                        }
                        self.text(
                            dc,
                            &format!("{percent}%"),
                            rect(right - self.s(142), y, right - self.s(94), y + h),
                            0x00d0d0d0,
                            DT_CENTER,
                        );
                        fill(
                            dc,
                            rect(right - self.s(53), y, right - self.s(53) + 1, y + h),
                            0x0040403e,
                        );
                    }
                }
            }
        }
        unsafe { SelectObject(dc, old) };
    }

    fn text(&self, dc: HDC, value: &str, mut area: RECT, tint: u32, align: u32) {
        let data = wide(value);
        unsafe {
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, tint);
            DrawTextW(
                dc,
                data.as_ptr(),
                -1,
                &mut area,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | align,
            );
        }
    }
}

pub(super) fn choose(window: HWND, area: RECT, options: &[String]) -> Option<usize> {
    let rows = options
        .iter()
        .enumerate()
        .map(|(index, label)| Row::Item {
            label: label.clone(),
            hint: String::new(),
            icon: None,
            action: index as u32,
            enabled: true,
            submenu: Vec::new(),
        })
        .collect();
    match show(window, area, rows, 260) {
        Some(Choice::Item(action)) => Some(action as usize),
        _ => None,
    }
}

pub(super) fn dismiss(owner: HWND) {
    unsafe {
        let captured = GetCapture();
        if !captured.is_null() && GetWindow(captured, GW_OWNER) == owner {
            SendMessageW(captured, WM_CANCELMODE, 0, 0);
        }
    }
}

pub(super) fn show(owner: HWND, anchor: RECT, rows: Vec<Row>, width: i32) -> Option<Choice> {
    show_with_font(owner, anchor, rows, width, None)
}

pub(super) fn show_with_font(
    owner: HWND,
    anchor: RECT,
    rows: Vec<Row>,
    width: i32,
    inherited_font: Option<HFONT>,
) -> Option<Choice> {
    if rows.is_empty() {
        return None;
    }
    unsafe {
        let name = wide("LumeBrowserMenu");
        let instance = GetModuleHandleW(null());
        RegisterClassW(&WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(procedure),
            lpszClassName: name.as_ptr(),
            style: CS_DROPSHADOW,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        });
        let dpi = GetDpiForWindow(owner).max(96) as i32;
        let mut point = POINT {
            x: anchor.right,
            y: anchor.bottom,
        };
        ClientToScreen(owner, &mut point);
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut monitor_info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut monitor_info) == 0 {
            return None;
        }
        let width = width * dpi / 96;
        let root = Menu::panel(
            rows,
            point.x - width,
            point.y,
            width,
            dpi,
            monitor_info.rcWork,
        );
        let font = inherited_font.unwrap_or_else(|| branding::font("Segoe UI", 14 * dpi / 96, 400));
        let menu = RefCell::new(Menu {
            origin: root.bounds,
            root,
            child: None,
            work: monitor_info.rcWork,
            dpi,
            font,
            done: false,
            result: None,
            started: false,
        });
        let position = menu.borrow().origin;
        let previous_focus = GetFocus();
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            name.as_ptr(),
            wide("Menu").as_ptr(),
            WS_POPUP,
            position.left,
            position.top,
            position.right - position.left,
            position.bottom - position.top,
            owner,
            null_mut(),
            instance,
            null(),
        );
        if window.is_null() {
            if inherited_font.is_none() {
                DeleteObject(font);
            }
            return None;
        }
        SetWindowLongPtrW(
            window,
            GWLP_USERDATA,
            (&menu as *const RefCell<Menu>) as isize,
        );
        menu.borrow_mut().place(window);
        ShowWindow(window, SW_SHOW);
        SetActiveWindow(window);
        SetFocus(window);
        SetCapture(window);
        menu.borrow_mut().started = true;
        let mut msg = MSG::default();
        while !menu.borrow().done {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => break,
                0 => {
                    PostQuitMessage(msg.wParam as i32);
                    break;
                }
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        if GetCapture() == window {
            ReleaseCapture();
        }
        let restore = GetFocus() == window;
        DestroyWindow(window);
        if restore && !previous_focus.is_null() && IsWindow(previous_focus) != 0 {
            SetFocus(previous_focus);
        }
        if inherited_font.is_none() {
            DeleteObject(font);
        }
        menu.into_inner().result
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *const RefCell<Menu>;
        if let Some(state) = state.as_ref() {
            if message == WM_ERASEBKGND {
                return 1;
            }
            if message == WM_PAINT {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                if let Ok(menu) = state.try_borrow() {
                    let width = menu.origin.right - menu.origin.left;
                    let height = menu.origin.bottom - menu.origin.top;
                    let buffer = CreateCompatibleDC(dc);
                    let bitmap = CreateCompatibleBitmap(dc, width, height);
                    if buffer.is_null() || bitmap.is_null() {
                        menu.draw(dc);
                    } else {
                        let previous = SelectObject(buffer, bitmap);
                        menu.draw(buffer);
                        BitBlt(dc, 0, 0, width, height, buffer, 0, 0, SRCCOPY);
                        SelectObject(buffer, previous);
                    }
                    if !bitmap.is_null() {
                        DeleteObject(bitmap);
                    }
                    if !buffer.is_null() {
                        DeleteDC(buffer);
                    }
                }
                EndPaint(window, &paint);
                return 0;
            }
            if let Ok(mut menu) = state.try_borrow_mut() {
                let x = menu.origin.left + lp as i16 as i32;
                let y = menu.origin.top + (lp >> 16) as i16 as i32;
                match message {
                    WM_MOUSEMOVE => menu.hover(window, x, y),
                    WM_LBUTTONUP | WM_RBUTTONUP => menu.click(window, x, y),
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                        if !inside(menu.root.bounds, x, y)
                            && !menu
                                .child
                                .as_ref()
                                .is_some_and(|child| inside(child.bounds, x, y))
                        {
                            menu.complete(None);
                        }
                    }
                    WM_KEYDOWN | WM_SYSKEYDOWN => menu.key(window, wp as u16),
                    WM_CAPTURECHANGED | WM_KILLFOCUS | WM_CANCELMODE => {
                        if menu.started {
                            menu.complete(None);
                        }
                    }
                    WM_CLOSE => menu.complete(None),
                    _ => return DefWindowProcW(window, message, wp, lp),
                }
                return 0;
            }
        }
        DefWindowProcW(window, message, wp, lp)
    }
}
