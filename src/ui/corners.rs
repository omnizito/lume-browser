use std::{cell::Cell, ptr::null_mut};

use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, SIZE},
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::*,
};

use super::{
    paint::{FRAME, LINE},
    wide,
};

pub(super) struct Corners {
    windows: [HWND; 4],
    radius: Cell<i32>,
    position: Cell<Option<[i32; 4]>>,
}

impl Corners {
    pub fn new(parent: HWND) -> Option<Self> {
        let class = wide("STATIC");
        let mut corners = Self {
            windows: [null_mut(); 4],
            radius: Cell::new(0),
            position: Cell::new(None),
        };
        for window in &mut corners.windows {
            *window = unsafe {
                CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
                    class.as_ptr(),
                    std::ptr::null(),
                    WS_CHILD,
                    0,
                    0,
                    0,
                    0,
                    parent,
                    null_mut(),
                    null_mut(),
                    std::ptr::null(),
                )
            };
            if window.is_null() {
                return None;
            }
        }
        Some(corners)
    }

    pub fn hide(&self) {
        if self.position.take().is_some() {
            for window in self.windows {
                unsafe { ShowWindow(window, SW_HIDE) };
            }
        }
    }

    pub fn raise(&self) {
        if self.position.get().is_some() {
            for window in self.windows {
                unsafe {
                    SetWindowPos(
                        window,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    )
                };
            }
        }
    }

    pub fn show(&self, area: RECT, radius: i32) -> bool {
        if self.radius.get() != radius {
            self.hide();
            if !self.render(radius) {
                return false;
            }
            self.radius.set(radius);
        }
        let position = [
            area.left,
            area.top,
            area.right - radius,
            area.bottom - radius,
        ];
        if self.position.get() == Some(position) {
            return true;
        }
        let [left, top, right, bottom] = position;
        self.position.set(Some(position));
        for (window, (x, y)) in self.windows.into_iter().zip([
            (left, top),
            (right, top),
            (left, bottom),
            (right, bottom),
        ]) {
            unsafe {
                SetWindowPos(
                    window,
                    HWND_TOP,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        true
    }

    fn render(&self, radius: i32) -> bool {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: radius,
                biHeight: -radius,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return false;
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return false;
            }
            let previous = SelectObject(dc, bitmap);
            let pixels =
                std::slice::from_raw_parts_mut(bits.cast::<u32>(), (radius * radius) as usize);
            let size = SIZE {
                cx: radius,
                cy: radius,
            };
            let source = POINT::default();
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let success = self.windows.iter().enumerate().all(|(index, window)| {
                for y in 0..radius {
                    for x in 0..radius {
                        let u = if index % 2 == 0 { x } else { radius - 1 - x };
                        let v = if index < 2 { y } else { radius - 1 - y };
                        pixels[(y * radius + x) as usize] = corner_pixel(u, v, radius);
                    }
                }
                UpdateLayeredWindow(
                    *window,
                    null_mut(),
                    std::ptr::null(),
                    &size,
                    dc,
                    &source,
                    0,
                    &blend,
                    ULW_ALPHA,
                ) != 0
            });
            SelectObject(dc, previous);
            DeleteObject(bitmap);
            DeleteDC(dc);
            success
        }
    }
}

impl Drop for Corners {
    fn drop(&mut self) {
        for window in self.windows.into_iter().filter(|window| !window.is_null()) {
            unsafe { DestroyWindow(window) };
        }
    }
}

fn corner_pixel(x: i32, y: i32, radius: i32) -> u32 {
    // Supersample the curve. Pixels blend over the live page without capturing its contents.
    let mut frame = 0;
    let mut border = 0;
    let inner_squared = (radius * 8).pow(2);
    let outer_squared = ((radius + 1) * 8).pow(2);
    for dy in [1, 3, 5, 7] {
        for dx in [1, 3, 5, 7] {
            let distance = ((radius - x) * 8 - dx).pow(2) + ((radius - y) * 8 - dy).pow(2);
            if distance >= outer_squared {
                frame += 1;
            } else if distance >= inner_squared {
                border += 1;
            }
        }
    }
    let channel =
        |shift: u32| (((FRAME >> shift) & 255) * frame + ((LINE >> shift) & 255) * border + 8) / 16;
    let alpha = ((frame + border) * 255 + 8) / 16;
    (alpha << 24) | (channel(0) << 16) | (channel(8) << 8) | channel(16)
}
