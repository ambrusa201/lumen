//! Floating popup panels (main menu, Google profile, extensions, bookmark overflow,
//! find-in-page, omnibox suggestions, and right-click context menus) — zero emoji, smooth slide-in.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{HDC, SelectObject};

use crate::app::state::State;
use crate::theme::{blend, rgb};

use super::hit::{
    HoverTarget, ext_popup_visible_count, field_rect, visible_bookmarks_count,
};
use super::icons::{Icon, draw_icon};
use super::{
    bar_h, draw_bitmap_fit, fill_rect, fill_round, fill_round_border, hline, host_of, sc, tab_h,
    text_at, text_width, top_h,
};

// First 4 items preserve standard test compatibility order.
pub const MENU_ITEMS: [(Icon, &str); 15] = [
    (Icon::Plus, "New Tab   (Ctrl+T)"),
    (Icon::Reload, "Reload   (F5)"),
    (Icon::Plus, "Zoom In   (Ctrl++)"),
    (Icon::Minimize, "Zoom Out   (Ctrl+-)"),
    (Icon::HistoryClock, "Reopen Closed Tab   (Ctrl+Shift+T)"),
    (Icon::Import, "Import from Chrome / Edge"),
    (Icon::Bolt, "Switch Engine (Lite / Pro)"),
    (Icon::Puzzle, "Extensions (Chrome MV2/MV3)"),
    (Icon::Code, "Developer Tools   (F12)"),
    (Icon::Compress, "Trim Memory Now"),
    (Icon::HistoryClock, "History   (Ctrl+H)"),
    (Icon::Bookmark, "Bookmarks   (Ctrl+B)"),
    (Icon::Download, "Downloads   (Ctrl+J)"),
    (Icon::Gear, "Settings"),
    (Icon::Close, "Exit"),
];

pub const PROFILE_ITEMS: [(Icon, &str, &str); 8] = [
    (Icon::User, "Sign in with Google", "action:google_signin"),
    (Icon::Import, "Import from Chrome / Edge", "lumen://import"),
    (Icon::Play, "Open YouTube", "https://www.youtube.com/"),
    (Icon::MusicNote, "Open Spotify", "https://open.spotify.com/"),
    (Icon::Globe, "Open Twitch", "https://www.twitch.tv/"),
    (Icon::Puzzle, "Chrome Extensions", "lumen://extensions"),
    (Icon::Code, "Developer Tools (F12)", "cmd:devtools"),
    (Icon::Compress, "Trim Memory Now", "action:trim_mem"),
];

