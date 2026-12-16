//! Page area renderer: document layout, New Tab (Speed Dial), search results, and scrollbar.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    CreatePen, DeleteObject, HDC, LineTo, MoveToEx, PS_SOLID, SelectObject, TextOutW,
};

use crate::app::state::{State, Tab};
use crate::html::{ControlKind, Kind};
use crate::theme::{blend, rgb};
use crate::{cache, image, net, security};

use super::hit::HoverTarget;
use super::icons::{Icon, draw_icon};
use super::{
    Fonts, HrBox, ImageBox, LineStyle, PAD, RenderedLine, SCROLLBAR_W, SPEED_DIAL, TableRowBox,
    TextRun, VERTICALS, draw_wrapped, favicon_color, fill_rect, fill_round, fill_round_border,
    hline, line_height, sc, search_left_x, source_name, text_at, text_width, vertical_w, wide,
};

pub fn layout_active_tab(s: &mut State, hdc: HDC, win_w: i32) {
    let zoom = s.zoom;
    let dpi = s.dpi;
    s.ensure_fonts();
    let fptr = s.fonts_ref() as *const Fonts;
    let tab = &mut s.tabs[s.active];
    unsafe { layout_tab(tab, hdc, &*fptr, win_w, zoom, dpi) };
}

unsafe fn layout_tab(tab: &mut Tab, hdc: HDC, fonts: &Fonts, win_w: i32, zoom: i32, dpi: i32) {
    tab.lines.clear();
    tab.image_boxes.clear();
    tab.table_rows.clear();
    tab.form_boxes.clear();
    tab.hr_boxes.clear();

    let usable_w = (win_w - SCROLLBAR_W - PAD * 4).max(240);
    let col_w = usable_w.min(sc(920, dpi));
    let left_x = ((win_w - SCROLLBAR_W - col_w) / 2).max(PAD * 2);
    let lh = line_height(zoom, dpi);
    let mut y = 8;
    let base_url = tab.final_url.clone();

    for (bi, block) in tab.doc.blocks.iter().enumerate() {
        match &block.kind {
            Kind::HorizontalRule => {
                y += 10;
                tab.hr_boxes.push(HrBox { x: left_x, y, w: col_w });
                y += 12;
            }
            Kind::Image { src, alt, width, height, link } => {
                let full_src =
                    security::safe_href(src, &base_url).unwrap_or_else(|| src.clone());
                let (iw, ih) = if let Some(dec) = tab.images.get(&full_src) {
                    let max_w = (col_w - 8).min(680);
                    let mut dw = dec.width * zoom / 100;
                    let mut dh = dec.height * zoom / 100;
                    if dw > max_w {
                        dh = (dh as i64 * max_w as i64 / dw as i64).max(24) as i32;
                        dw = max_w;
                    }
                    (dw.max(24), dh.max(24))
                } else {
                    let pw = width.map(|v| (v as i32).clamp(80, 420)).unwrap_or(240);
                    let ph = height.map(|v| (v as i32).clamp(32, 160)).unwrap_or(44);
                    (pw.min(col_w), ph)
                };
                y += 6;
                tab.image_boxes.push(ImageBox {
                    src: full_src,
                    alt: alt.clone(),
                    link: link.clone(),
                    x: left_x,
                    y,
                    w: iw,
                    h: ih,
                });
                y += ih + 10;
            }
            Kind::TableRow { cells, is_header } => {
                let n = cells.len().max(1);
                let cw = (col_w / n as i32).max(60);
                let row_h = (lh + 10).max(26);
                let mut laid = Vec::with_capacity(n);
                for (ci, c) in cells.iter().enumerate() {
                    let cx = left_x + ci as i32 * cw;
                    let w_here = if ci + 1 == n {
                        (left_x + col_w - cx).max(40)
                    } else {
                        cw
                    };
                    laid.push((cx, w_here, c.text.clone(), c.link.clone(), c.is_header));
                }
                tab.table_rows.push(TableRowBox {
                    cells: laid,
                    x: left_x,
                    y,
                    w: col_w,
                    h: row_h,
                    is_header: *is_header,
                });
                y += row_h;
            }
            Kind::FormControl { form_id, kind, value, placeholder, .. } => {
                y += 6;
                let (fw, fh, shown) = match kind {
                    ControlKind::Submit => (
                        150.min(col_w),
                        34,
                        if value.is_empty() {
                            "Submit".to_string()
                        } else {
                            value.clone()
                        },
                    ),
                    _ => (
                        380.min(col_w),
                        32,
                        if placeholder.is_empty() {
                            "Type here…".to_string()
                        } else {
                            placeholder.clone()
                        },
                    ),
                };
                tab.form_boxes.push(super::FormBox {
                    block_idx: bi,
                    form_id: *form_id,
                    kind: *kind,
                    placeholder: shown,
                    x: left_x,
                    y,
                    w: fw,
                    h: fh,
                });
                y += fh + 8;
            }
            _ => {
                let (style, extra_indent, pad_x, row_h, top_gap, bot_gap) = match &block.kind {
                    Kind::Heading(1) => (LineStyle::Heading(1), 0, 0, (lh * 17 / 10).max(28), 14, 10),
                    Kind::Heading(2) => (LineStyle::Heading(2), 0, 0, (lh * 14 / 10).max(24), 12, 8),
                    Kind::Heading(l) => (LineStyle::Heading(*l), 0, 0, (lh * 12 / 10).max(22), 8, 6),
                    Kind::List { depth, .. } => (LineStyle::Normal, (*depth as i32) * 18, 0, lh + 2, 2, 3),
                    Kind::Blockquote => (LineStyle::Blockquote, 14, 12, lh + 3, 6, 8),
                    Kind::CodeBlock => (LineStyle::Code, 6, 10, lh, 6, 8),
                    Kind::NavBar => (LineStyle::Nav, 0, 10, lh + 4, 4, 10),
                    _ => (LineStyle::Normal, 0, 0, lh + 3, 2, 8),
                };
                y += top_gap;

                let box_x = left_x + extra_indent;
                let box_w = (col_w - extra_indent).max(120);
                let text_x = box_x + pad_x;
                let max_x = box_x + box_w - pad_x;

                if style == LineStyle::Code {
                    unsafe { SelectObject(hdc, fonts.code as *mut c_void) };
                    let full_code: String = block.spans.iter().map(|sp| sp.text.as_str()).collect();
                    for raw_line in full_code.lines() {
                        let clipped: String = raw_line.chars().take(120).collect();
                        let rw = unsafe { text_width(hdc, &clipped) };
                        tab.lines.push(RenderedLine {
                            runs: vec![TextRun {
                                x: text_x,
                                w: rw,
                                text: clipped.clone(),
                                link: None,
                                bold: false,
                                italic: false,
                                code: true,
                                underline: false,
                                color: None,
                            }],
                            plain: clipped,
                            y,
                            h: row_h,
                            style,
                            bg: block.bg,
                            box_x,
                            box_w,
                        });
                        y += row_h;
                    }
                    y += bot_gap;
                    continue;
                }

                let mut cur_runs: Vec<TextRun> = Vec::new();
                let mut cur_plain = String::new();
                let mut cx = text_x;

                if let Kind::List { ordered, .. } = &block.kind {
                    let marker = match ordered {
                        Some(n) => format!("{n}. "),
                        None => "• ".to_string(),
                    };
                    unsafe { SelectObject(hdc, fonts.bold as *mut c_void) };
                    let mw = unsafe { text_width(hdc, &marker) };
                    cur_runs.push(TextRun {
                        x: cx,
                        w: mw,
                        text: marker.clone(),
                        link: None,
                        bold: true,
                        italic: false,
                        code: false,
                        underline: false,
                        color: None,
                    });
                    cur_plain.push_str(&marker);
                    cx += mw;
                }

                for sp in &block.spans {
                    let sample_run = TextRun {
                        x: 0,
                        w: 0,
                        text: String::new(),
                        link: sp.link.clone(),
                        bold: sp.bold,
                        italic: sp.italic,
                        code: sp.code,
                        underline: sp.underline,
                        color: sp.color,
                    };
                    let fnt = fonts.for_run(style, &sample_run, false);
                    unsafe { SelectObject(hdc, fnt as *mut c_void) };
                    let space_w = unsafe { text_width(hdc, " ") }.max(4);

                    for word in sp.text.split_whitespace() {
                        let ww = unsafe { text_width(hdc, word) };
                        let need_space = !cur_runs.is_empty() && !cur_plain.ends_with(' ');
                        let add_x = if need_space { space_w } else { 0 };
                        if cx + add_x + ww > max_x && !cur_runs.is_empty() {
                            tab.lines.push(RenderedLine {
                                runs: std::mem::take(&mut cur_runs),
                                plain: std::mem::take(&mut cur_plain),
                                y,
                                h: row_h,
                                style,
                                bg: block.bg,
                                box_x,
                                box_w,
                            });
                            y += row_h;
                            cx = text_x;
                        } else if need_space {
                            cx += space_w;
                            cur_plain.push(' ');
                        }
                        let can_merge = cur_runs.last().is_some_and(|last| {
                            last.link == sp.link
                                && last.bold == sp.bold
                                && last.italic == sp.italic
                                && last.code == sp.code
                                && last.color == sp.color
                                && (last.x + last.w + space_w + 2 >= cx)
                        });
                        if can_merge {
                            let last = cur_runs.last_mut().unwrap();
                            if !last.text.ends_with(' ') {
                                last.text.push(' ');
                            }
                            last.text.push_str(word);
                            last.w = (cx + ww) - last.x;
                        } else {
                            cur_runs.push(TextRun {
                                x: cx,
                                w: ww,
                                text: word.to_string(),
                                link: sp.link.clone(),
                                bold: sp.bold,
                                italic: sp.italic,
                                code: sp.code,
                                underline: sp.underline,
                                color: sp.color,
                            });
                        }
                        cur_plain.push_str(word);
                        cx += ww;
                    }
                }
                if !cur_runs.is_empty() {
                    tab.lines.push(RenderedLine {
                        runs: cur_runs,
                        plain: cur_plain,
                        y,
                        h: row_h,
                        style,
                        bg: block.bg,
                        box_x,
                        box_w,
                    });
                    y += row_h;
                }
                y += bot_gap;
            }
        }
    }

    tab.content_height = y + 48;
    tab.layout_done = true;
}

