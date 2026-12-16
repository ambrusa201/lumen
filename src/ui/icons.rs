//! Complete Win32 GDI vector icon set and animated loading spinner (zero emoji).

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    Arc, CreatePen, CreateSolidBrush, DeleteObject, Ellipse, GetStockObject, HDC, LineTo,
    MoveToEx, NULL_BRUSH, PS_SOLID, Polygon, SelectObject,
};

use super::{fill_rect, fill_round};
use crate::theme::rgb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Back,
    Forward,
    Reload,
    Stop,
    Home,
    Plus,
    Close,
    Minimize,
    Maximize,
    Restore,
    Lock,
    Shield,
    Globe,
    Bolt,
    StarFilled,
    StarOutline,
    Search,
    Download,
    Puzzle,
    Gear,
    Sun,
    Moon,
    DotsVertical,
    MusicNote,
    VolumeOn,
    SleepMoon,
    Import,
    Bookmark,
    HistoryClock,
    Check,
    User,
    Code,
    ChevronRight,
    ChevronUp,
    ChevronDown,
    Play,
    Compress,
    Store,
}

unsafe fn line(hdc: HDC, x1: i32, y1: i32, x2: i32, y2: i32) {
    unsafe {
        MoveToEx(hdc, x1, y1, std::ptr::null_mut());
        LineTo(hdc, x2, y2);
    }
}

/// Built-in Lumen emblem rendered in the top-left corner of the tab strip.
pub unsafe fn paint_brand_icon(hdc: HDC, cx: i32, cy: i32, r: i32) {
    unsafe {
        let rc = RECT {
            left: cx - r,
            top: cy - r,
            right: cx + r,
            bottom: cy + r,
        };
        fill_round(hdc, &rc, rgb(26, 115, 232), r);
        fill_round(
            hdc,
            &RECT {
                left: cx - r + 2,
                top: cy - r + 2,
                right: cx + r - 2,
                bottom: cy + r - 2,
            },
            rgb(16, 152, 224),
            (r - 2).max(2),
        );
        let bar = (r / 4).max(2);
        fill_rect(
            hdc,
            &RECT {
                left: cx - r * 32 / 100,
                top: cy - r * 46 / 100,
                right: cx - r * 32 / 100 + bar + 1,
                bottom: cy + r * 46 / 100,
            },
            rgb(255, 255, 255),
        );
        fill_rect(
            hdc,
            &RECT {
                left: cx - r * 32 / 100,
                top: cy + r * 46 / 100 - bar,
                right: cx + r * 40 / 100,
                bottom: cy + r * 46 / 100,
            },
            rgb(255, 255, 255),
        );
    }
}

/// Smoothly rotating vector spinner for tab loading indicators.
pub unsafe fn draw_spinner(hdc: HDC, cx: i32, cy: i32, sz: i32, angle_deg: f32, clr: u32) {
    let r = (sz / 2).max(4);
    let pw = (sz / 7).clamp(1, 2);
    let a1 = angle_deg.to_radians();
    let a2 = (angle_deg + 245.0).to_radians();
    let x1 = cx + (r as f32 * a1.cos()).round() as i32;
    let y1 = cy + (r as f32 * a1.sin()).round() as i32;
    let x2 = cx + (r as f32 * a2.cos()).round() as i32;
    let y2 = cy + (r as f32 * a2.sin()).round() as i32;
    unsafe {
        let pen = CreatePen(PS_SOLID, pw, clr);
        let op = SelectObject(hdc, pen as *mut c_void);
        let ob = SelectObject(hdc, GetStockObject(NULL_BRUSH as i32));
        Arc(hdc, cx - r, cy - r, cx + r, cy + r, x1, y1, x2, y2);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        DeleteObject(pen as *mut c_void);
    }
}