pub unsafe fn paint_overlays(s: &State, hdc: HDC, w: i32, h: i32) {
    let th = s.theme;
    let dpi = s.dpi;
    let th_px = tab_h(dpi);
    let bh_px = bar_h(dpi);
    let top = top_h(dpi);
    let fonts = s.fonts_ref();
    let ht = s.anim.hover_t;
    let pt = s.anim.popup_t;
    let dy = ((1.0 - pt) * sc(-8, dpi) as f32).round() as i32;
    let signed = s.google_session_active;
    let ext_cnt = s.wv.loaded_extensions.len().max(s.ext_cache.len());

    unsafe {
        if s.find_active {
            let fx = w - sc(332, dpi);
            let fy = top + 8;
            let fr_box = RECT {
                left: fx,
                top: fy,
                right: fx + sc(314, dpi),
                bottom: fy + sc(36, dpi),
            };
            fill_round_border(hdc, &fr_box, th.popup_bg, th.border_focus, 1, 8);
            SelectObject(hdc, fonts.ui as *mut c_void);
            let shown = if s.find_query.is_empty() {
                "Find in page…".to_string()
            } else {
                s.find_query.clone()
            };
            text_at(
                hdc,
                fx + 10,
                fy + 6,
                sc(160, dpi),
                sc(24, dpi),
                &shown,
                if s.find_query.is_empty() { th.dim } else { th.text },
                false,
            );
            if s.blink_on {
                let qw = text_width(hdc, &s.find_query).min(sc(156, dpi));
                fill_rect(
                    hdc,
                    &RECT {
                        left: fx + 10 + qw,
                        top: fy + 9,
                        right: fx + 12 + qw,
                        bottom: fy + sc(27, dpi),
                    },
                    th.text,
                );
            }
            SelectObject(hdc, fonts.ui_small as *mut c_void);
            let cnt = if s.find_matches == 0 {
                "0/0".to_string()
            } else {
                format!("{}/{}", s.find_idx + 1, s.find_matches)
            };
            text_at(hdc, fx + sc(174, dpi), fy + 6, sc(52, dpi), sc(24, dpi), &cnt, th.dim, true);
            draw_icon(hdc, Icon::ChevronUp, fx + sc(242, dpi), fy + sc(18, dpi), sc(11, dpi), th.icon);
            draw_icon(hdc, Icon::ChevronDown, fx + sc(268, dpi), fy + sc(18, dpi), sc(11, dpi), th.icon);
            draw_icon(hdc, Icon::Close, fx + sc(296, dpi), fy + sc(18, dpi), sc(10, dpi), th.icon);
        }

        if s.url_focus && !s.omni_suggestions.is_empty() {
            let (field_x, field_w) = field_rect(w, dpi);
            let oy = th_px + bh_px - 4;
            let row_h = sc(30, dpi);
            let oh = s.omni_suggestions.len() as i32 * row_h + 12;
            let or = RECT {
                left: field_x,
                top: oy,
                right: field_x + field_w,
                bottom: oy + oh,
            };
            fill_round_border(hdc, &or, th.popup_bg, th.border, 1, 10);
            SelectObject(hdc, fonts.ui as *mut c_void);
            for (i, item) in s.omni_suggestions.iter().enumerate() {
                let iy = oy + 6 + i as i32 * row_h;
                let selected = s.omni_sel == Some(i) || s.hover == HoverTarget::OmniItem(i);
                if selected {
                    fill_round(
                        hdc,
                        &RECT {
                            left: field_x + 6,
                            top: iy,
                            right: field_x + field_w - 6,
                            bottom: iy + row_h - 2,
                        },
                        blend(th.popup_bg, th.hover_bg, ht),
                        6,
                    );
                }
                draw_icon(
                    hdc,
                    item.icon,
                    field_x + sc(22, dpi),
                    iy + (row_h - 2) / 2,
                    sc(12, dpi),
                    th.accent,
                );
                text_at(
                    hdc,
                    field_x + sc(38, dpi),
                    iy,
                    field_w - sc(48, dpi),
                    row_h - 2,
                    &item.label,
                    th.text,
                    false,
                );
            }
        }

        if s.ext_popup_open {
            let px = w - sc(320, dpi);
            let py = th_px + bh_px + dy;
            let list_cnt = ext_popup_visible_count(s.ext_cache.len(), s.size.1, dpi);
            let row_h = sc(32, dpi);
            let ph = sc(64, dpi) + (list_cnt + 2) as i32 * row_h + 12;
            let pr_ext = RECT {
                left: px,
                top: py,
                right: w - 8,
                bottom: py + ph,
            };
            fill_round_border(hdc, &pr_ext, th.popup_bg, th.border, 1, 12);

            draw_icon(
                hdc,
                Icon::Puzzle,
                px + sc(26, dpi),
                py + sc(28, dpi),
                sc(14, dpi),
                th.accent,
            );
            SelectObject(hdc, fonts.ui_bold as *mut c_void);
            text_at(
                hdc,
                px + sc(48, dpi),
                py + sc(12, dpi),
                sc(240, dpi),
                sc(20, dpi),
                "Extensions (Chrome & Firefox)",
                th.text,
                false,
            );
            SelectObject(hdc, fonts.ui_small as *mut c_void);
            let sub_e = format!("{} active · Click to open popup UI", ext_cnt);
            text_at(
                hdc,
                px + sc(48, dpi),
                py + sc(32, dpi),
                sc(240, dpi),
                sc(18, dpi),
                &sub_e,
                th.dim,
                false,
            );
            hline(hdc, px + 12, py + sc(56, dpi), w - 20, th.border);

            SelectObject(hdc, fonts.ui as *mut c_void);
            for (i, entry) in s.ext_cache.iter().take(list_cnt).enumerate() {
                let iy = py + sc(64, dpi) + i as i32 * row_h;
                let ir = RECT {
                    left: px + 10,
                    top: iy,
                    right: w - 18,
                    bottom: iy + row_h - 4,
                };
                if s.hover == HoverTarget::ExtItem(i) {
                    fill_round(hdc, &ir, blend(th.popup_bg, th.hover_bg, ht), 6);
                }
                let cy = (ir.top + ir.bottom) / 2;
                draw_icon(hdc, Icon::Puzzle, ir.left + sc(12, dpi), cy, sc(11, dpi), th.accent);
                let right_pad = if entry.has_options { sc(74, dpi) } else { sc(46, dpi) };
                text_at(
                    hdc,
                    ir.left + sc(26, dpi),
                    ir.top,
                    ir.right - ir.left - right_pad,
                    row_h - 4,
                    &entry.name,
                    th.text,
                    false,
                );
                if entry.has_options {
                    draw_icon(hdc, Icon::Gear, w - sc(62, dpi), cy, sc(12, dpi), th.dim);
                }
                draw_icon(hdc, Icon::Close, w - sc(34, dpi), cy, sc(10, dpi), th.danger);
            }
            for (offset, (icon, lbl, clr)) in [
                (Icon::Store, "Get Extensions (Chrome / Firefox)", th.accent),
                (Icon::Import, "Import from Chrome / Edge", th.text),
            ]
            .iter()
            .enumerate()
            {
                let idx = list_cnt + offset;
                let iy = py + sc(64, dpi) + idx as i32 * row_h;
                let ir = RECT {
                    left: px + 10,
                    top: iy,
                    right: w - 18,
                    bottom: iy + row_h - 4,
                };
                if s.hover == HoverTarget::ExtItem(idx) {
                    fill_round(hdc, &ir, blend(th.popup_bg, th.hover_bg, ht), 6);
                }
                draw_icon(
                    hdc,
                    *icon,
                    ir.left + sc(12, dpi),
                    (ir.top + ir.bottom) / 2,
                    sc(12, dpi),
                    *clr,
                );
                text_at(
                    hdc,
                    ir.left + sc(26, dpi),
                    ir.top,
                    ir.right - ir.left - sc(32, dpi),
                    row_h - 4,
                    lbl,
                    *clr,
                    false,
                );
            }
        }

        if s.profile_open {
            let px = w - sc(284, dpi);
            let py = th_px + bh_px + dy;
            let row_h = sc(32, dpi);
            let ph = sc(84, dpi) + PROFILE_ITEMS.len() as i32 * row_h + 12;
            let pr = RECT {
                left: px,
                top: py,
                right: w - 8,
                bottom: py + ph,
            };
            fill_round_border(hdc, &pr, th.popup_bg, th.border, 1, 12);
            let b_sz = sc(44, dpi);
            fill_round(
                hdc,
                &RECT {
                    left: px + sc(18, dpi),
                    top: py + sc(16, dpi),
                    right: px + sc(18, dpi) + b_sz,
                    bottom: py + sc(16, dpi) + b_sz,
                },
                rgb(26, 115, 232),
                22,
            );
            draw_icon(
                hdc,
                if signed { Icon::Check } else { Icon::User },
                px + sc(18, dpi) + b_sz / 2,
                py + sc(16, dpi) + b_sz / 2,
                sc(20, dpi),
                rgb(255, 255, 255),
            );
            SelectObject(hdc, fonts.ui_bold as *mut c_void);
            let has_hint = !s.settings.google_account.is_empty();
            let pname = if has_hint {
                s.settings.google_account.as_str()
            } else {
                "Google Account"
            };
            text_at(
                hdc,
                px + sc(74, dpi),
                py + sc(18, dpi),
                sc(190, dpi),
                sc(22, dpi),
                pname,
                th.text,
                false,
            );
            SelectObject(hdc, fonts.ui_small as *mut c_void);
            let psub = if signed {
                "Signed in · Active session"
            } else if has_hint {
                "Imported account · 1-click sign-in"
            } else {
                "No active Google session"
            };
            text_at(
                hdc,
                px + sc(74, dpi),
                py + sc(40, dpi),
                sc(190, dpi),
                sc(18, dpi),
                psub,
                th.dim,
                false,
            );
            hline(hdc, px + 12, py + sc(76, dpi), w - 20, th.border);

            SelectObject(hdc, fonts.ui as *mut c_void);
            for (i, (icon, label, _)) in PROFILE_ITEMS.iter().enumerate() {
                let iy = py + sc(84, dpi) + i as i32 * row_h;
                let ir = RECT {
                    left: px + 10,
                    top: iy,
                    right: w - 18,
                    bottom: iy + row_h - 4,
                };
                if i == 0 {
                    fill_round(
                        hdc,
                        &ir,
                        if s.hover == HoverTarget::ProfileItem(0) {
                            blend(rgb(26, 115, 232), rgb(56, 140, 248), ht)
                        } else {
                            rgb(26, 115, 232)
                        },
                        8,
                    );
                    SelectObject(hdc, fonts.ui_bold as *mut c_void);
                    let btn_lbl = if signed {
                        "Manage Google Account"
                    } else if has_hint {
                        "Sign in with this account"
                    } else {
                        *label
                    };
                    text_at(
                        hdc,
                        ir.left,
                        ir.top,
                        ir.right - ir.left,
                        row_h - 4,
                        btn_lbl,
                        rgb(255, 255, 255),
                        true,
                    );
                    SelectObject(hdc, fonts.ui as *mut c_void);
                } else {
                    if s.hover == HoverTarget::ProfileItem(i) {
                        fill_round(hdc, &ir, blend(th.popup_bg, th.hover_bg, ht), 6);
                    }
                    draw_icon(
                        hdc,
                        *icon,
                        ir.left + sc(14, dpi),
                        (ir.top + ir.bottom) / 2,
                        sc(12, dpi),
                        th.accent,
                    );
                    text_at(
                        hdc,
                        ir.left + sc(28, dpi),
                        ir.top,
                        ir.right - ir.left - sc(34, dpi),
                        row_h - 4,
                        label,
                        th.text,
                        false,
                    );
                }
            }
        }

        if s.bm_overflow_open {
            let vis_cnt = visible_bookmarks_count(&s.bookmarks, w, dpi);
            let extra = s.bookmarks.len().saturating_sub(vis_cnt).min(14);
            let row_h = sc(30, dpi);
            let px = (w - sc(380, dpi)).clamp(8, w - sc(260, dpi));
            let py = top + dy;
            let ph = (extra + 1) as i32 * row_h + 12;
            fill_round_border(
                hdc,
                &RECT {
                    left: px,
                    top: py,
                    right: px + sc(250, dpi),
                    bottom: py + ph,
                },
                th.popup_bg,
                th.border,
                1,
                10,
            );
            SelectObject(hdc, fonts.ui as *mut c_void);
            let fav_sz = sc(14, dpi);
            for (idx, b) in s.bookmarks.iter().skip(vis_cnt).take(14).enumerate() {
                let iy = py + 6 + idx as i32 * row_h;
                let ir = RECT {
                    left: px + 6,
                    top: iy,
                    right: px + sc(244, dpi),
                    bottom: iy + row_h - 2,
                };
                if s.hover == HoverTarget::BookmarkOverflowItem(idx) {
                    fill_round(hdc, &ir, blend(th.popup_bg, th.hover_bg, ht), 6);
                }
                let b_host = host_of(&b.url).to_ascii_lowercase();
                if let Some(fav) = s.favicons.get(&b_host) {
                    draw_bitmap_fit(
                        hdc,
                        fav,
                        px + sc(12, dpi),
                        iy + (row_h - fav_sz) / 2,
                        fav_sz,
                        fav_sz,
                    );
                } else {
                    draw_icon(
                        hdc,
                        Icon::Bookmark,
                        px + sc(19, dpi),
                        iy + (row_h - 2) / 2,
                        sc(12, dpi),
                        th.accent,
                    );
                }
                text_at(
                    hdc,
                    px + sc(32, dpi),
                    iy,
                    sc(206, dpi),
                    row_h - 2,
                    &b.label,
                    th.text,
                    false,
                );
            }
            let all_y = py + 6 + extra as i32 * row_h;
            if s.hover == HoverTarget::BookmarkOverflowItem(extra) {
                fill_round(
                    hdc,
                    &RECT {
                        left: px + 6,
                        top: all_y,
                        right: px + sc(244, dpi),
                        bottom: all_y + row_h - 2,
                    },
                    blend(th.popup_bg, th.hover_bg, ht),
                    6,
                );
            }
            draw_icon(
                hdc,
                Icon::StarFilled,
                px + sc(19, dpi),
                all_y + (row_h - 2) / 2,
                sc(12, dpi),
                th.gold,
            );
            text_at(
                hdc,
                px + sc(32, dpi),
                all_y,
                sc(206, dpi),
                row_h - 2,
                "All bookmarks",
                th.accent,
                false,
            );
        }

        if s.menu_open {
            let row_h = sc(28, dpi);
            let mh = MENU_ITEMS.len() as i32 * row_h + 16;
            let mr = RECT {
                left: w - sc(246, dpi),
                top: th_px + bh_px + dy,
                right: w - 8,
                bottom: th_px + bh_px + dy + mh,
            };
            fill_round_border(hdc, &mr, th.popup_bg, th.border, 1, 8);
            SelectObject(hdc, fonts.ui as *mut c_void);
            for (i, (icon, item)) in MENU_ITEMS.iter().enumerate() {
                let iy = mr.top + 8 + i as i32 * row_h;
                if s.hover == HoverTarget::MenuItem(i as i32) {
                    fill_round(
                        hdc,
                        &RECT {
                            left: mr.left + 6,
                            top: iy,
                            right: mr.right - 6,
                            bottom: iy + row_h - 2,
                        },
                        blend(th.popup_bg, th.hover_bg, ht),
                        5,
                    );
                }
                let is_last = i == MENU_ITEMS.len() - 1;
                let clr = if is_last { th.danger } else { th.text };
                draw_icon(
                    hdc,
                    *icon,
                    mr.left + sc(18, dpi),
                    iy + (row_h - 2) / 2,
                    sc(11, dpi),
                    if is_last { th.danger } else { th.dim },
                );
                text_at(
                    hdc,
                    mr.left + sc(32, dpi),
                    iy,
                    mr.right - mr.left - sc(40, dpi),
                    row_h - 2,
                    item,
                    clr,
                    false,
                );
            }
        }

        if let Some(cm) = &s.context_menu {
            let cm_w = sc(244, dpi);
            let row_h = sc(28, dpi);
            let mh = cm.items.len() as i32 * row_h + 12;
            let cy0 = cm.y + dy;
            let cr = RECT {
                left: cm.x,
                top: cy0,
                right: cm.x + cm_w,
                bottom: cy0 + mh,
            };
            fill_round_border(hdc, &cr, th.popup_bg, th.border, 1, 8);
            SelectObject(hdc, fonts.ui as *mut c_void);
            for (i, (label, _)) in cm.items.iter().enumerate() {
                let iy = cy0 + 6 + i as i32 * row_h;
                if s.hover == HoverTarget::ContextItem(i) {
                    fill_round(
                        hdc,
                        &RECT {
                            left: cm.x + 6,
                            top: iy,
                            right: cm.x + cm_w - 6,
                            bottom: iy + row_h - 2,
                        },
                        blend(th.popup_bg, th.hover_bg, ht),
                        5,
                    );
                }
                text_at(hdc, cm.x + 14, iy, cm_w - 28, row_h - 2, label, th.text, false);
            }
        }

        if let Some(ref hu) = s.hover_url {
            SelectObject(hdc, fonts.ui_small as *mut c_void);
            let bw = (text_width(hdc, hu) + 24).min(w / 2).max(120);
            let br = RECT {
                left: 6,
                top: h - 26,
                right: 6 + bw,
                bottom: h - 4,
            };
            fill_round_border(hdc, &br, th.popup_bg, th.border, 1, 6);
            text_at(hdc, 14, h - 25, bw - 16, 20, hu, th.dim, false);
        }
    }
}