pub unsafe fn paint_newtab(s: &mut State, hdc: HDC, w: i32, h: i32) {
    let th = s.theme;
    let dpi = s.dpi;
    let top = s.top_h();
    let cx = w / 2;
    let top_y = (h / 7).clamp(top + sc(24, dpi), top + sc(84, dpi));
    let ht = s.anim.hover_t;
    s.ensure_fonts();
    let fptr = s.fonts_ref() as *const Fonts;

    unsafe {
        let fonts = &*fptr;
        SelectObject(hdc, fonts.h1 as *mut c_void);
        text_at(hdc, cx - sc(220, dpi), top_y, sc(440, dpi), sc(40, dpi), "Lumen", th.text, true);
        SelectObject(hdc, fonts.ui as *mut c_void);
        text_at(
            hdc,
            cx - sc(360, dpi),
            top_y + sc(40, dpi),
            sc(720, dpi),
            sc(22, dpi),
            "High-DPI · Edge Address Bar · 1-Click Chrome & Firefox Store · Adaptive EcoQoS",
            th.dim,
            true,
        );

        let sw = (w - sc(160, dpi)).clamp(sc(320, dpi), sc(620, dpi));
        let sx = cx - sw / 2;
        let sy = top_y + sc(76, dpi);
        let sh = sc(44, dpi);
        let sr = RECT { left: sx, top: sy, right: sx + sw, bottom: sy + sh };
        fill_round_border(hdc, &sr, th.surface, th.border, 1, 22);
        draw_icon(hdc, Icon::Search, sx + sc(24, dpi), sy + sh / 2, sc(14, dpi), th.accent);
        let eng = crate::store::SEARCH_ENGINES
            .get(s.settings.search_engine)
            .unwrap_or(&crate::store::SEARCH_ENGINES[0])
            .0;
        SelectObject(hdc, fonts.ui as *mut c_void);
        text_at(
            hdc,
            sx + sc(44, dpi),
            sy + sc(10, dpi),
            sw - sc(64, dpi),
            sc(24, dpi),
            &format!("Search ({eng}) or enter URL…"),
            th.dim,
            false,
        );
        s.newtab_search_rect = Some((sr.left, sr.top, sr.right, sr.bottom));

        let engine_pills: [(usize, &str); 7] = [
            (0, "DuckDuckGo Lite"),
            (1, "Google"),
            (2, "Bing"),
            (4, "Brave"),
            (5, "Startpage"),
            (6, "Yahoo"),
            (7, "Wikipedia"),
        ];
        SelectObject(hdc, fonts.ui_small as *mut c_void);
        let ep_h = sc(26, dpi);
        let ep_gap = sc(8, dpi);
        let ep_y = sy + sh + sc(10, dpi);
        let mut ep_widths = Vec::with_capacity(engine_pills.len());
        let mut ep_total = 0i32;
        for (_, label) in &engine_pills {
            let pw = (text_width(hdc, label) + sc(22, dpi)).max(sc(58, dpi));
            ep_total += pw;
            ep_widths.push(pw);
        }
        ep_total += ep_gap * (engine_pills.len() as i32 - 1);
        let mut ex = cx - ep_total / 2;
        for (i, (eng_idx, label)) in engine_pills.iter().enumerate() {
            let pw = ep_widths[i];
            let er = RECT { left: ex, top: ep_y, right: ex + pw, bottom: ep_y + ep_h };
            let active_eng = s.settings.search_engine == *eng_idx;
            let p_idx = s.newtab_pill_rects.len();
            let hov = s.hover == HoverTarget::NewTabPill(p_idx);
            let bg = if active_eng {
                blend(th.surface, th.accent, 0.22)
            } else if hov {
                blend(th.surface, th.hover_bg, ht)
            } else {
                th.surface
            };
            let bd = if active_eng {
                th.accent
            } else if hov {
                blend(th.border, th.border_focus, ht)
            } else {
                th.border
            };
            fill_round_border(hdc, &er, bg, bd, 1, 13);
            let tc = if active_eng || hov { th.accent } else { th.dim };
            text_at(hdc, er.left + sc(6, dpi), er.top, pw - sc(12, dpi), ep_h, label, tc, true);
            s.newtab_pill_rects.push((
                er.left,
                er.top,
                er.right,
                er.bottom,
                format!("action:engine:{eng_idx}"),
            ));
            ex += pw + ep_gap;
        }

        let card_w = sc(184, dpi);
        let card_h = sc(86, dpi);
        let gap = sc(14, dpi);
        let cols = if w >= sc(820, dpi) { 4 } else { 2 };
        let grid_w = card_w * cols + gap * (cols - 1);
        let gx0 = cx - grid_w / 2;
        let gy0 = sy + sc(98, dpi);

        for (i, (title, sub, url, _is_pro)) in SPEED_DIAL.iter().enumerate() {
            let col = (i as i32) % cols;
            let row = (i as i32) / cols;
            let x = gx0 + col * (card_w + gap);
            let y = gy0 + row * (card_h + gap);
            let hov = s.hover == HoverTarget::SpeedDial(i);
            let cr = RECT { left: x, top: y, right: x + card_w, bottom: y + card_h };
            fill_round_border(
                hdc,
                &cr,
                if hov { blend(th.surface, th.hover_bg, ht) } else { th.surface },
                if hov { blend(th.border, th.border_focus, ht) } else { th.border },
                1,
                12,
            );
            let ic = favicon_color(title);
            let c_ico = sc(38, dpi);
            fill_round(
                hdc,
                &RECT {
                    left: x + sc(12, dpi),
                    top: y + sc(22, dpi),
                    right: x + sc(12, dpi) + c_ico,
                    bottom: y + sc(22, dpi) + c_ico,
                },
                ic,
                c_ico / 2,
            );
            SelectObject(hdc, fonts.ui_bold as *mut c_void);
            let init: String = title.chars().take(1).collect();
            text_at(hdc, x + sc(12, dpi), y + sc(22, dpi), c_ico, c_ico, &init, rgb(255, 255, 255), true);
            text_at(hdc, x + sc(58, dpi), y + sc(20, dpi), card_w - sc(66, dpi), sc(22, dpi), title, th.text, false);
            SelectObject(hdc, fonts.ui_small as *mut c_void);
            text_at(hdc, x + sc(58, dpi), y + sc(44, dpi), card_w - sc(66, dpi), sc(18, dpi), sub, th.dim, false);

            s.speed_dial_rects
                .push((cr.left, cr.top, cr.right, cr.bottom, (*url).to_string()));
        }

        let pills = [
            (Icon::Import, "Import from Chrome / Edge", "lumen://import"),
            (Icon::Puzzle, "Chrome & Firefox Extensions", "lumen://extensions"),
            (Icon::Gear, "Settings & Compression", "lumen://settings"),
        ];
        let pw = sc(256, dpi);
        let pgap = sc(12, dpi);
        let py = gy0 + 2 * (card_h + gap) + sc(18, dpi);
        let px0 = cx - (pw * 3 + pgap * 2) / 2;
        SelectObject(hdc, fonts.ui_small as *mut c_void);
        for (i, (icon, label, url)) in pills.iter().enumerate() {
            let x = px0 + i as i32 * (pw + pgap);
            let ph = sc(32, dpi);
            let pr = RECT { left: x, top: py, right: x + pw, bottom: py + ph };
            let p_idx = s.newtab_pill_rects.len();
            let hov = s.hover == HoverTarget::NewTabPill(p_idx);
            fill_round_border(
                hdc,
                &pr,
                if hov { blend(th.surface, th.hover_bg, ht) } else { th.surface },
                if hov { blend(th.border, th.border_focus, ht) } else { th.border },
                1,
                16,
            );
            draw_icon(hdc, *icon, pr.left + sc(18, dpi), pr.top + ph / 2, sc(12, dpi), th.accent);
            text_at(hdc, pr.left + sc(28, dpi), pr.top, pw - sc(36, dpi), ph, label, th.accent, true);
            s.newtab_pill_rects
                .push((pr.left, pr.top, pr.right, pr.bottom, (*url).to_string()));
        }

        let (pc, pb, ic, ib) = cache::stats();
        let footer = format!(
            "Cache: {pc} pages ({} KB), {ic} images ({} KB)  ·  Adblock: {} blocked  ·  Detected browsers: {}  ·  F12: DevTools",
            pb / 1024,
            ib / 1024,
            s.wv.adblock_count(),
            s.import_browsers_count
        );
        text_at(hdc, PAD * 2, h - 34, w - PAD * 4, 20, &footer, th.dim, true);
    }
}

