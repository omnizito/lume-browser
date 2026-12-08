use kurbo::{BezPath, PathEl, Point};
use std::{cell::RefCell, collections::HashMap, ptr::null_mut};

pub(super) use crate::icon_paths::Glyph;
use windows_sys::Win32::{
    Foundation::POINT,
    Graphics::{Gdi::*, GdiPlus::*},
};

struct IconRenderer(usize);

impl IconRenderer {
    fn start() -> Option<Self> {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        let mut token = 0;
        (unsafe { GdiplusStartup(&mut token, &input, null_mut()) } == Ok).then(|| Self(token))
    }
}

impl Drop for IconRenderer {
    fn drop(&mut self) {
        unsafe { GdiplusShutdown(self.0) };
    }
}

thread_local! {
    static ICON_RENDERER: Option<IconRenderer> = IconRenderer::start();
}

pub(super) fn renderer_ready() -> bool {
    ICON_RENDERER.with(Option::is_some)
}

pub(super) fn argb(color: u32) -> u32 {
    0xff00_0000 | (color & 0xff) << 16 | color & 0xff00 | (color >> 16 & 0xff)
}

pub(super) fn stroke(
    dc: HDC,
    (x, y): (i32, i32),
    scale: f32,
    width: f32,
    color: u32,
    paths: &[&[(i32, i32)]],
) {
    let position = |dx, dy| (x as f32 + dx as f32 * scale, y as f32 + dy as f32 * scale);
    unsafe {
        let mut graphics = null_mut();
        if ICON_RENDERER.with(Option::is_some) && GdipCreateFromHDC(dc, &mut graphics) == Ok {
            let mut pen = null_mut();
            let created = GdipCreatePen1(argb(color), width.max(1.15), UnitPixel, &mut pen) == Ok;
            if created {
                GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
                GdipSetPenLineJoin(pen, LineJoinRound);
                GdipSetPenStartCap(pen, LineCapRound);
                GdipSetPenEndCap(pen, LineCapRound);
                for path in paths {
                    let points: Vec<_> = path
                        .iter()
                        .map(|&(dx, dy)| {
                            let (x, y) = position(dx, dy);
                            PointF { X: x, Y: y }
                        })
                        .collect();
                    GdipDrawLines(graphics, pen, points.as_ptr(), points.len() as i32);
                }
                GdipDeletePen(pen);
            }
            GdipDeleteGraphics(graphics);
            if created {
                return;
            }
        }

        let pen = CreatePen(PS_SOLID, width.round().max(1.0) as i32, color);
        let old = SelectObject(dc, pen);
        for path in paths {
            let points: Vec<_> = path
                .iter()
                .map(|&(dx, dy)| {
                    let (x, y) = position(dx, dy);
                    POINT {
                        x: x.round() as i32,
                        y: y.round() as i32,
                    }
                })
                .collect();
            Polyline(dc, points.as_ptr(), points.len() as i32);
        }
        SelectObject(dc, old);
        DeleteObject(pen);
    }
}

thread_local! {
    static PATHS: RefCell<HashMap<Glyph, Vec<BezPath>>> = RefCell::default();
}

pub(super) fn draw(dc: HDC, glyph: Glyph, cx: i32, cy: i32, size: i32, color: u32) {
    unsafe {
        let mut graphics = null_mut();
        if !ICON_RENDERER.with(Option::is_some) || GdipCreateFromHDC(dc, &mut graphics) != Ok {
            return;
        }
        GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
        let scale = size as f32 / 20.0;
        let mut pen = null_mut();
        let mut path = null_mut();
        if GdipCreatePen1(argb(color), (1.9 * scale).max(1.15), UnitPixel, &mut pen) == Ok {
            GdipSetPenLineJoin(pen, LineJoinRound);
            GdipSetPenStartCap(pen, LineCapRound);
            GdipSetPenEndCap(pen, LineCapRound);
            if GdipCreatePath(FillModeAlternate, &mut path) == Ok {
                PATHS.with_borrow_mut(|cache| {
                    let outlines = cache.entry(glyph).or_insert_with(|| {
                        glyph
                            .paths()
                            .iter()
                            .filter_map(|path| BezPath::from_svg(path).ok())
                            .collect()
                    });
                    for outline in outlines {
                        append_path(path, outline, (cx, cy), scale);
                    }
                });
                GdipDrawPath(graphics, pen, path);
                GdipDeletePath(path);
            }
            GdipDeletePen(pen);
        }
        GdipDeleteGraphics(graphics);
    }
}

fn append_path(path: *mut GpPath, outline: &BezPath, (x, y): (i32, i32), scale: f32) {
    let horizontal = |p: Point| x as f32 + (p.x as f32 - 12.0) * scale;
    let vertical = |p: Point| y as f32 + (p.y as f32 - 12.0) * scale;
    let mut previous = Point::ZERO;
    let mut first = Point::ZERO;
    let curve = |from, a, b, to| unsafe {
        GdipAddPathBezier(
            path,
            horizontal(from),
            vertical(from),
            horizontal(a),
            vertical(a),
            horizontal(b),
            vertical(b),
            horizontal(to),
            vertical(to),
        )
    };
    for &element in outline.elements() {
        previous = match element {
            PathEl::MoveTo(to) => {
                unsafe { GdipStartPathFigure(path) };
                first = to;
                to
            }
            PathEl::LineTo(to) => {
                unsafe {
                    GdipAddPathLine(
                        path,
                        horizontal(previous),
                        vertical(previous),
                        horizontal(to),
                        vertical(to),
                    )
                };
                to
            }
            PathEl::QuadTo(control, to) => {
                curve(
                    previous,
                    previous.lerp(control, 2.0 / 3.0),
                    to.lerp(control, 2.0 / 3.0),
                    to,
                );
                to
            }
            PathEl::CurveTo(a, b, to) => {
                curve(previous, a, b, to);
                to
            }
            PathEl::ClosePath => {
                unsafe { GdipClosePathFigure(path) };
                first
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_icon_paths_render_as_vectors() {
        use Glyph::*;
        for glyph in [
            Tab, Window, Private, History, Download, Star, Groups, Extensions, Trash, Zoom, Print,
            Find, Share, Tools, Info, Edit, Settings, Profile, Appearance, Shield, Speed, Power,
            Language, Access, Reset, Arrow, Check, Fullscreen, Minus, Plus, Back, Forward, Reload,
            Menu, Close, Globe,
        ] {
            assert!(!glyph.paths().is_empty());
            for path in glyph.paths() {
                assert!(!BezPath::from_svg(path).unwrap().is_empty(), "{path}");
            }
        }
    }
}