/// Draw a crisp Win32 GDI vector icon centered at `(cx, cy)` with size `sz`.
pub unsafe fn draw_icon(hdc: HDC, icon: Icon, cx: i32, cy: i32, sz: i32, clr: u32) {
    let r = (sz / 2).max(4);
    let pw = (sz / 10).clamp(1, 2);
    unsafe {
        let pen = CreatePen(PS_SOLID, pw, clr);
        let brush = CreateSolidBrush(clr);
        let op = SelectObject(hdc, pen as *mut c_void);
        let ob = SelectObject(hdc, GetStockObject(NULL_BRUSH as i32));

        match icon {
            Icon::Back => {
                let d = (r * 7 / 10).max(3);
                line(hdc, cx + d, cy, cx - d, cy);
                line(hdc, cx - d, cy, cx - d + d / 2 + 1, cy - d / 2 - 1);
                line(hdc, cx - d, cy, cx - d + d / 2 + 1, cy + d / 2 + 1);
            }
            Icon::Forward => {
                let d = (r * 7 / 10).max(3);
                line(hdc, cx - d, cy, cx + d, cy);
                line(hdc, cx + d, cy, cx + d - d / 2 - 1, cy - d / 2 - 1);
                line(hdc, cx + d, cy, cx + d - d / 2 - 1, cy + d / 2 + 1);
            }
            Icon::Reload => {
                let rr = (r * 72 / 100).max(4);
                Arc(
                    hdc,
                    cx - rr,
                    cy - rr,
                    cx + rr,
                    cy + rr,
                    cx + rr,
                    cy - 1,
                    cx + rr / 2,
                    cy - rr,
                );
                // Small arrowhead at top-right
                line(hdc, cx + rr / 2 + 1, cy - rr + 1, cx + rr / 2 + 1, cy - rr + 5);
                line(hdc, cx + rr / 2 + 1, cy - rr + 1, cx + rr / 2 - 3, cy - rr + 1);
            }
            Icon::Stop | Icon::Close => {
                let d = (r * 58 / 100).max(3);
                line(hdc, cx - d, cy - d, cx + d + 1, cy + d + 1);
                line(hdc, cx + d, cy - d, cx - d - 1, cy + d + 1);
            }
            Icon::Home => {
                let d = (r * 72 / 100).max(4);
                line(hdc, cx - d, cy, cx, cy - d);
                line(hdc, cx, cy - d, cx + d, cy);
                line(hdc, cx - d + 2, cy - 1, cx - d + 2, cy + d);
                line(hdc, cx + d - 2, cy - 1, cx + d - 2, cy + d);
                line(hdc, cx - d + 2, cy + d, cx + d - 2, cy + d);
            }
            Icon::Plus => {
                let d = (r * 62 / 100).max(3);
                line(hdc, cx - d, cy, cx + d + 1, cy);
                line(hdc, cx, cy - d, cx, cy + d + 1);
            }
            Icon::Minimize => {
                let d = (r * 65 / 100).max(4);
                line(hdc, cx - d, cy, cx + d, cy);
            }
            Icon::Maximize => {
                let d = (r * 62 / 100).max(4);
                let pts = [
                    POINT { x: cx - d, y: cy - d },
                    POINT { x: cx + d, y: cy - d },
                    POINT { x: cx + d, y: cy + d },
                    POINT { x: cx - d, y: cy + d },
                ];
                Polygon(hdc, pts.as_ptr(), 4);
            }
            Icon::Restore => {
                let d = (r * 52 / 100).max(3);
                // Back square
                line(hdc, cx - d + 2, cy - d - 2, cx + d + 2, cy - d - 2);
                line(hdc, cx + d + 2, cy - d - 2, cx + d + 2, cy + d - 2);
                // Front square
                let pts = [
                    POINT { x: cx - d - 1, y: cy - d + 1 },
                    POINT { x: cx + d - 1, y: cy - d + 1 },
                    POINT { x: cx + d - 1, y: cy + d + 1 },
                    POINT { x: cx - d - 1, y: cy + d + 1 },
                ];
                Polygon(hdc, pts.as_ptr(), 4);
            }
            Icon::Lock => {
                let bw = (r * 68 / 100).max(4);
                let bh = (r * 55 / 100).max(4);
                let sw = (bw * 65 / 100).max(2);
                Arc(
                    hdc,
                    cx - sw,
                    cy - bh - sw + 1,
                    cx + sw,
                    cy + 2,
                    cx + sw,
                    cy - 2,
                    cx - sw,
                    cy - 2,
                );
                SelectObject(hdc, brush as *mut c_void);
                let pts = [
                    POINT { x: cx - bw, y: cy - 1 },
                    POINT { x: cx + bw, y: cy - 1 },
                    POINT { x: cx + bw, y: cy + bh + 1 },
                    POINT { x: cx - bw, y: cy + bh + 1 },
                ];
                Polygon(hdc, pts.as_ptr(), 4);
            }
            Icon::Shield => {
                let d = (r * 72 / 100).max(4);
                let pts = [
                    POINT { x: cx, y: cy - d },
                    POINT { x: cx + d, y: cy - d + d / 3 },
                    POINT { x: cx + d - 1, y: cy + d / 4 },
                    POINT { x: cx, y: cy + d },
                    POINT { x: cx - d + 1, y: cy + d / 4 },
                    POINT { x: cx - d, y: cy - d + d / 3 },
                ];
                Polygon(hdc, pts.as_ptr(), 6);
            }
            Icon::Globe => {
                let rr = (r * 75 / 100).max(4);
                Ellipse(hdc, cx - rr, cy - rr, cx + rr, cy + rr);
                Ellipse(hdc, cx - rr / 2, cy - rr, cx + rr / 2, cy + rr);
                line(hdc, cx - rr, cy, cx + rr, cy);
            }
            Icon::Bolt => {
                SelectObject(hdc, brush as *mut c_void);
                let d = (r * 78 / 100).max(4);
                let pts = [
                    POINT { x: cx + 1, y: cy - d },
                    POINT { x: cx - d + 1, y: cy + 1 },
                    POINT { x: cx, y: cy + 1 },
                    POINT { x: cx - 1, y: cy + d },
                    POINT { x: cx + d - 1, y: cy - 1 },
                    POINT { x: cx, y: cy - 1 },
                ];
                Polygon(hdc, pts.as_ptr(), 6);
            }
            Icon::StarFilled | Icon::StarOutline => {
                if matches!(icon, Icon::StarFilled) {
                    SelectObject(hdc, brush as *mut c_void);
                }
                let ro = (r * 82 / 100).max(4) as f32;
                let ri = ro * 0.42;
                let mut pts = [POINT { x: 0, y: 0 }; 10];
                for (i, pt) in pts.iter_mut().enumerate() {
                    let ang = -std::f32::consts::FRAC_PI_2
                        + (i as f32) * (std::f32::consts::PI / 5.0);
                    let rad = if i % 2 == 0 { ro } else { ri };
                    pt.x = cx + (rad * ang.cos()).round() as i32;
                    pt.y = cy + (rad * ang.sin()).round() as i32;
                }
                Polygon(hdc, pts.as_ptr(), 10);
            }
            Icon::Search => {
                let rr = (r * 52 / 100).max(3);
                let ox = cx - rr / 3;
                let oy = cy - rr / 3;
                Ellipse(hdc, ox - rr, oy - rr, ox + rr, oy + rr);
                line(
                    hdc,
                    ox + (rr * 7 / 10),
                    oy + (rr * 7 / 10),
                    cx + r * 7 / 10,
                    cy + r * 7 / 10,
                );
            }
            Icon::Download | Icon::Import => {
                let d = (r * 68 / 100).max(4);
                line(hdc, cx, cy - d, cx, cy + d / 3);
                line(hdc, cx, cy + d / 3, cx - d / 2, cy - d / 6);
                line(hdc, cx, cy + d / 3, cx + d / 2, cy - d / 6);
                line(hdc, cx - d, cy + d / 2, cx - d, cy + d);
                line(hdc, cx - d, cy + d, cx + d, cy + d);
                line(hdc, cx + d, cy + d, cx + d, cy + d / 2);
            }
            Icon::Puzzle => {
                let body = RECT {
                    left: cx - sz / 2,
                    top: cy - sz / 2 + 1,
                    right: cx + sz / 2,
                    bottom: cy + sz / 2 + 2,
                };
                fill_round(hdc, &body, clr, 3);
                fill_round(
                    hdc,
                    &RECT {
                        left: cx - sz / 5,
                        top: cy - sz / 2 - 2,
                        right: cx + sz / 5 + 1,
                        bottom: cy - sz / 2 + 3,
                    },
                    clr,
                    3,
                );
                fill_round(
                    hdc,
                    &RECT {
                        left: cx + sz / 2 - 2,
                        top: cy - sz / 6,
                        right: cx + sz / 2 + 3,
                        bottom: cy + sz / 5 + 2,
                    },
                    clr,
                    3,
                );
            }
            Icon::Gear => {
                let ri = (r * 42 / 100).max(2);
                let ro = (r * 78 / 100).max(4);
                Ellipse(hdc, cx - ri, cy - ri, cx + ri, cy + ri);
                for k in 0..8 {
                    let a = (k as f32) * std::f32::consts::FRAC_PI_4;
                    let x1 = cx + ((ri + 1) as f32 * a.cos()).round() as i32;
                    let y1 = cy + ((ri + 1) as f32 * a.sin()).round() as i32;
                    let x2 = cx + (ro as f32 * a.cos()).round() as i32;
                    let y2 = cy + (ro as f32 * a.sin()).round() as i32;
                    line(hdc, x1, y1, x2, y2);
                }
            }
            Icon::Sun => {
                let ri = (r * 42 / 100).max(2);
                let ro = (r * 80 / 100).max(4);
                Ellipse(hdc, cx - ri, cy - ri, cx + ri, cy + ri);
                for k in 0..8 {
                    let a = (k as f32) * std::f32::consts::FRAC_PI_4;
                    let x1 = cx + ((ri + 2) as f32 * a.cos()).round() as i32;
                    let y1 = cy + ((ri + 2) as f32 * a.sin()).round() as i32;
                    let x2 = cx + (ro as f32 * a.cos()).round() as i32;
                    let y2 = cy + (ro as f32 * a.sin()).round() as i32;
                    line(hdc, x1, y1, x2, y2);
                }
            }
            Icon::Moon | Icon::SleepMoon => {
                let rr = (r * 68 / 100).max(4);
                Arc(
                    hdc,
                    cx - rr,
                    cy - rr,
                    cx + rr,
                    cy + rr,
                    cx + 1,
                    cy - rr,
                    cx + rr,
                    cy + 2,
                );
                Arc(
                    hdc,
                    cx - rr / 4,
                    cy - rr - 1,
                    cx + rr + 2,
                    cy + rr / 2,
                    cx + rr,
                    cy + 2,
                    cx + 1,
                    cy - rr,
                );
                if matches!(icon, Icon::SleepMoon) {
                    line(hdc, cx + 1, cy - rr + 1, cx + rr - 1, cy - rr + 1);
                    line(hdc, cx + rr - 1, cy - rr + 1, cx + 1, cy - rr / 2 + 2);
                    line(hdc, cx + 1, cy - rr / 2 + 2, cx + rr - 1, cy - rr / 2 + 2);
                }
            }
            Icon::DotsVertical => {
                SelectObject(hdc, brush as *mut c_void);
                let dr = (sz / 10).clamp(1, 2);
                let sp = (r * 55 / 100).max(3);
                for dy in [-sp, 0, sp] {
                    Ellipse(hdc, cx - dr, cy + dy - dr, cx + dr + 1, cy + dy + dr + 1);
                }
            }
            Icon::MusicNote => {
                let d = (r * 68 / 100).max(4);
                SelectObject(hdc, brush as *mut c_void);
                let nr = (sz / 6).max(2);
                Ellipse(hdc, cx - d, cy + d - nr * 2, cx - d + nr * 2 + 1, cy + d + 1);
                line(hdc, cx - d + nr * 2, cy + d - nr, cx - d + nr * 2, cy - d);
                line(hdc, cx - d + nr * 2, cy - d, cx + d, cy - d + 2);
                line(hdc, cx + d, cy - d + 2, cx + d, cy + d / 3);
            }
            Icon::VolumeOn => {
                let d = (r * 65 / 100).max(4);
                SelectObject(hdc, brush as *mut c_void);
                let pts = [
                    POINT { x: cx - d, y: cy - d / 3 },
                    POINT { x: cx - d / 3, y: cy - d / 3 },
                    POINT { x: cx + 1, y: cy - d },
                    POINT { x: cx + 1, y: cy + d },
                    POINT { x: cx - d / 3, y: cy + d / 3 },
                    POINT { x: cx - d, y: cy + d / 3 },
                ];
                Polygon(hdc, pts.as_ptr(), 6);
                SelectObject(hdc, GetStockObject(NULL_BRUSH as i32));
                line(hdc, cx + 3, cy - d / 2, cx + d, cy - d / 4);
                line(hdc, cx + d, cy - d / 4, cx + d, cy + d / 4);
                line(hdc, cx + d, cy + d / 4, cx + 3, cy + d / 2);
            }
            Icon::Bookmark => {
                let bw = (r * 55 / 100).max(3);
                let bh = (r * 74 / 100).max(4);
                let pts = [
                    POINT { x: cx - bw, y: cy - bh },
                    POINT { x: cx + bw, y: cy - bh },
                    POINT { x: cx + bw, y: cy + bh },
                    POINT { x: cx, y: cy + bh / 3 },
                    POINT { x: cx - bw, y: cy + bh },
                ];
                Polygon(hdc, pts.as_ptr(), 5);
            }
            Icon::HistoryClock => {
                let rr = (r * 74 / 100).max(4);
                Ellipse(hdc, cx - rr, cy - rr, cx + rr, cy + rr);
                line(hdc, cx, cy, cx, cy - rr * 6 / 10);
                line(hdc, cx, cy, cx + rr * 5 / 10, cy + rr * 2 / 10);
            }
            Icon::Check => {
                let d = (r * 65 / 100).max(4);
                line(hdc, cx - d, cy, cx - d / 4, cy + d * 2 / 3);
                line(hdc, cx - d / 4, cy + d * 2 / 3, cx + d, cy - d * 2 / 3);
            }
            Icon::User => {
                let hr = (r * 34 / 100).max(2);
                Ellipse(hdc, cx - hr, cy - r * 7 / 10, cx + hr, cy - r * 7 / 10 + hr * 2);
                let sr = (r * 68 / 100).max(4);
                Arc(
                    hdc,
                    cx - sr,
                    cy,
                    cx + sr,
                    cy + sr * 2,
                    cx + sr,
                    cy + sr,
                    cx - sr,
                    cy + sr,
                );
            }
            Icon::Code => {
                let d = (r * 70 / 100).max(4);
                line(hdc, cx - 2, cy - d / 2, cx - d, cy);
                line(hdc, cx - d, cy, cx - 2, cy + d / 2);
                line(hdc, cx + 2, cy - d / 2, cx + d, cy);
                line(hdc, cx + d, cy, cx + 2, cy + d / 2);
            }
            Icon::ChevronRight => {
                let d = (r * 45 / 100).max(3);
                line(hdc, cx - d / 2, cy - d, cx + d / 2, cy);
                line(hdc, cx + d / 2, cy, cx - d / 2, cy + d);
            }
            Icon::ChevronUp => {
                let d = (r * 45 / 100).max(3);
                line(hdc, cx - d, cy + d / 2, cx, cy - d / 2);
                line(hdc, cx, cy - d / 2, cx + d, cy + d / 2);
            }
            Icon::ChevronDown => {
                let d = (r * 45 / 100).max(3);
                line(hdc, cx - d, cy - d / 2, cx, cy + d / 2);
                line(hdc, cx, cy + d / 2, cx + d, cy - d / 2);
            }
            Icon::Play => {
                SelectObject(hdc, brush as *mut c_void);
                let d = (r * 65 / 100).max(4);
                let pts = [
                    POINT { x: cx - d / 2, y: cy - d },
                    POINT { x: cx + d, y: cy },
                    POINT { x: cx - d / 2, y: cy + d },
                ];
                Polygon(hdc, pts.as_ptr(), 3);
            }
            Icon::Compress => {
                let d = (r * 70 / 100).max(4);
                line(hdc, cx, cy - d, cx, cy - 2);
                line(hdc, cx, cy - 2, cx - d / 2, cy - d / 2);
                line(hdc, cx, cy - 2, cx + d / 2, cy - d / 2);
                line(hdc, cx, cy + d, cx, cy + 2);
                line(hdc, cx, cy + 2, cx - d / 2, cy + d / 2);
                line(hdc, cx, cy + 2, cx + d / 2, cy + d / 2);
            }
            Icon::Store => {
                let bw = (r * 65 / 100).max(4);
                let bh = (r * 58 / 100).max(4);
                let pts = [
                    POINT { x: cx - bw, y: cy - bh / 2 },
                    POINT { x: cx + bw, y: cy - bh / 2 },
                    POINT { x: cx + bw + 1, y: cy + bh + 1 },
                    POINT { x: cx - bw - 1, y: cy + bh + 1 },
                ];
                Polygon(hdc, pts.as_ptr(), 4);
                let hw = (bw / 2).max(2);
                Arc(
                    hdc,
                    cx - hw,
                    cy - bh - hw / 2,
                    cx + hw,
                    cy,
                    cx + hw,
                    cy - bh / 2,
                    cx - hw,
                    cy - bh / 2,
                );
            }
        }

        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        DeleteObject(pen as *mut c_void);
        DeleteObject(brush as *mut c_void);
    }
}