pub unsafe fn paint_search_results(s: &mut State, hdc: HDC, w: i32, h: i32) {
    let th = s.theme;
    let dpi = s.dpi;
    let top = s.top_h();
    let x = search_left_x(w, dpi);
    let tw = (w - x - SCROLLBAR_W - PAD * 3).min(sc(740, dpi)).max(240);
    let yv = top + 26 - s.tabs[s.active].scroll;
    s.ensure_fonts();
    let fptr = s.fonts_ref() as *const Fonts;
    let t = &s.tabs[s.active];

    unsafe {
        let fonts = &*fptr;
        SelectObject(hdc, fonts.ui as *mut c_void);
        let mut cur = x;
        for (i, label) in VERTICALS.iter().enumerate() {
            let vw = vertical_w(label);
            let clr = if i == s.vertical { th.text } else { th.dim };
            text_at(hdc, cur, yv, vw, 20, label, clr, false);
            if i == s.vertical {
                fill_rect(
                    hdc,
                    &RECT { left: cur, top: yv + 20, right: cur + vw - 10, bottom: yv + 22 },
                    th.accent,
                );
            }
            cur += vw;
        }
        hline(hdc, 0, yv + 24, w - SCROLLBAR_W, th.border);

        let mut y = yv + 34;
        for hit in &t.doc.results {
            if y > h + 32 {
                break;
            }
            let y0 = y;
            let src = source_name(&hit.display);
            let host = hit.display.split('/').next().unwrap_or("").to_string();
            let hov = matches!(&s.hover, HoverTarget::Link(u) if u == &hit.url);

            if hov {
                fill_round(
                    hdc,
                    &RECT { left: x - 10, top: y0 - 6, right: x + tw + 10, bottom: y0 + 104 },
                    th.surface,
                    10,
                );
            }

            let ir = RECT { left: x, top: y0, right: x + 26, bottom: y0 + 26 };
            fill_round(hdc, &ir, favicon_color(&host), 13);
            let initial: String = src.chars().take(1).collect();
            SelectObject(hdc, fonts.ui_bold as *mut c_void);
            text_at(hdc, x, y0 + 1, 26, 24, &initial, rgb(18, 20, 24), true);

            let tx = x + 36;
            SelectObject(hdc, fonts.ui_bold as *mut c_void);
            let sh1 = draw_wrapped(hdc, &src, tx, y0, tw - 36, th.text);
            SelectObject(hdc, fonts.ui_small as *mut c_void);
            let uh = draw_wrapped(hdc, &hit.display, tx, y0 + sh1 + 2, tw - 36, th.dim);
            y = y0 + (sh1 + uh).max(26) + 8;

            SelectObject(hdc, fonts.h3 as *mut c_void);
            let th_h = draw_wrapped(hdc, &hit.title, x, y, tw, th.accent);
            y += th_h + 4;

            SelectObject(hdc, fonts.normal as *mut c_void);
            let sh = draw_wrapped(hdc, &hit.snippet, x, y, tw, th.text);
            y += sh + 16;

            s.hit_regions.push((x, y0, x + tw, y - 10, hit.url.clone()));
            if y < h {
                hline(hdc, x, y - 8, x + tw, th.border);
            }
        }
    }
}

