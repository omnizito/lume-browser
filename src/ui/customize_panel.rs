use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::*,
    System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
};

use crate::{
    customize::{COLORS, Mode},
    preferences::Switch,
};

use super::{
    App,
    glyph::{self, Glyph},
    paint::{FRAME, fill, from_rgb, inside, rect, rounded},
    wide,
};

pub(super) fn is_light(mode: Mode) -> bool {
    let mut value = 0_u32;
    if mode == Mode::System {
        let mut size = size_of::<u32>() as u32;
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize").as_ptr(),
                wide("AppsUseLightTheme").as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut value as *mut u32).cast(),
                &mut size,
            );
        }
    }
    mode.is_light(value != 0)
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Close,
    Mode(Mode),
    Color(usize),
    Wallpaper,
    RemoveWallpaper,
    Layout,
    Toggle(Switch),
    MostVisited(bool),
}

struct Button {
    area: RECT,
    label: &'static str,
    action: Action,
    selected: bool,
    swatch: Option<u32>,
}

pub(super) struct Panel {
    area: RECT,
    viewport: RECT,
    buttons: Vec<Button>,
    sections: [(&'static str, RECT); 3],
    pub max_scroll: i32,
    pub scroll: i32,
}

impl Panel {
    pub fn new(app: &App, area: RECT) -> Self {
        let theme = &app.theme;
        let s = |px| theme.s(px);
        let viewport = rect(
            area.left + s(11),
            area.top + s(48),
            area.right - s(11),
            area.bottom - s(10),
        );
        let max_scroll = (s(400) - (viewport.bottom - viewport.top)).max(0);
        let scroll = app.customization_scroll.clamp(0, max_scroll);
        let top = viewport.top - scroll;
        let x = viewport.left + s(6);
        let right = viewport.right - s(6);
        let row =
            |top_offset, height| rect(x, top + s(top_offset), right, top + s(top_offset + height));
        let sections = [
            ("New tab appearance", row(0, 25)),
            ("Toolbar", row(160, 25)),
            ("Shortcuts", row(283, 25)),
        ];
        let preferences = &app.preferences.options;
        let mut buttons = vec![Button {
            area: rect(
                area.right - s(42),
                area.top + s(9),
                area.right - s(12),
                area.top + s(39),
            ),
            label: "Close customization",
            action: Action::Close,
            selected: false,
            swatch: None,
        }];
        let mut add = |area, label, action, selected, swatch| {
            buttons.push(Button {
                area,
                label,
                action,
                selected,
                swatch,
            });
        };
        let width = right - x;
        for (index, (mode, name)) in Mode::CHOICES.into_iter().enumerate() {
            let left = x + index as i32 * width / 3;
            let end = x + (index as i32 + 1) * width / 3 - s(4);
            add(
                rect(left, top + s(28), end, top + s(60)),
                name,
                Action::Mode(mode),
                preferences.new_tab.mode == mode,
                None,
            );
        }
        for (index, (name, color)) in COLORS.into_iter().enumerate() {
            let left = x + index as i32 * width / 8;
            let end = x + (index as i32 + 1) * width / 8 - s(5);
            add(
                rect(left, top + s(71), end, top + s(102)),
                name,
                Action::Color(index),
                preferences.new_tab.color == index,
                Some(from_rgb(color)),
            );
        }
        let wallpaper = if app.wallpaper.is_some() {
            add(
                rect(right - s(69), top + s(115), right, top + s(145)),
                "Remove",
                Action::RemoveWallpaper,
                false,
                None,
            );
            rect(x, top + s(115), right - s(76), top + s(145))
        } else {
            row(115, 30)
        };
        add(
            wallpaper,
            "Choose wallpaper…",
            Action::Wallpaper,
            false,
            None,
        );
        add(
            row(188, 28),
            preferences.layout.name(),
            Action::Layout,
            false,
            None,
        );
        add(
            row(219, 28),
            "Center address bar",
            Action::Toggle(Switch::CenterAddress),
            preferences.enabled(Switch::CenterAddress),
            None,
        );
        add(
            row(250, 28),
            "Show loading progress",
            Action::Toggle(Switch::Progress),
            preferences.enabled(Switch::Progress),
            None,
        );
        add(
            row(311, 28),
            "Show shortcuts",
            Action::Toggle(Switch::Shortcuts),
            app.shortcuts.visible,
            None,
        );
        add(
            row(342, 25),
            "My shortcuts",
            Action::MostVisited(false),
            !preferences.new_tab.most_visited,
            None,
        );
        add(
            row(370, 25),
            "Most visited sites",
            Action::MostVisited(true),
            preferences.new_tab.most_visited,
            None,
        );
        Self {
            area,
            viewport,
            buttons,
            sections,
            max_scroll,
            scroll,
        }
    }

    pub fn click(&self, x: i32, y: i32) -> Option<(usize, Action, RECT)> {
        self.buttons.iter().enumerate().find_map(|(index, button)| {
            (inside(button.area, x, y) && (index == 0 || inside(self.viewport, x, y))).then_some((
                index,
                button.action,
                button.area,
            ))
        })
    }

    pub fn focused(&self, index: usize) -> Option<(Action, RECT)> {
        self.buttons
            .get(index)
            .map(|button| (button.action, button.area))
    }

    pub fn step(&self, focus: Option<usize>, reverse: bool) -> (usize, i32) {
        let total = self.buttons.len();
        let index = if reverse {
            (focus.unwrap_or(0) + total - 1) % total
        } else {
            focus.map_or(0, |index| (index + 1) % total)
        };
        let button = &self.buttons[index];
        let delta = if index == 0 {
            0
        } else if button.area.bottom > self.viewport.bottom {
            button.area.bottom - self.viewport.bottom
        } else {
            (button.area.top - self.viewport.top).min(0)
        };
        (index, (self.scroll + delta).clamp(0, self.max_scroll))
    }

    pub fn draw(&self, dc: HDC, app: &App) {
        let theme = &app.theme;
        let s = |px| theme.s(px);
        let accent = super::paint::chrome_tint(
            from_rgb(app.preferences.options.new_tab.accent()),
            super::paint::wallpaper_color(app.window),
            42,
        );
        let text = from_rgb(0xf0f0f3);
        let muted = from_rgb(0xb9becb);
        let base = from_rgb(0x202129);
        let edge = from_rgb(0x363945);
        let card = from_rgb(0x292b35);
        rounded(dc, self.area, s(26), base, edge);
        theme.text(
            dc,
            "Customize Lume",
            rect(
                self.area.left + s(16),
                self.area.top,
                self.area.right - s(45),
                self.area.top + s(47),
            ),
            text,
            theme.heading,
            DT_LEFT,
        );
        let close = &self.buttons[0];
        if app.customization_focus == Some(0) {
            rounded(dc, close.area, s(14), FRAME, accent);
        }
        glyph::draw(
            dc,
            Glyph::Close,
            (close.area.left + close.area.right) / 2,
            (close.area.top + close.area.bottom) / 2,
            s(15),
            muted,
        );
        fill(
            dc,
            rect(
                self.viewport.left,
                self.viewport.top - s(5),
                self.viewport.right,
                self.viewport.top - s(5) + 1,
            ),
            edge,
        );
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return;
            }
            IntersectClipRect(
                dc,
                self.viewport.left,
                self.viewport.top,
                self.viewport.right,
                self.viewport.bottom,
            );
            for ((name, line), height) in self.sections.into_iter().zip([151, 118, 115]) {
                let area = rect(
                    line.left - s(5),
                    line.top - s(1),
                    line.right + s(5),
                    line.top + s(height),
                );
                rounded(dc, area, s(16), card, card);
                let line = rect(line.left + s(4), line.top, line.right, line.bottom);
                theme.text(dc, name, line, muted, theme.bold, DT_LEFT);
            }
            for (index, button) in self.buttons.iter().enumerate().skip(1) {
                let focus = app.customization_focus == Some(index);
                let outlined = focus || button.selected;
                let border = if outlined { accent } else { edge };
                let face = button.swatch.unwrap_or_else(|| {
                    if button.selected {
                        from_rgb(0x393e54)
                    } else {
                        from_rgb(0x30333e)
                    }
                });
                rounded(dc, button.area, s(14), face, border);
                if button.swatch.is_some() {
                    if button.selected {
                        glyph::draw(
                            dc,
                            Glyph::Check,
                            (button.area.left + button.area.right) / 2,
                            (button.area.top + button.area.bottom) / 2,
                            s(13),
                            FRAME,
                        );
                    }
                } else {
                    let mut label = button.area;
                    label.left += s(9);
                    label.right -= s(9);
                    if matches!(button.action, Action::Layout) {
                        theme.text(dc, "Layout", label, text, theme.tab, DT_LEFT);
                        glyph::draw(
                            dc,
                            Glyph::ChevronDown,
                            label.right - s(4),
                            (label.top + label.bottom) / 2,
                            s(12),
                            muted,
                        );
                        label.right -= s(16);
                        theme.text(dc, button.label, label, accent, theme.tab, DT_RIGHT);
                    } else {
                        let alignment = if matches!(button.action, Action::Mode(_)) {
                            DT_CENTER
                        } else {
                            DT_LEFT
                        };
                        if let Action::Toggle(_) = button.action {
                            let y = (button.area.top + button.area.bottom) / 2;
                            let x = label.right;
                            let track = if button.selected {
                                accent
                            } else {
                                from_rgb(0x565c6c)
                            };
                            let knob = if button.selected {
                                from_rgb(0x26283a)
                            } else {
                                text
                            };
                            rounded(
                                dc,
                                rect(x - s(28), y - s(8), x, y + s(8)),
                                s(16),
                                track,
                                track,
                            );
                            let left = x - s(if button.selected { 14 } else { 26 });
                            rounded(
                                dc,
                                rect(left, y - s(6), left + s(12), y + s(6)),
                                s(12),
                                knob,
                                knob,
                            );
                            label.right -= s(34);
                        } else if matches!(button.action, Action::MostVisited(_)) && button.selected
                        {
                            glyph::draw(
                                dc,
                                Glyph::Check,
                                label.right - s(5),
                                (label.top + label.bottom) / 2,
                                s(13),
                                accent,
                            );
                            label.right -= s(15);
                        }
                        theme.text(
                            dc,
                            button.label,
                            label,
                            if button.selected { accent } else { text },
                            theme.tab,
                            alignment,
                        );
                    }
                }
            }
            RestoreDC(dc, saved);
        }
        if self.max_scroll > 0 {
            let height = self.viewport.bottom - self.viewport.top;
            let thumb = (height * height / (height + self.max_scroll))
                .max(s(20))
                .min(height);
            let top = self.viewport.top + (height - thumb) * self.scroll / self.max_scroll;
            let right = self.area.right - s(7);
            let color = from_rgb(0x646a7d);
            rounded(
                dc,
                rect(right - s(3), top, right, top + thumb),
                s(4),
                color,
                color,
            );
        }
    }
}
