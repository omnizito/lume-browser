//! A small modal dialog with labelled text fields, built from an in-memory template.

use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
    UI::WindowsAndMessaging::*,
};

use super::{wide, window_text};

const FIELD: u16 = 100;
const WIDTH: i16 = 250;
/// Window bytes a dialog keeps for its owner: after the message result and the procedure.
const DWLP_USER: i32 = 2 * size_of::<isize>() as i32;

struct Request {
    values: Vec<String>,
}

fn push_text(buffer: &mut Vec<u16>, text: &str) {
    buffer.extend(text.encode_utf16());
    buffer.push(0);
}

fn align(buffer: &mut Vec<u16>) {
    if buffer.len() % 2 == 1 {
        buffer.push(0);
    }
}

fn push_u32(buffer: &mut Vec<u16>, value: u32) {
    buffer.push(value as u16);
    buffer.push((value >> 16) as u16);
}

#[allow(clippy::too_many_arguments)]
fn push_item(
    buffer: &mut Vec<u16>,
    style: u32,
    x: i16,
    y: i16,
    cx: i16,
    cy: i16,
    id: u16,
    class: u16,
    text: &str,
) {
    align(buffer);
    push_u32(buffer, style | WS_CHILD | WS_VISIBLE);
    push_u32(buffer, 0);
    for value in [x, y, cx, cy] {
        buffer.push(value as u16);
    }
    buffer.push(id);
    buffer.push(0xffff);
    buffer.push(class);
    push_text(buffer, text);
    buffer.push(0);
}

/// Asks for one value per label, starting from `values`. Returns the edited values, or `None`
/// when the dialog was cancelled.
pub(super) fn ask(owner: HWND, title: &str, fields: &[(&str, String)]) -> Option<Vec<String>> {
    let rows = fields.len() as i16;
    let height = 14 + rows * 30 + 26;
    let mut template = Vec::<u16>::new();
    let style = WS_POPUP
        | WS_CAPTION
        | WS_SYSMENU
        | DS_MODALFRAME as u32
        | DS_SETFONT as u32
        | DS_CENTER as u32;
    push_u32(&mut template, style);
    push_u32(&mut template, 0);
    template.push(rows as u16 * 2 + 2);
    for value in [0, 0, WIDTH + 14, height] {
        template.push(value as u16);
    }
    template.push(0);
    template.push(0);
    push_text(&mut template, title);
    template.push(9);
    push_text(&mut template, "Segoe UI");
    for (index, (label, _)) in fields.iter().enumerate() {
        let y = 8 + index as i16 * 30;
        push_item(&mut template, 0, 7, y, WIDTH, 9, 0xffff, 0x0082, label);
        push_item(
            &mut template,
            WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            7,
            y + 11,
            WIDTH,
            13,
            FIELD + index as u16,
            0x0081,
            "",
        );
    }
    let y = height - 21;
    push_item(
        &mut template,
        WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        WIDTH - 101,
        y,
        50,
        14,
        IDOK as u16,
        0x0080,
        "Save",
    );
    push_item(
        &mut template,
        WS_TABSTOP | BS_PUSHBUTTON as u32,
        WIDTH - 44,
        y,
        50,
        14,
        IDCANCEL as u16,
        0x0080,
        "Cancel",
    );
    let mut request = Request {
        values: fields.iter().map(|(_, value)| value.clone()).collect(),
    };
    let result = unsafe {
        DialogBoxIndirectParamW(
            std::ptr::null_mut(),
            template.as_ptr().cast(),
            owner,
            Some(procedure),
            (&raw mut request) as LPARAM,
        )
    };
    (result == 1).then_some(request.values)
}

unsafe extern "system" fn procedure(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    unsafe {
        match message {
            WM_INITDIALOG => {
                SetWindowLongPtrW(dialog, DWLP_USER, lparam);
                let request = &*(lparam as *const Request);
                for (index, value) in request.values.iter().enumerate() {
                    SetDlgItemTextW(
                        dialog,
                        i32::from(FIELD) + index as i32,
                        wide(value).as_ptr(),
                    );
                }
                let dark = 1i32;
                DwmSetWindowAttribute(
                    dialog,
                    DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                    (&raw const dark).cast(),
                    size_of::<i32>() as u32,
                );
                1
            }
            WM_COMMAND => {
                let id = (wparam & 0xffff) as i32;
                if id == IDOK {
                    let request = &mut *(GetWindowLongPtrW(dialog, DWLP_USER) as *mut Request);
                    for (index, value) in request.values.iter_mut().enumerate() {
                        *value = window_text(GetDlgItem(dialog, i32::from(FIELD) + index as i32));
                    }
                    EndDialog(dialog, 1);
                    1
                } else if id == IDCANCEL {
                    EndDialog(dialog, 0);
                    1
                } else {
                    0
                }
            }
            _ => 0,
        }
    }
}