pub unsafe fn paint_document(s: &State, hdc: HDC, h: i32) {
    let th = s.theme;
    let top = s.top_h();
    let fonts = s.fonts_ref();
    let t = &s.tabs[s.active];
    let scroll = t.scroll;
    let base_y = top + 22;
    let q = s.find_query.to_ascii_lowercase();
    let (sel_lo, sel_hi) = match (s.sel_start_line, s.sel_end_line) {
        (Some(a), Some(b)) => (Some(a.min(b)), Some(a.max(b))),
        _ => (None, None),
    };

    unsafe {
        for hr in &t.hr_boxes {
            let y = base_y + hr.y - scroll;
            if y >= top + 16 && y <= h {
                hline(hdc, hr.x, y, hr.x + hr.w, th.border);
            }
        }

        for ib in &t.image_boxes {
            let y = base_y + ib.y - scroll;
            if y + ib.h < top + 16 || y > h {
                continue;
            }
            if let Some(dec) = t.images.get(&ib.src) {
                image::draw_bitmap(hdc, dec, ib.x, y, ib.w, ib.h);
                let pen = CreatePen(PS_SOLID, 1, th.border);
                let op = SelectObject(hdc, pen as *mut c_void);
                MoveToEx(hdc, ib.x, y, std::ptr::null_mut());
                LineTo(hdc, ib.x + ib.w, y);
                LineTo(hdc, ib.x + ib.w, y + ib.h);
                LineTo(hdc, ib.x, y + ib.h);
                LineTo(hdc, ib.x, y);
                SelectObject(hdc, op);
                DeleteObject(pen as *mut c_void);
            } else {
                let r = RECT { left: ib.x, top: y, right: ib.x + ib.w, bottom: y + ib.h };
                fill_round_border(hdc, &r, th.surface, th.border, 1, 8);
                SelectObject(hdc, fonts.ui_small as *mut c_void);
                let lbl = if ib.alt.is_empty() {
                    "Loading image…".to_string()
                } else {
                    ib.alt.clone()
                };
                text_at(hdc, ib.x + 10, y, ib.w - 20, ib.h, &lbl, th.dim, true);
            }
        }

        for tr in &t.table_rows {
            let y = base_y + tr.y - scroll;
            if y + tr.h < top + 16 || y > h {
                continue;
            }
            let bg = if tr.is_header { th.surface } else { th.main_bg };
            fill_rect(hdc, &RECT { left: tr.x, top: y, right: tr.x + tr.w, bottom: y + tr.h }, bg);
            hline(hdc, tr.x, y + tr.h - 1, tr.x + tr.w, th.border);
            for (cx, cw, txt, link, is_hdr) in &tr.cells {
                SelectObject(hdc, if *is_hdr { fonts.bold } else { fonts.normal } as *mut c_void);
                let clr = if link.is_some() { th.accent } else { th.text };
                text_at(hdc, *cx + 8, y, *cw - 14, tr.h, txt, clr, false);
                fill_rect(hdc, &RECT { left: *cx, top: y, right: *cx + 1, bottom: y + tr.h }, th.border);
            }
        }

        for fb in &t.form_boxes {
            let y = base_y + fb.y - scroll;
            if y + fb.h < top + 16 || y > h {
                continue;
            }
            let r = RECT { left: fb.x, top: y, right: fb.x + fb.w, bottom: y + fb.h };
            match fb.kind {
                ControlKind::Submit => {
                    let hov = s.hover == HoverTarget::Form(fb.block_idx);
                    let fill = if hov { blend(th.accent, th.text, 0.15) } else { th.accent };
                    fill_round(hdc, &r, fill, 8);
                    SelectObject(hdc, fonts.ui_bold as *mut c_void);
                    text_at(hdc, fb.x, y, fb.w, fb.h, &fb.placeholder, rgb(18, 20, 24), true);
                }
                ControlKind::TextInput | ControlKind::Password => {
                    let focused = s.focused_form == Some(fb.block_idx);
                    fill_round_border(
                        hdc,
                        &r,
                        if focused { th.field_focus } else { th.field_bg },
                        if focused { th.border_focus } else { th.border },
                        if focused { 2 } else { 1 },
                        8,
                    );
                    let val = t.form_values.get(&fb.block_idx).map(|v| v.as_str()).unwrap_or("");
                    let shown = if val.is_empty() {
                        fb.placeholder.clone()
                    } else if fb.kind == ControlKind::Password {
                        "•".repeat(val.chars().count())
                    } else {
                        val.to_string()
                    };
                    SelectObject(hdc, fonts.ui as *mut c_void);
                    text_at(
                        hdc,
                        fb.x + 10,
                        y,
                        fb.w - 20,
                        fb.h,
                        &shown,
                        if val.is_empty() { th.dim } else { th.text },
                        false,
                    );
                    if focused && s.blink_on {
                        let tw_v = if val.is_empty() { 0 } else { text_width(hdc, &shown) };
                        let cx = (fb.x + 10 + tw_v).min(fb.x + fb.w - 8);
                        fill_rect(
                            hdc,
                            &RECT { left: cx, top: y + 6, right: cx + 2, bottom: y + fb.h - 6 },
                            th.text,
                        );
                    }
                }
            }
        }

        for (li, line) in t.lines.iter().enumerate() {
            let y = base_y + line.y - scroll;
            if y + line.h < top + 16 || y > h {
                continue;
            }
            match line.style {
                LineStyle::Code => {
                    fill_rect(
                        hdc,
                        &RECT { left: line.box_x, top: y, right: line.box_x + line.box_w, bottom: y + line.h },
                        th.code_bg,
                    );
                }
                LineStyle::Blockquote => {
                    fill_rect(
                        hdc,
                        &RECT { left: line.box_x, top: y, right: line.box_x + line.box_w, bottom: y + line.h },
                        th.surface,
                    );
                    fill_rect(
                        hdc,
                        &RECT { left: line.box_x, top: y, right: line.box_x + 4, bottom: y + line.h },
                        th.accent,
                    );
                }
                LineStyle::Nav => {
                    fill_round(
                        hdc,
                        &RECT { left: line.box_x, top: y - 1, right: line.box_x + line.box_w, bottom: y + line.h },
                        th.surface,
                        6,
                    );
                }
                _ => {
                    if let Some(bg) = line.bg {
                        fill_rect(
                            hdc,
                            &RECT { left: line.box_x, top: y, right: line.box_x + line.box_w, bottom: y + line.h },
                            bg,
                        );
                    }
                }
            }

            if let (Some(lo), Some(hi)) = (sel_lo, sel_hi) {
                if li >= lo && li <= hi {
                    fill_rect(
                        hdc,
                        &RECT { left: line.box_x, top: y, right: line.box_x + line.box_w, bottom: y + line.h },
                        th.select_bg,
                    );
                }
            }

            let find_hit = !q.is_empty() && line.plain.to_ascii_lowercase().contains(&q);
            if find_hit {
                fill_rect(
                    hdc,
                    &RECT { left: line.box_x - 2, top: y, right: line.box_x + line.box_w, bottom: y + line.h },
                    th.find_bg,
                );
            }

            for run in &line.runs {
                let hovered = run.link.as_ref().is_some_and(|l| {
                    let r = if l.starts_with("action:") || l.starts_with("lumen://") {
                        l.clone()
                    } else {
                        net::resolve(&t.final_url, l)
                    };
                    matches!(&s.hover, HoverTarget::Link(hu) if hu == &r)
                });
                let fnt = fonts.for_run(line.style, run, hovered);
                SelectObject(hdc, fnt as *mut c_void);

                if run.code && line.style != LineStyle::Code {
                    fill_round(
                        hdc,
                        &RECT { left: run.x - 2, top: y + 1, right: run.x + run.w + 2, bottom: y + line.h - 2 },
                        th.code_bg,
                        3,
                    );
                }

                let clr = if find_hit {
                    th.gold
                } else if run.link.is_some() {
                    th.accent
                } else if let Some(c) = run.color {
                    c
                } else if matches!(line.style, LineStyle::Heading(_)) {
                    th.heading
                } else {
                    th.text
                };

                let wtxt = wide(&run.text);
                windows_sys::Win32::Graphics::Gdi::SetTextColor(hdc, clr);
                TextOutW(hdc, run.x, y + 1, wtxt.as_ptr(), wtxt.len() as i32 - 1);
            }

            if matches!(line.style, LineStyle::Heading(1 | 2)) {
                hline(hdc, line.box_x, y + line.h - 1, line.box_x + line.box_w, th.border);
            }
        }
    }
}

