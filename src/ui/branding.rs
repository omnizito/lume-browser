use std::ptr::null_mut;

use windows_sys::Win32::{
    Foundation::HANDLE,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{HICON, IMAGE_ICON, LR_SHARED, LoadImageW},
};

use super::wide;

pub(super) struct Fonts([HANDLE; 2]);

impl Fonts {
    pub(super) fn load() -> Self {
        let data: [&[u8]; 2] = [
            include_bytes!("../../assets/Inter-Regular.ttf"),
            include_bytes!("../../assets/Inter-Bold.ttf"),
        ];
        Self(data.map(|bytes| {
            let mut count = 0;
            unsafe {
                AddFontMemResourceEx(
                    bytes.as_ptr().cast_mut().cast(),
                    bytes.len() as u32,
                    null_mut(),
                    (&raw mut count).cast_const(),
                )
            }
        }))
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for handle in self.0.into_iter().filter(|handle| !handle.is_null()) {
            unsafe { RemoveFontMemResourceEx(handle) };
        }
    }
}

pub(super) fn font(family: &str, height_px: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -height_px,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            0,
            0,
            CLEARTYPE_QUALITY.into(),
            0,
            wide(family).as_ptr(),
        )
    }
}

pub(super) fn icon(size: i32) -> HICON {
    // LoadImageW interprets values below 65536 as numeric resource IDs.
    let resource_id = std::ptr::without_provenance::<u16>(1);
    unsafe {
        LoadImageW(
            GetModuleHandleW(std::ptr::null()),
            resource_id,
            IMAGE_ICON,
            size,
            size,
            LR_SHARED,
        )
    }
}
