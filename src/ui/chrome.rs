//! Top browser chrome renderer: Edge-style tab strip, pill address bar, action pills, and bookmarks bar.
//! Pure crisp Win32 GDI vector icons and animated loading spinner (zero emoji).

use std::ffi::c_void;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{HDC, SelectObject};
use windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed;

use crate::app::state::State;
use crate::extstore;
use crate::theme::{blend, rgb};

use super::hit::{HoverTarget, field_rect, tab_width, visible_bookmarks_count};
use super::icons::{Icon, draw_icon, draw_spinner, paint_brand_icon};
use super::{
    EngineMode, PAD, bar_h, draw_bitmap_fit, favicon_color, fill_rect, fill_round,
    fill_round_border, hline, host_of, sc, tab_h, text_at, text_width, top_h,
};

pub unsafe fn paint_chrome(s: &State, hdc: HDC, w: i32, dpi: i32) {
    let th = s.theme;
    let th_px = tab_h(dpi);
    let bh_px = bar_h(dpi);
    let top = top_h(dpi);
    let ht = s.anim.hover_t;
    let fonts = s.fonts_ref();
    let ico_sz = sc(14, dpi);

    unsafe {
        // 1) TAB STRIP + TOP-LEFT EMBLEM + INTEGRATED WINDOW CONTROLS
        fill_rect(hdc, &RECT { left: 0, top: 0, right: w, bottom: th_px }, th.tabs_bg);
        if s.hover == HoverTarget::Button(43) {
            fill_round(
                hdc,
                &RECT { left: 4, top: 4, right: sc(36, dpi), bottom: th_px - 4 },
                blend(th.tabs_bg, th.hover_bg, ht),
                8,
            );
        }
        paint_brand_icon(hdc, sc(20, dpi), th_px / 2, sc(10, dpi));

        let bx0 = sc(40, dpi);
        let tw = tab_width(s.tabs.len(), w, dpi);
        for (i, t) in s.tabs.iter().enumerate() {
            let left = bx0 + i as i32 * tw;
            let active = i == s.active;
            let hovered =
                matches!(s.hover, HoverTarget::Tab(hi) | HoverTarget::TabClose(hi) if hi == i);
            let bg = if active {
                th.tab_active
            } else if hovered {
                blend(th.tab_inactive, th.tab_hover, ht)
            } else {
                th.tab_inactive
            };
            let r = RECT {
                left,
                top: if active { 4 } else { 6 },
                right: left + tw - 2,
                bottom: th_px + if active { 4 } else { 0 },
            };
            fill_round(hdc, &r, bg, 8);
            if active {
                fill_rect(
                    hdc,
                    &RECT { left, top: th_px - 6, right: left + tw - 2, bottom: th_px },
                    th.tab_active,
                );
                fill_rect(
                    hdc,
                    &RECT { left: left + 10, top: 4, right: left + tw - 12, bottom: 6 },
                    if t.engine == EngineMode::Pro { th.green } else { th.accent },
                );
            } else if i + 1 < s.tabs.len() && i + 1 != s.active {
                fill_rect(
                    hdc,
                    &RECT { left: left + tw - 2, top: 9, right: left + tw - 1, bottom: th_px - 6 },
                    th.border,
                );
            }

            let host = host_of(&t.url).to_ascii_lowercase();
            let ico_x = left + sc(8, dpi);
            let ico_y = (th_px - ico_sz) / 2 + 1;
            let ico_cx = ico_x + ico_sz / 2;
            let ico_cy = ico_y + ico_sz / 2;
            if t.loading {
                draw_spinner(hdc, ico_cx, ico_cy, ico_sz, s.anim.spinner_deg, th.accent);
            } else if t.keep_awake {
                draw_icon(hdc, Icon::MusicNote, ico_cx, ico_cy, ico_sz, th.green);
            } else if t.playing_audio {
                draw_icon(hdc, Icon::VolumeOn, ico_cx, ico_cy, ico_sz, th.accent);
            } else if t.discarded {
                draw_icon(hdc, Icon::SleepMoon, ico_cx, ico_cy, ico_sz, th.dim);
            } else if let Some(fav) = s.favicons.get(&host) {
                draw_bitmap_fit(hdc, fav, ico_x, ico_y, ico_sz, ico_sz);
            } else {
                let fav_clr = if t.url == "about:blank" || t.url.starts_with("lumen://") {
                    th.accent
                } else {
                    favicon_color(&host)
                };
                fill_round(
                    hdc,
                    &RECT { left: ico_x, top: ico_y, right: ico_x + ico_sz, bottom: ico_y + ico_sz },
                    fav_clr,
                    ico_sz / 2,
                );
            }

            let title = if t.title.is_empty() {
                if t.url == "about:blank" { "New Tab".to_string() } else { host }
            } else {
                t.title.clone()
            };
            SelectObject(hdc, if active { fonts.ui_bold } else { fonts.ui } as *mut c_void);
            text_at(
                hdc,
                left + sc(26, dpi),
                2,
                (tw - sc(50, dpi)).max(20),
                th_px - 2,
                &title,
                if active { th.text } else { th.dim },
                false,
            );

            let close_hov = s.hover == HoverTarget::TabClose(i);
            let cx_r = sc(24, dpi);
            if close_hov {
                fill_round(
                    hdc,
                    &RECT {
                        left: left + tw - cx_r,
                        top: 8,
                        right: left + tw - sc(6, dpi),
                        bottom: th_px - 6,
                    },
                    blend(bg, th.hover_bg, ht),
                    8,
                );
            }
            draw_icon(
                hdc,
                Icon::Close,
                left + tw - cx_r + sc(9, dpi),
                th_px / 2 + 1,
                sc(10, dpi),
                if active || close_hov { th.text } else { th.dim },
            );
        }

        let nx = bx0 + s.tabs.len() as i32 * tw;
        if s.hover == HoverTarget::NewTab {
            fill_round(
                hdc,
                &RECT { left: nx + 2, top: 6, right: nx + th_px - 4, bottom: th_px - 4 },
                blend(th.tabs_bg, th.hover_bg, ht),
                10,
            );
        }
        draw_icon(
            hdc,
            Icon::Plus,
            nx + (th_px - 2) / 2,
            th_px / 2 + 1,
            sc(12, dpi),
            th.icon,
        );

        let wbtn_w = sc(46, dpi);
        let zoomed = IsZoomed(s.hwnd) != 0;
        let win_btns = [
            (40i32, w - 3 * wbtn_w, Icon::Minimize, false),
            (41i32, w - 2 * wbtn_w, if zoomed { Icon::Restore } else { Icon::Maximize }, false),
            (42i32, w - wbtn_w, Icon::Close, true),
        ];
        for (bid, bx, icon, is_close) in win_btns {
            let hov = s.hover == HoverTarget::Button(bid);
            if hov {
                let target_bg = if is_close { rgb(196, 43, 28) } else { th.hover_bg };
                fill_rect(
                    hdc,
                    &RECT { left: bx, top: 0, right: bx + wbtn_w, bottom: th_px },
                    blend(th.tabs_bg, target_bg, ht),
                );
            }
            let clr = if hov && is_close { rgb(255, 255, 255) } else { th.icon };
            draw_icon(hdc, icon, bx + wbtn_w / 2, th_px / 2, sc(11, dpi), clr);
        }

        // 2) TOOLBAR + PILL ADDRESS BAR + ACTION BUTTONS
        fill_rect(
            hdc,
            &RECT { left: 0, top: th_px, right: w, bottom: th_px + bh_px },
            th.bar_bg,
        );
        let tab_can_back = s.tabs[s.active].can_back();
        let tab_can_fwd = s.tabs[s.active].can_forward();
        let tab_loading = s.tabs[s.active].loading;

        let nav_btns = [
            (sc(10, dpi), Icon::Back, tab_can_back),
            (sc(38, dpi), Icon::Forward, tab_can_fwd),
            (sc(66, dpi), if tab_loading { Icon::Stop } else { Icon::Reload }, true),
            (sc(94, dpi), Icon::Home, true),
        ];
        let nav_sz = sc(24, dpi);
        for (i, (bx, icon, enabled)) in nav_btns.iter().enumerate() {
            if *enabled && s.hover == HoverTarget::Button(i as i32) {
                fill_round(
                    hdc,
                    &RECT {
                        left: *bx,
                        top: th_px + sc(10, dpi),
                        right: *bx + nav_sz,
                        bottom: th_px + sc(10, dpi) + nav_sz,
                    },
                    blend(th.bar_bg, th.hover_bg, ht),
                    12,
                );
            }
            draw_icon(
                hdc,
                *icon,
                *bx + nav_sz / 2,
                th_px + sc(10, dpi) + nav_sz / 2,
                sc(13, dpi),
                if *enabled { th.icon } else { th.icon_dim },
            );
        }

        let (field_x, field_w) = field_rect(w, dpi);
        let fy = th_px + sc(7, dpi);
        let fh = sc(30, dpi);
        let fr = RECT {
            left: field_x,
            top: fy,
            right: field_x + field_w,
            bottom: fy + fh,
        };
        let f_bg = if s.url_focus { th.field_focus } else { th.field_bg };
        let f_bd = if s.url_focus { th.border_focus } else { th.border };
        fill_round_border(hdc, &fr, f_bg, f_bd, if s.url_focus { 2 } else { 1 }, 15);

        let url = s.tabs[s.active].url.clone();
        let is_store_page = extstore::detect_store_target(&url).is_some();
        let (badge_icon, badge_clr) = if s.tabs[s.active].status.starts_with("BLOKKOLVA") {
            (Icon::Shield, th.danger)
        } else if url.starts_with("https://") {
            (Icon::Lock, th.green)
        } else if url.starts_with("lumen://") || url == "about:blank" {
            (Icon::Bolt, th.accent)
        } else {
            (Icon::Globe, th.dim)
        };
        draw_icon(
            hdc,
            badge_icon,
            field_x + sc(20, dpi),
            fy + fh / 2,
            sc(12, dpi),
            badge_clr,
        );

        SelectObject(hdc, fonts.ui as *mut c_void);
        let right_reserve_field = if is_store_page { sc(240, dpi) } else { sc(160, dpi) };
        let url_text_w = (field_w - right_reserve_field).max(40);
        if s.url_focus && s.url_selected_all && !url.is_empty() {
            let tw_url = text_width(hdc, &url).min(url_text_w);
            fill_rect(
                hdc,
                &RECT {
                    left: field_x + sc(34, dpi),
                    top: fy + sc(5, dpi),
                    right: field_x + sc(34, dpi) + tw_url + 4,
                    bottom: fy + fh - sc(5, dpi),
                },
                th.select_bg,
            );
        }
        let shown_url = if url.is_empty() && !s.url_focus {
            "Search or enter URL…".to_string()
        } else {
            url.clone()
        };
        text_at(
            hdc,
            field_x + sc(36, dpi),
            fy + sc(3, dpi),
            url_text_w,
            fh - sc(6, dpi),
            &shown_url,
            if url.is_empty() { th.dim } else { th.text },
            false,
        );

        if s.url_focus {
            let mut cp = s.caret_pos.min(url.len());
            while cp > 0 && !url.is_char_boundary(cp) {
                cp -= 1;
            }
            let pre_w = if cp > 0 { text_width(hdc, &url[..cp]) } else { 0 };
            let cx = (field_x + sc(36, dpi) + pre_w).min(field_x + sc(36, dpi) + url_text_w);
            let clr = if s.blink_on {
                blend(f_bg, th.text, 0.72)
            } else {
                blend(f_bg, th.text, 0.12)
            };
            fill_rect(
                hdc,
                &RECT { left: cx, top: fy + sc(6, dpi), right: cx + 2, bottom: fy + fh - sc(6, dpi) },
                clr,
            );
        }

        SelectObject(hdc, fonts.ui_small as *mut c_void);
        let tab_ref = &s.tabs[s.active];
        if is_store_page {
            let ir = RECT {
                left: field_x + field_w - sc(188, dpi),
                top: fy + sc(4, dpi),
                right: field_x + field_w - sc(96, dpi),
                bottom: fy + fh - sc(4, dpi),
            };
            let base_g = rgb(30, 145, 72);
            let clr_g = if s.hover == HoverTarget::Button(22) {
                blend(base_g, th.green, ht)
            } else {
                base_g
            };
            fill_round(hdc, &ir, clr_g, 9);
            draw_icon(
                hdc,
                Icon::Download,
                ir.left + sc(14, dpi),
                (ir.top + ir.bottom) / 2,
                sc(11, dpi),
                rgb(255, 255, 255),
            );
            text_at(
                hdc,
                ir.left + sc(22, dpi),
                ir.top,
                ir.right - ir.left - sc(26, dpi),
                ir.bottom - ir.top,
                "Install",
                rgb(255, 255, 255),
                true,
            );
        } else if url.starts_with("http") && !tab_ref.loading {
            let sp = if tab_ref.from_cache {
                "0ms".to_string()
            } else {
                format!("{}ms", tab_ref.last_fetch_ms)
            };
            text_at(
                hdc,
                field_x + field_w - sc(144, dpi),
                fy + sc(4, dpi),
                sc(48, dpi),
                fh - sc(8, dpi),
                &sp,
                if tab_ref.from_cache { th.green } else { th.dim },
                true,
            );
        }
        if url.starts_with("http") {
            let is_pro = s.tabs[s.active].engine == EngineMode::Pro;
            let mr = RECT {
                left: field_x + field_w - sc(92, dpi),
                top: fy + sc(5, dpi),
                right: field_x + field_w - sc(32, dpi),
                bottom: fy + fh - sc(5, dpi),
            };
            fill_round(
                hdc,
                &mr,
                if s.hover == HoverTarget::Button(21) {
                    blend(th.surface, th.hover_bg, ht)
                } else {
                    th.surface
                },
                9,
            );
            let lclr = if is_pro { th.green } else { th.accent };
            draw_icon(
                hdc,
                if is_pro { Icon::Globe } else { Icon::Bolt },
                mr.left + sc(13, dpi),
                (mr.top + mr.bottom) / 2,
                sc(11, dpi),
                lclr,
            );
            text_at(
                hdc,
                mr.left + sc(20, dpi),
                mr.top,
                mr.right - mr.left - sc(22, dpi),
                mr.bottom - mr.top,
                if is_pro { "Pro" } else { "Lite" },
                lclr,
                true,
            );
        }

        let is_bm = s.bookmarks.iter().any(|b| b.url == url);
        if s.hover == HoverTarget::Button(20) {
            fill_round(
                hdc,
                &RECT {
                    left: field_x + field_w - sc(28, dpi),
                    top: fy + sc(4, dpi),
                    right: field_x + field_w - sc(6, dpi),
                    bottom: fy + fh - sc(4, dpi),
                },
                blend(f_bg, th.hover_bg, ht),
                11,
            );
        }
        draw_icon(
            hdc,
            if is_bm { Icon::StarFilled } else { Icon::StarOutline },
            field_x + field_w - sc(17, dpi),
            fy + fh / 2,
            sc(13, dpi),
            if is_bm { th.gold } else { th.icon },
        );

        // Right-side toolbar actions
        let active_ka = s.tabs[s.active].keep_awake;
        let ka_rect = RECT {
            left: w - sc(198, dpi),
            top: th_px + sc(10, dpi),
            right: w - sc(172, dpi),
            bottom: th_px + sc(34, dpi),
        };
        if active_ka {
            fill_round(hdc, &ka_rect, th.green, 12);
        } else if s.hover == HoverTarget::Button(15) {
            fill_round(hdc, &ka_rect, blend(th.bar_bg, th.hover_bg, ht), 12);
        }
        draw_icon(
            hdc,
            Icon::MusicNote,
            (ka_rect.left + ka_rect.right) / 2,
            (ka_rect.top + ka_rect.bottom) / 2,
            sc(13, dpi),
            if active_ka { rgb(255, 255, 255) } else { th.icon },
        );

        let ext_rect = RECT {
            left: w - sc(166, dpi),
            top: th_px + sc(10, dpi),
            right: w - sc(138, dpi),
            bottom: th_px + sc(34, dpi),
        };
        if s.hover == HoverTarget::Button(16) || s.ext_popup_open {
            fill_round(hdc, &ext_rect, blend(th.bar_bg, th.hover_bg, ht), 12);
        }
        let ext_cnt = s.wv.loaded_extensions.len().max(s.ext_cache.len());
        draw_icon(
            hdc,
            Icon::Puzzle,
            (ext_rect.left + ext_rect.right) / 2,
            (ext_rect.top + ext_rect.bottom) / 2,
            sc(12, dpi),
            if ext_cnt > 0 { th.accent } else { th.icon },
        );
        if ext_cnt > 0 {
            let bd = RECT {
                left: ext_rect.right - sc(12, dpi),
                top: ext_rect.top - 1,
                right: ext_rect.right + 2,
                bottom: ext_rect.top + sc(12, dpi),
            };
            fill_round(hdc, &bd, th.accent, 6);
            SelectObject(hdc, fonts.ui_small as *mut c_void);
            text_at(
                hdc,
                bd.left,
                bd.top,
                bd.right - bd.left,
                bd.bottom - bd.top,
                &ext_cnt.to_string(),
                rgb(18, 20, 24),
                true,
            );
        }

        let th_btn = RECT {
            left: w - sc(132, dpi),
            top: th_px + sc(10, dpi),
            right: w - sc(106, dpi),
            bottom: th_px + sc(34, dpi),
        };
        if s.hover == HoverTarget::Button(12) {
            fill_round(hdc, &th_btn, blend(th.bar_bg, th.hover_bg, ht), 12);
        }
        draw_icon(
            hdc,
            if th.dark { Icon::Sun } else { Icon::Moon },
            (th_btn.left + th_btn.right) / 2,
            (th_btn.top + th_btn.bottom) / 2,
            sc(13, dpi),
            th.icon,
        );

        let menu_btn = RECT {
            left: w - sc(102, dpi),
            top: th_px + sc(10, dpi),
            right: w - sc(76, dpi),
            bottom: th_px + sc(34, dpi),
        };
        if s.hover == HoverTarget::Button(13) || s.menu_open {
            fill_round(hdc, &menu_btn, blend(th.bar_bg, th.hover_bg, ht), 12);
        }
        draw_icon(
            hdc,
            Icon::DotsVertical,
            (menu_btn.left + menu_btn.right) / 2,
            (menu_btn.top + menu_btn.bottom) / 2,
            sc(13, dpi),
            th.icon,
        );

        let pr = RECT {
            left: w - sc(70, dpi),
            top: th_px + sc(8, dpi),
            right: w - sc(8, dpi),
            bottom: th_px + sc(36, dpi),
        };
        let signed = s.google_session_active;
        let p_fill = if signed {
            rgb(26, 115, 232)
        } else if s.hover == HoverTarget::Button(14) || s.profile_open {
            blend(rgb(42, 108, 218), rgb(64, 138, 246), ht)
        } else {
            rgb(42, 108, 218)
        };
        fill_round(hdc, &pr, p_fill, 14);
        let av_sz = sc(20, dpi);
        fill_round(
            hdc,
            &RECT {
                left: pr.left + 4,
                top: pr.top + 4,
                right: pr.left + 4 + av_sz,
                bottom: pr.top + 4 + av_sz,
            },
            rgb(255, 255, 255),
            av_sz / 2,
        );
        draw_icon(
            hdc,
            if signed { Icon::Check } else { Icon::User },
            pr.left + 4 + av_sz / 2,
            pr.top + 4 + av_sz / 2,
            sc(11, dpi),
            rgb(26, 115, 232),
        );
        SelectObject(hdc, fonts.ui_small as *mut c_void);
        text_at(
            hdc,
            pr.left + 4 + av_sz + 1,
            pr.top + 4,
            pr.right - (pr.left + 4 + av_sz + 4),
            av_sz,
            if signed { "Acct" } else { "Sign" },
            rgb(255, 255, 255),
            true,
        );

        // Subtle 2px top loading progress bar (shown only during first 3.5s so it isn't distracting)
        if tab_loading && s.tabs[s.active].load_started.elapsed().as_millis() < 3500 {
            let ms = s.tabs[s.active].load_started.elapsed().as_millis() as f64;
            let frac = (1.0 - (-ms / 900.0).exp()) * 0.88;
            let prog = (w as f64 * frac) as i32;
            fill_rect(
                hdc,
                &RECT {
                    left: 0,
                    top: th_px + bh_px - 2,
                    right: prog.max(w / 14).min(w),
                    bottom: th_px + bh_px,
                },
                th.accent,
            );
        }

        // 3) BOOKMARKS BAR + OVERFLOW + RAM + IMPORT + STORE + PREFS
        let bk_y = th_px + bh_px;
        fill_rect(hdc, &RECT { left: 0, top: bk_y, right: w, bottom: top }, th.book_bg);
        SelectObject(hdc, fonts.ui_small as *mut c_void);
        let mut bx = PAD;
        let right_reserve = sc(376, dpi);
        let fav_sz = sc(14, dpi);
        for (i, b) in s.bookmarks.iter().enumerate() {
            let tw_b = sc((b.label.chars().count() as i32 * 7 + 28).min(164), dpi);
            if bx + tw_b > w - right_reserve {
                break;
            }
            if s.hover == HoverTarget::Bookmark(i) {
                fill_round(
                    hdc,
                    &RECT { left: bx, top: bk_y + 3, right: bx + tw_b, bottom: top - 3 },
                    blend(th.book_bg, th.hover_bg, ht),
                    6,
                );
            }
            let b_host = host_of(&b.url).to_ascii_lowercase();
            let b_ico_y = bk_y + (top - bk_y - fav_sz) / 2;
            if let Some(fav) = s.favicons.get(&b_host) {
                draw_bitmap_fit(hdc, fav, bx + sc(5, dpi), b_ico_y, fav_sz, fav_sz);
            } else {
                fill_round(
                    hdc,
                    &RECT {
                        left: bx + sc(6, dpi),
                        top: b_ico_y + 2,
                        right: bx + sc(6, dpi) + sc(10, dpi),
                        bottom: b_ico_y + sc(12, dpi),
                    },
                    favicon_color(&b_host),
                    4,
                );
            }
            text_at(
                hdc,
                bx + sc(22, dpi),
                bk_y + 2,
                tw_b - sc(26, dpi),
                top - bk_y - 4,
                &b.label,
                th.text,
                false,
            );
            bx += tw_b + 6;
        }

        let vis_bm_cnt = visible_bookmarks_count(&s.bookmarks, w, dpi);
        if vis_bm_cnt < s.bookmarks.len() {
            let ov_r = RECT {
                left: w - sc(368, dpi),
                top: bk_y + 3,
                right: w - sc(334, dpi),
                bottom: top - 3,
            };
            fill_round(
                hdc,
                &ov_r,
                if s.hover == HoverTarget::Button(34) || s.bm_overflow_open {
                    blend(th.bar_bg, th.hover_bg, ht)
                } else {
                    th.bar_bg
                },
                6,
            );
            draw_icon(
                hdc,
                Icon::ChevronRight,
                (ov_r.left + ov_r.right) / 2,
                (ov_r.top + ov_r.bottom) / 2,
                sc(11, dpi),
                th.text,
            );
        }

        // RAM pirula
        let ram_rect = RECT {
            left: w - sc(324, dpi),
            top: bk_y + 4,
            right: w - sc(244, dpi),
            bottom: top - 4,
        };
        let ram_clr = if s.wv.is_booted() { th.gold } else { th.green };
        fill_round(
            hdc,
            &ram_rect,
            if s.hover == HoverTarget::Button(30) {
                blend(th.surface, th.hover_bg, ht)
            } else {
                th.surface
            },
            8,
        );
        draw_icon(
            hdc,
            Icon::Bolt,
            ram_rect.left + sc(12, dpi),
            (ram_rect.top + ram_rect.bottom) / 2,
            sc(10, dpi),
            ram_clr,
        );
        let ram_lbl = if s.wv.is_booted() && s.ram_ws_mb > 0.1 {
            format!("{:.0} MB", s.ram_ws_mb)
        } else {
            format!("{:.0} MB", s.ram_ws_mb.max(6.0))
        };
        text_at(
            hdc,
            ram_rect.left + sc(18, dpi),
            ram_rect.top,
            sc(60, dpi),
            top - bk_y - 8,
            &ram_lbl,
            ram_clr,
            true,
        );

        // Import
        let imp_r = RECT {
            left: w - sc(240, dpi),
            top: bk_y + 4,
            right: w - sc(168, dpi),
            bottom: top - 4,
        };
        if s.hover == HoverTarget::Button(31) {
            fill_round(hdc, &imp_r, blend(th.book_bg, th.hover_bg, ht), 6);
        }
        draw_icon(
            hdc,
            Icon::Import,
            imp_r.left + sc(13, dpi),
            (imp_r.top + imp_r.bottom) / 2,
            sc(11, dpi),
            th.accent,
        );
        text_at(
            hdc,
            imp_r.left + sc(22, dpi),
            bk_y + 2,
            sc(48, dpi),
            top - bk_y - 4,
            "Import",
            th.accent,
            false,
        );

        // Store
        let store_r = RECT {
            left: w - sc(166, dpi),
            top: bk_y + 4,
            right: w - sc(76, dpi),
            bottom: top - 4,
        };
        if s.hover == HoverTarget::Button(32) {
            fill_round(hdc, &store_r, blend(th.book_bg, th.hover_bg, ht), 6);
        }
        draw_icon(
            hdc,
            Icon::Puzzle,
            store_r.left + sc(13, dpi),
            (store_r.top + store_r.bottom) / 2,
            sc(10, dpi),
            th.accent,
        );
        let ext_lbl = if ext_cnt > 0 {
            format!("Store ({ext_cnt})")
        } else {
            "Store".into()
        };
        text_at(
            hdc,
            store_r.left + sc(22, dpi),
            bk_y + 2,
            sc(66, dpi),
            top - bk_y - 4,
            &ext_lbl,
            th.text,
            false,
        );

        // Settings
        let set_r = RECT {
            left: w - sc(74, dpi),
            top: bk_y + 4,
            right: w - sc(8, dpi),
            bottom: top - 4,
        };
        if s.hover == HoverTarget::Button(33) {
            fill_round(hdc, &set_r, blend(th.book_bg, th.hover_bg, ht), 6);
        }
        draw_icon(
            hdc,
            Icon::Gear,
            set_r.left + sc(12, dpi),
            (set_r.top + set_r.bottom) / 2,
            sc(11, dpi),
            th.dim,
        );
        text_at(
            hdc,
            set_r.left + sc(20, dpi),
            bk_y + 2,
            sc(44, dpi),
            top - bk_y - 4,
            "Prefs",
            th.dim,
            false,
        );
        hline(hdc, 0, top - 1, w, th.border);
    }
}