pub unsafe fn paint_scrollbar(s: &State, hdc: HDC, w: i32, h: i32) {
    let top = s.top_h();
    let t = &s.tabs[s.active];
    let view_h = (h - top).max(1);
    let total_h = if !t.doc.results.is_empty() {
        (t.doc.results.len() as i32 * 140).max(view_h)
    } else {
        t.content_height.max(view_h)
    };
    if total_h <= view_h {
        return;
    }
    let th = s.theme;
    let sx = w - SCROLLBAR_W;
    unsafe {
        fill_rect(hdc, &RECT { left: sx, top, right: w, bottom: h }, th.scroll_track);
        let thumb_h = ((view_h as i64 * view_h as i64) / total_h as i64).clamp(28, view_h as i64) as i32;
        let max_scroll = (total_h - view_h).max(1);
        let thumb_y = top + ((t.scroll as i64 * (view_h - thumb_h) as i64) / max_scroll as i64) as i32;
        let clr = if s.dragging_scroll || s.hover == HoverTarget::Scrollbar {
            th.accent
        } else {
            th.scroll_thumb
        };
        fill_round(
            hdc,
            &RECT { left: sx + 2, top: thumb_y + 2, right: w - 2, bottom: thumb_y + thumb_h - 2 },
            clr,
            3,
        );
    }
}
