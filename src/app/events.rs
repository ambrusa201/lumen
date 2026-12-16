//! Win32 window message handler (`wnd_proc`) and input event processing.

use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{HDC, InvalidateRect};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, IDC_ARROW, IDC_HAND, IDC_IBEAM, IsIconic, IsZoomed,
    LoadCursorW, PostQuitMessage, SWP_NOACTIVATE, SWP_NOZORDER, SetCursor, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CHAR, WM_CLOSE, WM_CREATE, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WM_SIZE, WM_TIMER,
};

use crate::html::ControlKind;
use crate::theme::to_argb;
use crate::ui::hit::{
    ContextMenu, ContextTarget, HoverTarget, ext_popup_visible_count, field_rect, hit_test,
    tab_width, visible_bookmarks_count,
};
use crate::ui::popups::{MENU_ITEMS, PROFILE_ITEMS};
use crate::ui::{
    EngineMode, PAD, SCROLLBAR_W, SPEED_DIAL, TIMER_ID, VERTICALS, bar_h, host_of, paint_buffered,
    sc, search_left_x, tab_h, vertical_w,
};
use crate::webview::WvEvent;
use crate::{clipboard, extstore, image, memopt, net, store};

use super::nav::{
    apply_page_response, build_omnibox, close_tab, count_find, execute_menu_item, go_history,
    handle_action, handle_shortcut, jump_to_find, navigate, navigate_full, new_tab,
    new_tab_with_url, open_devtools_for_active, refresh_internal_if_needed, reopen_closed_tab,
    selected_text, spawn_store_install, spawn_store_url, submit_form, toggle_active_engine,
};
use super::state::{ExtJobResult, State};

unsafe fn state_ptr(hwnd: HWND) -> *mut State {
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State }
}

pub unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        0x0083 => {
            if wparam != 0 {
                unsafe {
                    if IsZoomed(hwnd) != 0 {
                        let rc = &mut *(lparam as *mut RECT);
                        let frame = GetSystemMetrics(32) + GetSystemMetrics(92);
                        rc.left += frame;
                        rc.top += frame;
                        rc.right -= frame;
                        rc.bottom -= frame;
                    }
                }
                return 0;
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        0x0084 => on_nchittest(hwnd, lparam),
        0x02E0 => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                let s = unsafe { &mut *p };
                let new_dpi = ((wparam as u32) & 0xffff) as i32;
                if (72..=384).contains(&new_dpi) {
                    s.dpi = new_dpi;
                }
                let rc = unsafe { &*(lparam as *const RECT) };
                unsafe {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        rc.left,
                        rc.top,
                        rc.right - rc.left,
                        rc.bottom - rc.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                for t in &mut s.tabs {
                    t.layout_done = false;
                }
                let b = s.wv_bounds();
                s.wv.set_bounds(b);
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            }
            0
        }
        WM_CREATE => {
            let cs = unsafe { &*(lparam as *const CREATESTRUCTW) };
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
                SetTimer(hwnd, TIMER_ID, 40, None);
            }
            if std::env::var("LUMEN_QUIET").is_ok() {
                unsafe { ShowWindow(hwnd, 6) };
            }
            0
        }
        WM_DESTROY => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                unsafe { (*p).wv.close_ext_ui() };
            }
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_SIZE => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                let s = unsafe { &mut *p };
                let ww = (lparam as i32) & 0xffff;
                let hh = ((lparam >> 16) as i32) & 0xffff;
                if ww >= 320 && hh >= 240 && unsafe { IsIconic(hwnd) } == 0 {
                    s.size = (ww, hh);
                    let b = s.wv_bounds();
                    s.wv.set_bounds(b);
                    for t in &mut s.tabs {
                        t.layout_done = false;
                    }
                    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                }
            }
            0
        }
        0x0318 => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() && wparam != 0 {
                let s = unsafe { &mut *p };
                unsafe { paint_buffered(s, wparam as HDC) };
                return 1;
            }
            0
        }
        WM_SETCURSOR => on_setcursor(hwnd, msg, wparam, lparam),
        WM_MOUSEMOVE => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                on_mouse_move(unsafe { &mut *p }, hwnd, lparam);
            }
            0
        }
        WM_LBUTTONUP => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                let s = unsafe { &mut *p };
                s.dragging_scroll = false;
                s.selecting = false;
            }
            0
        }
        WM_MBUTTONDOWN => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                let s = unsafe { &mut *p };
                let x = (lparam as i16) as i32;
                let y = ((lparam >> 16) as i16) as i32;
                match hit_test(s, x, y) {
                    HoverTarget::Tab(i) | HoverTarget::TabClose(i) => close_tab(s, i),
                    HoverTarget::Link(u) => new_tab_with_url(s, &u, false),
                    HoverTarget::Bookmark(i) => {
                        if let Some(b) = s.bookmarks.get(i).cloned() {
                            new_tab_with_url(s, &b.url, false);
                        }
                    }
                    _ => {}
                }
            }
            0
        }
        WM_RBUTTONDOWN => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                on_rbutton_down(unsafe { &mut *p }, hwnd, lparam);
            }
            0
        }
        WM_CHAR => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                on_char(unsafe { &mut *p }, hwnd, wparam);
            }
            0
        }
        WM_KEYDOWN => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                on_key_down(unsafe { &mut *p }, hwnd, wparam);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                return on_lbutton_down(unsafe { &mut *p }, hwnd, lparam);
            }
            0
        }
        WM_MOUSEWHEEL => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                let s = unsafe { &mut *p };
                if s.tabs[s.active].engine == EngineMode::Lite {
                    let delta = ((wparam >> 16) as i16) as i32;
                    let ctrl = (unsafe { GetKeyState(0x11) } as u16 & 0x8000) != 0;
                    if ctrl {
                        s.zoom = (s.zoom + if delta > 0 { 10 } else { -10 }).clamp(50, 200);
                        for t in &mut s.tabs {
                            t.layout_done = false;
                        }
                    } else {
                        let top = s.top_h();
                        let t = &mut s.tabs[s.active];
                        let view_h = (s.size.1 - top).max(100);
                        let max_s = (t.content_height - view_h).max(0);
                        let bound = if !t.doc.results.is_empty() {
                            (t.doc.results.len() as i32 * 140).max(max_s)
                        } else {
                            max_s
                        };
                        t.scroll = (t.scroll - delta / 2).clamp(0, bound);
                    }
                    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                }
            }
            0
        }
        WM_TIMER => {
            let p = unsafe { state_ptr(hwnd) };
            if !p.is_null() {
                on_timer(unsafe { &mut *p }, hwnd);
            }
            0
        }
        WM_PAINT => {
            let p = unsafe { state_ptr(hwnd) };
            if p.is_null() {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            let s = unsafe { &mut *p };
            unsafe {
                let mut ps: windows_sys::Win32::Graphics::Gdi::PAINTSTRUCT = std::mem::zeroed();
                let hdc = windows_sys::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
                paint_buffered(s, hdc);
                windows_sys::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn on_nchittest(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let p = unsafe { state_ptr(hwnd) };
    if p.is_null() {
        return unsafe { DefWindowProcW(hwnd, 0x0084, 0, lparam) };
    }
    let s = unsafe { &*p };
    let sx = (lparam as i16) as i32;
    let sy = ((lparam >> 16) as i16) as i32;
    let mut wr: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetWindowRect(hwnd, &mut wr) };
    let rx = sx - wr.left;
    let ry = sy - wr.top;
    let ww = wr.right - wr.left;
    let wh = wr.bottom - wr.top;
    let dpi = s.dpi;
    let b = sc(6, dpi);
    if unsafe { IsZoomed(hwnd) } == 0 {
        let left = rx < b;
        let right = rx >= ww - b;
        let top = ry < b;
        let bot = ry >= wh - b;
        if top && left { return 13; }
        if top && right { return 14; }
        if bot && left { return 16; }
        if bot && right { return 17; }
        if left { return 10; }
        if right { return 11; }
        if top { return 12; }
        if bot { return 15; }
    }
    let th_px = tab_h(dpi);
    if ry >= 0 && ry < th_px {
        let bx0 = sc(40, dpi);
        let tw = tab_width(s.tabs.len(), s.size.0, dpi);
        let tabs_end = bx0 + s.tabs.len() as i32 * tw + th_px;
        if rx >= sc(38, dpi) && rx >= tabs_end && rx < s.size.0 - sc(138, dpi) {
            return 2;
        }
    }
    1
}

fn on_setcursor(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let p = unsafe { state_ptr(hwnd) };
    if !p.is_null() && ((lparam as u32) & 0xffff) == 1 {
        let s = unsafe { &*p };
        let id = match &s.hover {
            HoverTarget::Link(_)
            | HoverTarget::Button(_)
            | HoverTarget::Tab(_)
            | HoverTarget::TabClose(_)
            | HoverTarget::NewTab
            | HoverTarget::Bookmark(_)
            | HoverTarget::BookmarkOverflowItem(_)
            | HoverTarget::MenuItem(_)
            | HoverTarget::ProfileItem(_)
            | HoverTarget::ExtItem(_)
            | HoverTarget::ContextItem(_)
            | HoverTarget::OmniItem(_)
            | HoverTarget::SpeedDial(_)
            | HoverTarget::NewTabPill(_) => IDC_HAND,
            HoverTarget::Form(bi) => {
                let is_btn = s.tabs[s.active]
                    .form_boxes
                    .iter()
                    .any(|f| f.block_idx == *bi && f.kind == ControlKind::Submit);
                if is_btn { IDC_HAND } else { IDC_IBEAM }
            }
            _ => IDC_ARROW,
        };
        unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), id)) };
        return 1;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn on_mouse_move(s: &mut State, hwnd: HWND, lparam: LPARAM) {
    let x = (lparam as i16) as i32;
    let y = ((lparam >> 16) as i16) as i32;

    if s.dragging_scroll {
        let top = s.top_h();
        let t = &mut s.tabs[s.active];
        let view_h = (s.size.1 - top).max(100);
        let max_scroll = (t.content_height - view_h).max(0);
        if max_scroll > 0 {
            let frac = ((y - top - s.scroll_drag_offset) as f32 / view_h as f32).clamp(0.0, 1.0);
            t.scroll = (frac * max_scroll as f32) as i32;
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
        }
        return;
    }

    if s.selecting && y >= s.top_h() {
        let top = s.top_h();
        let t = &mut s.tabs[s.active];
        let py = y - top - 26 + t.scroll;
        if let Some((idx, _)) = t
            .lines
            .iter()
            .enumerate()
            .find(|(_, l)| py >= l.y && py < l.y + l.h)
        {
            if s.sel_end_line != Some(idx) {
                s.sel_end_line = Some(idx);
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            }
        }
        return;
    }

    let new_hover = hit_test(s, x, y);
    if new_hover != s.hover {
        match &new_hover {
            HoverTarget::Link(u) => {
                s.hover_url = Some(u.clone());
                s.hover_since = Some(Instant::now());
            }
            _ => {
                s.hover_url = None;
                s.hover_since = None;
            }
        }
        s.hover = new_hover;
        s.anim.on_hover_change();
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }
}

fn on_rbutton_down(s: &mut State, hwnd: HWND, lparam: LPARAM) {
    let x = (lparam as i16) as i32;
    let y = ((lparam >> 16) as i16) as i32;
    s.close_overlays();

    let dpi = s.dpi;
    let th_px = tab_h(dpi);
    let bh_px = bar_h(dpi);
    let hit = hit_test(s, x, y);

    let (target, items): (ContextTarget, Vec<(String, &'static str)>) = match hit {
        HoverTarget::Tab(ti) | HoverTarget::TabClose(ti) if ti < s.tabs.len() => {
            let tid = s.tabs[ti].id;
            let ka = s.tabs[ti].keep_awake || s.wv.is_keep_awake(tid);
            let muted = s.wv.is_muted(tid);
            (
                ContextTarget::Tab(ti),
                vec![
                    ("New Tab to the Right".into(), "tab_new_next"),
                    ("Duplicate Tab".into(), "tab_dup"),
                    ("Reload Tab".into(), "tab_reload"),
                    (
                        if ka {
                            "Disable Keep Awake".into()
                        } else {
                            "Keep Tab Awake for Audio".into()
                        },
                        "tab_keep_awake",
                    ),
                    (
                        if muted {
                            "Unmute Tab".into()
                        } else {
                            "Mute Tab".into()
                        },
                        "tab_mute",
                    ),
                    ("Close Other Tabs".into(), "tab_close_others"),
                    ("Reopen Closed Tab".into(), "reopen_tab"),
                    ("Close Tab".into(), "tab_close"),
                ],
            )
        }
        HoverTarget::Bookmark(bi) if bi < s.bookmarks.len() => (
            ContextTarget::Bookmark(bi),
            vec![
                ("Open Bookmark".into(), "bm_open"),
                ("Open in New Tab".into(), "bm_open_tab"),
                ("Copy Bookmark URL".into(), "bm_copy"),
                ("Delete Bookmark".into(), "bm_delete"),
                ("Manage Bookmarks".into(), "bm_manage"),
            ],
        ),
        HoverTarget::SpeedDial(si) if si < SPEED_DIAL.len() => (
            ContextTarget::SpeedDial(si),
            vec![
                (format!("Open {}", SPEED_DIAL[si].0), "sd_open"),
                ("Open in New Tab".into(), "sd_open_tab"),
                ("Copy URL".into(), "sd_copy"),
            ],
        ),
        HoverTarget::Link(u) => (
            ContextTarget::Link(u),
            vec![
                ("Open Link in New Tab".into(), "open_tab"),
                ("Copy Link Address".into(), "copy_link"),
                ("Back".into(), "back"),
                ("Forward".into(), "forward"),
                ("Reload".into(), "reload"),
                ("Developer Tools (F12)".into(), "devtools"),
            ],
        ),
        _ => {
            let (fx, fw) = field_rect(s.size.0, dpi);
            if y >= th_px && y < th_px + bh_px && x >= fx && x < fx + fw {
                (
                    ContextTarget::AddressBar,
                    vec![
                        ("Paste and Go".into(), "addr_paste_go"),
                        ("Paste".into(), "addr_paste"),
                        ("Copy Current URL".into(), "addr_copy"),
                        ("Select All".into(), "addr_select_all"),
                        ("Search Engine Settings…".into(), "addr_search_settings"),
                    ],
                )
            } else {
                let mut v = Vec::new();
                if !selected_text(s).is_empty() {
                    v.push(("Copy Selection".into(), "copy_sel"));
                }
                v.push(("Back".into(), "back"));
                v.push(("Forward".into(), "forward"));
                v.push(("Reload (F5)".into(), "reload"));
                v.push(("Add to Bookmarks".into(), "save_bm"));
                v.push(("Find in Page (Ctrl+F)".into(), "find"));
                v.push(("Switch Engine (Lite / Pro)".into(), "engine"));
                v.push(("Developer Tools (F12)".into(), "devtools"));
                v.push(("Toggle Theme".into(), "theme"));
                (ContextTarget::Page, v)
            }
        }
    };

    s.last_ctx_kind = target.kind_str();
    s.last_ctx_items = items.len();
    let cm_w = sc(244, dpi);
    let row_h = sc(28, dpi);
    let mx = x.min(s.size.0 - cm_w - 6).max(4);
    let min_y = if y < th_px { th_px } else { 4 };
    let my = y
        .min(s.size.1 - (items.len() as i32 * row_h + 16))
        .max(min_y);
    s.context_menu = Some(ContextMenu {
        x: mx,
        y: my,
        target,
        items,
    });
    s.anim.on_popup_open();
    s.sync_webview();
    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn clamp_char_boundary(s: &str, mut pos: usize) -> usize {
    pos = pos.min(s.len());
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn prev_word_boundary(text: &str, pos: usize) -> usize {
    let mut cur = clamp_char_boundary(text, pos);
    while cur > 0 {
        let Some((idx, c)) = text[..cur].char_indices().last() else {
            break;
        };
        if !c.is_whitespace() {
            break;
        }
        cur = idx;
    }
    if cur == 0 {
        return 0;
    }
    let word_run = text[..cur]
        .char_indices()
        .last()
        .map(|(_, c)| is_word_char(c))
        .unwrap_or(false);
    while cur > 0 {
        let Some((idx, c)) = text[..cur].char_indices().last() else {
            break;
        };
        if c.is_whitespace() || is_word_char(c) != word_run {
            break;
        }
        cur = idx;
    }
    cur
}

fn next_word_boundary(text: &str, pos: usize) -> usize {
    let mut cur = clamp_char_boundary(text, pos);
    while cur < text.len() {
        let Some((_, c)) = text[cur..].char_indices().next() else {
            break;
        };
        if !c.is_whitespace() {
            break;
        }
        cur += c.len_utf8();
    }
    if cur >= text.len() {
        return text.len();
    }
    let word_run = text[cur..]
        .char_indices()
        .next()
        .map(|(_, c)| is_word_char(c))
        .unwrap_or(false);
    while cur < text.len() {
        let Some((_, c)) = text[cur..].char_indices().next() else {
            break;
        };
        if c.is_whitespace() || is_word_char(c) != word_run {
            break;
        }
        cur += c.len_utf8();
    }
    cur
}

fn on_char(s: &mut State, hwnd: HWND, wparam: WPARAM) {
    let ch = wparam as u16;
    if (ch < 32 && ch != 8 && ch != 13) || ch == 0x7F {
        return;
    }
    let ctrl_down = (unsafe { GetKeyState(0x11) } as u16 & 0x8000) != 0;
    if ch == 8 && ctrl_down {
        return;
    }
    if s.find_active {
        if ch == 13 {
            jump_to_find(s, 1);
        } else if ch == 8 {
            s.find_query.pop();
            s.find_idx = 0;
            s.find_matches = count_find(&s.tabs[s.active].lines, &s.find_query);
        } else if ch >= 32 {
            if let Some(c) = char::from_u32(ch as u32) {
                s.find_query.push(c);
                s.find_idx = 0;
                s.find_matches = count_find(&s.tabs[s.active].lines, &s.find_query);
            }
        }
        s.blink_on = true;
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    } else if let Some(bi) = s.focused_form {
        if ch == 13 {
            if let Some(fb) = s.tabs[s.active]
                .form_boxes
                .iter()
                .find(|f| f.block_idx == bi)
            {
                let fid = fb.form_id;
                submit_form(s, fid);
            }
        } else if ch == 8 {
            if let Some(val) = s.tabs[s.active].form_values.get_mut(&bi) {
                val.pop();
            }
        } else if ch >= 32 {
            if let Some(c) = char::from_u32(ch as u32) {
                s.tabs[s.active]
                    .form_values
                    .entry(bi)
                    .or_default()
                    .push(c);
            }
        }
        s.blink_on = true;
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    } else if s.url_focus {
        if ch == 13 {
            let chosen = s
                .omni_sel
                .and_then(|i| s.omni_suggestions.get(i))
                .map(|o| o.url.clone())
                .unwrap_or_else(|| s.tabs[s.active].url.clone());
            navigate(s, &chosen, true);
        } else {
            if s.url_selected_all {
                s.tabs[s.active].url.clear();
                s.caret_pos = 0;
                s.url_selected_all = false;
            }
            let u = &mut s.tabs[s.active].url;
            let cp = s.caret_pos.min(u.len());
            if ch == 8 {
                if cp > 0 {
                    let prev = u[..cp].char_indices().last().map(|(i, _)| i).unwrap_or(0);
                    u.replace_range(prev..cp, "");
                    s.caret_pos = prev;
                }
            } else if ch >= 32 {
                let c = char::from_u32(ch as u32).unwrap_or('?');
                u.insert(cp, c);
                s.caret_pos = cp + c.len_utf8();
            }
            s.omni_sel = None;
            build_omnibox(s);
            s.sync_webview();
        }
        s.blink_on = true;
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }
}

fn on_key_down(s: &mut State, hwnd: HWND, wparam: WPARAM) {
    let vk = wparam as u32;
    let ctrl = (unsafe { GetKeyState(0x11) } as u16 & 0x8000) != 0;
    let alt = (unsafe { GetKeyState(0x12) } as u16 & 0x8000) != 0;
    let shift = (unsafe { GetKeyState(0x10) } as u16 & 0x8000) != 0;

    if s.url_focus && ctrl && !alt {
        match vk {
            0x08 => {
                if s.url_selected_all {
                    s.tabs[s.active].url.clear();
                    s.caret_pos = 0;
                    s.url_selected_all = false;
                } else {
                    let u = &mut s.tabs[s.active].url;
                    let cp = clamp_char_boundary(u, s.caret_pos);
                    let prev = prev_word_boundary(u, cp);
                    if prev < cp {
                        u.replace_range(prev..cp, "");
                    }
                    s.caret_pos = prev;
                }
                s.omni_sel = None;
                build_omnibox(s);
                s.sync_webview();
                s.blink_on = true;
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                return;
            }
            0x2E => {
                if s.url_selected_all {
                    s.tabs[s.active].url.clear();
                    s.caret_pos = 0;
                    s.url_selected_all = false;
                } else {
                    let u = &mut s.tabs[s.active].url;
                    let cp = clamp_char_boundary(u, s.caret_pos);
                    let next = next_word_boundary(u, cp);
                    if cp < next {
                        u.replace_range(cp..next, "");
                    }
                    s.caret_pos = cp.min(u.len());
                }
                s.omni_sel = None;
                build_omnibox(s);
                s.sync_webview();
                s.blink_on = true;
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                return;
            }
            0x25 => {
                let u = &s.tabs[s.active].url;
                s.caret_pos = prev_word_boundary(u, s.caret_pos);
                s.url_selected_all = false;
                s.blink_on = true;
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                return;
            }
            0x27 => {
                let u = &s.tabs[s.active].url;
                s.caret_pos = next_word_boundary(u, s.caret_pos);
                s.url_selected_all = false;
                s.blink_on = true;
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                return;
            }
            0x0D => {
                let raw = s.tabs[s.active].url.trim().to_string();
                let target = if !raw.is_empty()
                    && !raw.contains("://")
                    && !raw.contains('.')
                    && !raw.contains(' ')
                    && !raw.starts_with("lumen:")
                    && !raw.starts_with("about:")
                {
                    format!("https://www.{raw}.com/")
                } else {
                    raw
                };
                if !target.is_empty() {
                    navigate(s, &target, true);
                    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                }
                return;
            }
            _ => {}
        }
    }

    if !s.url_focus && ctrl && !alt && vk == 0x08 {
        if s.find_active {
            let prev = prev_word_boundary(&s.find_query, s.find_query.len());
            s.find_query.truncate(prev);
            s.find_idx = 0;
            s.find_matches = count_find(&s.tabs[s.active].lines, &s.find_query);
            s.blink_on = true;
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            return;
        }
        if let Some(bi) = s.focused_form {
            if let Some(val) = s.tabs[s.active].form_values.get_mut(&bi) {
                let prev = prev_word_boundary(val, val.len());
                val.truncate(prev);
                s.blink_on = true;
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            }
            return;
        }
    }

    if s.url_focus && !ctrl && !alt {
        if vk == 0x28 && !s.omni_suggestions.is_empty() {
            let next = match s.omni_sel {
                None => 0,
                Some(i) => (i + 1) % s.omni_suggestions.len(),
            };
            s.omni_sel = Some(next);
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            return;
        }
        if vk == 0x26 && !s.omni_suggestions.is_empty() {
            let n = s.omni_suggestions.len();
            let prev = match s.omni_sel {
                None | Some(0) => n - 1,
                Some(i) => i - 1,
            };
            s.omni_sel = Some(prev);
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            return;
        }
        if vk == 0x2E {
            if s.url_selected_all {
                s.tabs[s.active].url.clear();
                s.caret_pos = 0;
                s.url_selected_all = false;
                s.omni_sel = None;
                build_omnibox(s);
                s.sync_webview();
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                return;
            }
            let u = &mut s.tabs[s.active].url;
            let cp = s.caret_pos.min(u.len());
            if cp < u.len() {
                if let Some((_, c)) = u[cp..].char_indices().next() {
                    u.replace_range(cp..cp + c.len_utf8(), "");
                    build_omnibox(s);
                    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                }
            }
            return;
        }
        let u = &s.tabs[s.active].url;
        let cp = s.caret_pos.min(u.len());
        let was_sel = s.url_selected_all;
        let next = match vk {
            0x25 => {
                if was_sel {
                    0
                } else {
                    u[..cp].char_indices().last().map(|(i, _)| i).unwrap_or(0)
                }
            }
            0x27 => {
                if was_sel {
                    u.len()
                } else {
                    match u[cp..].char_indices().next() {
                        Some((i, c)) => cp + i + c.len_utf8(),
                        None => cp,
                    }
                }
            }
            0x24 => 0,
            0x23 => u.len(),
            _ => cp,
        };
        if next != cp || (was_sel && matches!(vk, 0x25 | 0x27 | 0x24 | 0x23)) {
            s.caret_pos = next;
            s.url_selected_all = false;
            s.blink_on = true;
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            return;
        }
    }

    if !s.url_focus
        && !s.find_active
        && s.focused_form.is_none()
        && s.tabs[s.active].engine == EngineMode::Lite
        && !ctrl
        && !alt
    {
        let view_h = (s.size.1 - s.top_h()).max(100);
        let step = match vk {
            0x28 => 48,
            0x26 => -48,
            0x22 | 0x20 => view_h - 60,
            0x21 => -(view_h - 60),
            0x24 => -999_999,
            0x23 => 999_999,
            _ => 0,
        };
        if step != 0 {
            let t = &mut s.tabs[s.active];
            let max_s = (t.content_height - view_h).max(0);
            t.scroll = (t.scroll + step).clamp(0, max_s);
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            return;
        }
    }

    if handle_shortcut(s, hwnd, vk, ctrl, shift, alt) {
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }
}

fn on_context_click(s: &mut State, hwnd: HWND, cm: ContextMenu, idx: usize) {
    let Some((_, act)) = cm.items.get(idx) else {
        return;
    };
    match *act {
        "tab_new_next" => new_tab(s),
        "tab_dup" => {
            if let ContextTarget::Tab(ti) = cm.target {
                if let Some(t) = s.tabs.get(ti) {
                    let u = t.url.clone();
                    new_tab_with_url(s, &u, true);
                }
            }
        }
        "tab_reload" => {
            if let ContextTarget::Tab(ti) = cm.target {
                if ti < s.tabs.len() {
                    if s.tabs[ti].engine == EngineMode::Pro {
                        let tid = s.tabs[ti].id;
                        s.wv.reload(tid);
                    } else {
                        let prev = s.active;
                        s.active = ti;
                        let u = s.tabs[ti].url.clone();
                        navigate_full(s, &u, false, false, None, None);
                        s.active = prev;
                    }
                }
            }
        }
        "tab_keep_awake" => {
            if let ContextTarget::Tab(ti) = cm.target {
                if let Some(t) = s.tabs.get_mut(ti) {
                    let next = !t.keep_awake;
                    t.keep_awake = next;
                    let tid = t.id;
                    s.wv.set_keep_awake(tid, next);
                    t.status = if next {
                        "Tab kept awake".into()
                    } else {
                        "Keep awake disabled".into()
                    };
                }
            }
        }
        "tab_mute" => {
            if let ContextTarget::Tab(ti) = cm.target {
                if let Some(t) = s.tabs.get_mut(ti) {
                    let tid = t.id;
                    if let Some(m) = s.wv.toggle_mute(tid) {
                        t.status = if m { "Tab muted".into() } else { "Audio unmuted".into() };
                    }
                }
            }
        }
        "tab_close_others" => {
            if let ContextTarget::Tab(ti) = cm.target {
                if ti < s.tabs.len() {
                    let keep_id = s.tabs[ti].id;
                    let to_close: Vec<usize> = s
                        .tabs
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| t.id != keep_id)
                        .map(|(i, _)| i)
                        .rev()
                        .collect();
                    for i in to_close {
                        close_tab(s, i);
                    }
                }
            }
        }
        "reopen_tab" => reopen_closed_tab(s),
        "tab_close" => {
            if let ContextTarget::Tab(ti) = cm.target {
                close_tab(s, ti);
            }
        }
        "bm_open" => {
            if let ContextTarget::Bookmark(bi) = cm.target {
                if let Some(b) = s.bookmarks.get(bi).cloned() {
                    navigate(s, &b.url, true);
                }
            }
        }
        "bm_open_tab" => {
            if let ContextTarget::Bookmark(bi) = cm.target {
                if let Some(b) = s.bookmarks.get(bi).cloned() {
                    new_tab_with_url(s, &b.url, true);
                }
            }
        }
        "bm_copy" => {
            if let ContextTarget::Bookmark(bi) = cm.target {
                if let Some(b) = s.bookmarks.get(bi) {
                    clipboard::copy_text(hwnd, &b.url);
                    s.tabs[s.active].status = "bookmark link copied".into();
                }
            }
        }
        "bm_delete" => {
            if let ContextTarget::Bookmark(bi) = cm.target {
                if let Some(b) = s.bookmarks.get(bi).cloned() {
                    store::remove_bookmark(&b.url);
                    s.bookmarks = store::bookmarks();
                    refresh_internal_if_needed(s);
                }
            }
        }
        "bm_manage" => navigate(s, "lumen://bookmarks", true),
        "sd_open" => {
            if let ContextTarget::SpeedDial(si) = cm.target {
                if let Some((_, _, u, _)) = SPEED_DIAL.get(si) {
                    navigate(s, u, true);
                }
            }
        }
        "sd_open_tab" => {
            if let ContextTarget::SpeedDial(si) = cm.target {
                if let Some((_, _, u, _)) = SPEED_DIAL.get(si) {
                    new_tab_with_url(s, u, true);
                }
            }
        }
        "sd_copy" => {
            if let ContextTarget::SpeedDial(si) = cm.target {
                if let Some((_, _, u, _)) = SPEED_DIAL.get(si) {
                    clipboard::copy_text(hwnd, u);
                    s.tabs[s.active].status = "URL copied".into();
                }
            }
        }
        "addr_paste_go" => {
            if let Some(pasted) = clipboard::paste_text(hwnd) {
                let clean = pasted.replace(['\r', '\n'], " ");
                navigate(s, &clean, true);
            }
        }
        "addr_paste" => {
            if let Some(pasted) = clipboard::paste_text(hwnd) {
                let clean = pasted.replace(['\r', '\n'], " ");
                s.tabs[s.active].url = clean;
                s.url_focus = true;
                s.url_selected_all = false;
                s.caret_pos = s.tabs[s.active].url.len();
                build_omnibox(s);
            }
        }
        "addr_copy" => {
            let u = s.tabs[s.active].url.clone();
            clipboard::copy_text(hwnd, &u);
            s.tabs[s.active].status = "URL copied".into();
        }
        "addr_select_all" => {
            s.url_focus = true;
            s.url_selected_all = true;
            s.caret_pos = s.tabs[s.active].url.len();
        }
        "addr_search_settings" => {
            navigate(s, "lumen://settings", true);
        }
        "save_bm" => {
            let url = s.tabs[s.active].url.clone();
            let label = if s.tabs[s.active].title.is_empty() {
                host_of(&url)
            } else {
                s.tabs[s.active].title.clone()
            };
            store::add_bookmark(&label, &url);
            s.bookmarks = store::bookmarks();
            s.tabs[s.active].status = "bookmark saved".into();
        }
        "find" => {
            s.find_active = true;
            s.url_focus = false;
        }
        "open_tab" => {
            if let ContextTarget::Link(l) = cm.target {
                new_tab_with_url(s, &l, true);
            }
        }
        "copy_link" => {
            if let ContextTarget::Link(l) = cm.target {
                clipboard::copy_text(hwnd, &l);
                s.tabs[s.active].status = "link copied".into();
            }
        }
        "copy_sel" => {
            let txt = selected_text(s);
            clipboard::copy_text(hwnd, &txt);
            s.tabs[s.active].status = "selection copied".into();
        }
        "back" => go_history(s, -1),
        "forward" => go_history(s, 1),
        "reload" => {
            if s.tabs[s.active].engine == EngineMode::Pro {
                let tid = s.tabs[s.active].id;
                s.wv.reload(tid);
            } else {
                let u = s.tabs[s.active].url.clone();
                navigate_full(s, &u, false, false, None, None);
            }
        }
        "engine" => toggle_active_engine(s),
        "devtools" => open_devtools_for_active(s),
        "theme" => {
            handle_action(s, "action:toggle_theme");
        }
        _ => {}
    }
}

fn on_lbutton_down(s: &mut State, hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let x = (lparam as i16) as i32;
    let y = ((lparam >> 16) as i16) as i32;
    s.last_click = (x, y);
    let w = s.size.0;
    let dpi = s.dpi;
    let th_px = tab_h(dpi);
    let bh_px = bar_h(dpi);
    let top = s.top_h();
    let mut clicked = false;

    if let Some(cm) = s.context_menu.take() {
        let cm_w = sc(244, dpi);
        let row_h = sc(28, dpi);
        let mh = cm.items.len() as i32 * row_h + 12;
        if x >= cm.x && x < cm.x + cm_w && y >= cm.y && y < cm.y + mh {
            let idx = ((y - cm.y - 6) / row_h).max(0) as usize;
            on_context_click(s, hwnd, cm, idx);
            clicked = true;
        }
    }

    if !clicked && s.ext_popup_open {
        let px = w - sc(320, dpi);
        let py = th_px + bh_px;
        let list_cnt = ext_popup_visible_count(s.ext_cache.len(), s.size.1, dpi);
        let rows = list_cnt + 2;
        let ph = sc(64, dpi) + rows as i32 * sc(32, dpi) + 12;
        if x >= px && x < w - 8 && y >= py && y < py + ph {
            if y >= py + sc(64, dpi) {
                let idx = ((y - py - sc(64, dpi)) / sc(32, dpi)) as usize;
                if idx == list_cnt {
                    s.ext_popup_open = false;
                    navigate(s, "lumen://extensions", true);
                } else if idx == list_cnt + 1 {
                    s.ext_popup_open = false;
                    navigate(s, "lumen://import", true);
                } else if let Some(entry) = s.ext_cache.get(idx).cloned() {
                    if x >= w - sc(46, dpi) {
                        store::remove_wv2_extension_dir(&entry.dir);
                        s.refresh_ext_cache();
                        s.wv.sync_profile_extensions();
                        refresh_internal_if_needed(s);
                    } else {
                        let prefer_opts = entry.has_options && x >= w - sc(74, dpi);
                        s.ext_popup_open = false;
                        s.sync_webview();
                        let u = s.tabs[s.active].url.clone();
                        let t = s.tabs[s.active].title.clone();
                        match s.wv.open_extension_ui(
                            &entry.dir,
                            prefer_opts,
                            (w - sc(150, dpi), py),
                            dpi,
                            (&u, &t),
                        ) {
                            Ok(msg) => {
                                s.ext_ui_opened += 1;
                                s.tabs[s.active].status = msg;
                            }
                            Err(_) => {
                                navigate(s, "lumen://extensions", true);
                            }
                        }
                    }
                }
            }
            clicked = true;
        } else {
            s.ext_popup_open = false;
        }
    }

    if !clicked && s.profile_open {
        let px = w - sc(284, dpi);
        let py = th_px + bh_px;
        let ph = sc(84, dpi) + PROFILE_ITEMS.len() as i32 * sc(32, dpi) + 12;
        if x >= px && x < w - 8 && y >= py && y < py + ph {
            if y >= py + sc(84, dpi) {
                let idx = ((y - py - sc(84, dpi)) / sc(32, dpi)) as usize;
                if let Some((_, _, target)) = PROFILE_ITEMS.get(idx) {
                    s.profile_open = false;
                    if *target == "cmd:devtools" {
                        open_devtools_for_active(s);
                    } else {
                        navigate(s, target, true);
                    }
                }
            }
            clicked = true;
        } else {
            s.profile_open = false;
        }
    }

    if !clicked && s.menu_open {
        let row_h = sc(28, dpi);
        let mh = MENU_ITEMS.len() as i32 * row_h + 16;
        if x >= w - sc(246, dpi) && x <= w - 8 && y >= th_px + bh_px && y < th_px + bh_px + mh {
            let idx = (y - th_px - bh_px - 8) / row_h;
            s.menu_open = false;
            execute_menu_item(s, idx, hwnd);
            clicked = true;
        } else {
            s.menu_open = false;
        }
    }

    if !clicked && s.find_active {
        let fx = w - sc(332, dpi);
        let fy = top + 8;
        if x >= fx && x < fx + sc(314, dpi) && y >= fy && y < fy + sc(36, dpi) {
            if x >= fx + sc(282, dpi) {
                s.find_active = false;
            } else if x >= fx + sc(256, dpi) {
                jump_to_find(s, 1);
            } else if x >= fx + sc(230, dpi) {
                jump_to_find(s, -1);
            }
            clicked = true;
        }
    }

    if !clicked && s.url_focus && !s.omni_suggestions.is_empty() {
        let (field_x, field_w) = field_rect(w, dpi);
        let oy = th_px + bh_px - 4;
        let row_h = sc(30, dpi);
        let oh = s.omni_suggestions.len() as i32 * row_h + 12;
        if x >= field_x && x < field_x + field_w && y >= oy && y < oy + oh {
            let idx = ((y - oy - 6) / row_h).max(0) as usize;
            if let Some(item) = s.omni_suggestions.get(idx).cloned() {
                navigate(s, &item.url, true);
                clicked = true;
            }
        }
    }

    if !clicked && y < th_px {
        if x < sc(38, dpi) {
            navigate(s, "about:blank", true);
            clicked = true;
        } else if x >= w - sc(46, dpi) {
            unsafe { DestroyWindow(hwnd) };
            return 0;
        } else if x >= w - sc(92, dpi) {
            unsafe {
                let cmd = if IsZoomed(hwnd) != 0 { 9 } else { 3 };
                ShowWindow(hwnd, cmd);
            }
            clicked = true;
        } else if x >= w - sc(138, dpi) {
            unsafe { ShowWindow(hwnd, 6) };
            clicked = true;
        } else {
            let bx0 = sc(40, dpi);
            let tw = tab_width(s.tabs.len(), w, dpi);
            for i in 0..s.tabs.len() {
                let tx = bx0 + i as i32 * tw;
                if x >= tx && x < tx + tw {
                    if x >= tx + tw - sc(24, dpi) {
                        close_tab(s, i);
                    } else {
                        s.active = i;
                        s.url_focus = false;
                        s.focused_form = None;
                    }
                    clicked = true;
                    break;
                }
            }
            if !clicked {
                let nx = bx0 + s.tabs.len() as i32 * tw;
                if x >= nx && x < nx + th_px {
                    new_tab(s);
                    clicked = true;
                }
            }
        }
    }

    if !clicked && y < th_px + bh_px {
        let cy = th_px;
        let icons = [sc(10, dpi), sc(38, dpi), sc(66, dpi), sc(94, dpi)];
        let bw_nav = sc(24, dpi);
        if x >= icons[0] && x < icons[0] + bw_nav && y >= cy + sc(8, dpi) {
            go_history(s, -1);
            clicked = true;
        } else if x >= icons[1] && x < icons[1] + bw_nav && y >= cy + sc(8, dpi) {
            go_history(s, 1);
            clicked = true;
        } else if x >= icons[2] && x < icons[2] + bw_nav && y >= cy + sc(8, dpi) {
            if s.tabs[s.active].engine == EngineMode::Pro {
                let tid = s.tabs[s.active].id;
                s.wv.reload(tid);
            } else {
                let u = s.tabs[s.active].url.clone();
                navigate_full(s, &u, false, false, None, None);
            }
            clicked = true;
        } else if x >= icons[3] && x < icons[3] + bw_nav && y >= cy + sc(8, dpi) {
            navigate(s, "about:blank", true);
            clicked = true;
        }

        let (field_x, field_w) = field_rect(w, dpi);
        if !clicked && x >= field_x + field_w - sc(28, dpi) && x < field_x + field_w - sc(4, dpi)
        {
            let url = s.tabs[s.active].url.clone();
            if s.bookmarks.iter().any(|b| b.url == url) {
                store::remove_bookmark(&url);
                s.bookmarks = store::bookmarks();
                s.tabs[s.active].status = "bookmark removed".into();
            } else {
                let label = if s.tabs[s.active].title.is_empty() {
                    host_of(&url)
                } else {
                    s.tabs[s.active].title.clone()
                };
                store::add_bookmark(&label, &url);
                s.bookmarks = store::bookmarks();
                s.tabs[s.active].status.push_str(" · bookmark saved");
            }
            clicked = true;
        }
        if !clicked
            && s.tabs[s.active].url.starts_with("http")
            && x >= field_x + field_w - sc(92, dpi)
            && x < field_x + field_w - sc(30, dpi)
        {
            toggle_active_engine(s);
            clicked = true;
        }
        if !clicked
            && extstore::detect_store_target(&s.tabs[s.active].url).is_some()
            && x >= field_x + field_w - sc(188, dpi)
            && x < field_x + field_w - sc(96, dpi)
        {
            if let Some((kind, id)) = extstore::detect_store_target(&s.tabs[s.active].url) {
                spawn_store_install(s, kind, id);
            }
            clicked = true;
        }
        if !clicked && x >= field_x && x < field_x + field_w {
            let was_focused = s.url_focus;
            s.url_focus = true;
            s.url_selected_all = !was_focused && !s.tabs[s.active].url.is_empty();
            s.focused_form = None;
            s.caret_pos = s.tabs[s.active].url.len();
            s.blink_on = true;
            build_omnibox(s);
            clicked = true;
        }

        if !clicked && x >= w - sc(198, dpi) && x < w - sc(170, dpi) {
            handle_action(s, "action:toggle_keep_awake");
            clicked = true;
        } else if !clicked && x >= w - sc(166, dpi) && x < w - sc(136, dpi) {
            let next = !s.ext_popup_open;
            s.close_overlays();
            s.ext_popup_open = next;
            if next {
                s.anim.on_popup_open();
            }
            clicked = true;
        } else if !clicked && x >= w - sc(132, dpi) && x < w - sc(106, dpi) {
            handle_action(s, "action:toggle_theme");
            clicked = true;
        } else if !clicked && x >= w - sc(102, dpi) && x < w - sc(76, dpi) {
            let next = !s.menu_open;
            s.close_overlays();
            s.menu_open = next;
            if next {
                s.anim.on_popup_open();
            }
            clicked = true;
        } else if !clicked && x >= w - sc(70, dpi) && x < w - sc(6, dpi) {
            let next = !s.profile_open;
            s.close_overlays();
            s.profile_open = next;
            if next {
                s.anim.on_popup_open();
                s.wv.check_google_session();
            }
            clicked = true;
        }
    }

    if !clicked && s.bm_overflow_open {
        let vis_cnt = visible_bookmarks_count(&s.bookmarks, w, dpi);
        let extra = s.bookmarks.len().saturating_sub(vis_cnt).min(14);
        let row_h = sc(30, dpi);
        let px = (w - sc(380, dpi)).clamp(8, w - sc(260, dpi));
        let py = top;
        let ph = (extra + 1) as i32 * row_h + 12;
        if x >= px && x < px + sc(250, dpi) && y >= py && y < py + ph {
            let idx = ((y - py - 6) / row_h).max(0) as usize;
            s.bm_overflow_open = false;
            if idx == extra {
                navigate(s, "lumen://bookmarks", true);
            } else if let Some(b) = s.bookmarks.get(vis_cnt + idx) {
                let u = b.url.clone();
                navigate(s, &u, true);
            }
            clicked = true;
        } else {
            s.bm_overflow_open = false;
        }
    }

    if !clicked && y < top {
        let mut bx = PAD;
        let mut chosen: Option<String> = None;
        let right_reserve = sc(376, dpi);
        for b in &s.bookmarks {
            let tw = sc((b.label.chars().count() as i32 * 7 + 28).min(164), dpi);
            if bx + tw > w - right_reserve {
                break;
            }
            if x >= bx && x < bx + tw {
                chosen = Some(b.url.clone());
                break;
            }
            bx += tw + 6;
        }
        if chosen.is_none()
            && visible_bookmarks_count(&s.bookmarks, w, dpi) < s.bookmarks.len()
            && x >= w - sc(368, dpi)
            && x < w - sc(332, dpi)
        {
            let next = !s.bm_overflow_open;
            s.close_overlays();
            s.bm_overflow_open = next;
            if next {
                s.anim.on_popup_open();
            }
            s.sync_webview();
            clicked = true;
        }
        if chosen.is_none() && x >= w - sc(324, dpi) && x < w - sc(242, dpi) {
            chosen = Some("action:trim_mem".into());
        } else if chosen.is_none() && x >= w - sc(240, dpi) && x < w - sc(168, dpi) {
            chosen = Some("lumen://import".into());
        } else if chosen.is_none() && x >= w - sc(166, dpi) && x < w - sc(76, dpi) {
            chosen = Some("lumen://extensions".into());
        } else if chosen.is_none() && x >= w - sc(74, dpi) && x < w - sc(8, dpi) {
            chosen = Some("lumen://settings".into());
        }
        if let Some(url) = chosen {
            navigate(s, &url, true);
            clicked = true;
        }
    }

    if !clicked && y >= top && s.tabs[s.active].engine == EngineMode::Lite {
        if x >= w - SCROLLBAR_W - 2 {
            s.dragging_scroll = true;
            s.scroll_drag_offset = 24;
            let t = &mut s.tabs[s.active];
            let view_h = (s.size.1 - top).max(100);
            let max_scroll = (t.content_height - view_h).max(0);
            if max_scroll > 0 {
                let frac = ((y - top) as f32 / view_h as f32).clamp(0.0, 1.0);
                t.scroll = (frac * max_scroll as f32) as i32;
            }
            clicked = true;
        }

        if !clicked && s.tabs[s.active].url == "about:blank" {
            if let Some((sx1, sy1, sx2, sy2)) = s.newtab_search_rect {
                if x >= sx1 && x < sx2 && y >= sy1 && y < sy2 {
                    s.tabs[s.active].url.clear();
                    s.url_focus = true;
                    s.caret_pos = 0;
                    s.blink_on = true;
                    build_omnibox(s);
                    clicked = true;
                }
            }
            if !clicked {
                let mut chosen = None;
                for r in &s.speed_dial_rects {
                    if x >= r.0 && x < r.2 && y >= r.1 && y < r.3 {
                        chosen = Some(r.4.clone());
                        break;
                    }
                }
                if chosen.is_none() {
                    for r in &s.newtab_pill_rects {
                        if x >= r.0 && x < r.2 && y >= r.1 && y < r.3 {
                            chosen = Some(r.4.clone());
                            break;
                        }
                    }
                }
                if let Some(u) = chosen {
                    navigate(s, &u, true);
                    clicked = true;
                }
            }
        }

        if !clicked && !s.tabs[s.active].doc.results.is_empty() {
            let scroll = s.tabs[s.active].scroll;
            let yv = top + 26 - scroll;
            if y >= yv && y < yv + 24 {
                let mut cur = search_left_x(w, dpi);
                for (i, label) in VERTICALS.iter().enumerate() {
                    let vw = vertical_w(label);
                    if x >= cur && x < cur + vw {
                        s.vertical = i;
                        clicked = true;
                        break;
                    }
                    cur += vw;
                }
            }
        }

        if !clicked {
            let mut chosen: Option<String> = None;
            for r in &s.hit_regions {
                if x >= r.0 && x < r.2 && y >= r.1 && y < r.3 {
                    chosen = Some(r.4.clone());
                    break;
                }
            }
            if let Some(url) = chosen {
                navigate(s, &url, true);
                clicked = true;
            }
        }

        if !clicked {
            s.url_focus = false;
            let t = &s.tabs[s.active];
            let py = y - top - 26 + t.scroll;
            let mut form_hit = None;
            for fb in &t.form_boxes {
                if x >= fb.x && x < fb.x + fb.w && py >= fb.y && py < fb.y + fb.h {
                    form_hit = Some((fb.block_idx, fb.form_id, fb.kind));
                    break;
                }
            }
            if let Some((bi, fid, kind)) = form_hit {
                if kind == ControlKind::Submit {
                    submit_form(s, fid);
                } else {
                    s.focused_form = Some(bi);
                    s.blink_on = true;
                }
                clicked = true;
            }

            if !clicked {
                if let HoverTarget::Link(u) = hit_test(s, x, y) {
                    navigate(s, &u, true);
                    clicked = true;
                }
            }

            if !clicked {
                s.focused_form = None;
                let t = &s.tabs[s.active];
                if let Some((idx, _)) = t
                    .lines
                    .iter()
                    .enumerate()
                    .find(|(_, l)| py >= l.y && py < l.y + l.h)
                {
                    s.selecting = true;
                    s.sel_start_line = Some(idx);
                    s.sel_end_line = Some(idx);
                } else {
                    s.sel_start_line = None;
                    s.sel_end_line = None;
                }
            }
        }
    }

    s.sync_webview();
    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    0
}

fn on_timer(s: &mut State, hwnd: HWND) {
    let mut need_repaint = false;

    while let Ok(ev) = s.wv_rx.try_recv() {
        on_wv_event(s, hwnd, ev);
        need_repaint = true;
    }

    while let Ok(res) = s.rx.try_recv() {
        if let Some(idx) = s.tab_idx_by_id(res.tab_id) {
            if s.tabs[idx].nav_gen == res.nav_gen {
                match res.result {
                    Ok(resp) => apply_page_response(s, res.tab_id, res.nav_gen, resp),
                    Err(e) => {
                        let t = &mut s.tabs[idx];
                        t.loading = false;
                        t.status = format!("error: {e}");
                    }
                }
                need_repaint = true;
            }
        }
    }

    let bg_argb = to_argb(s.theme.main_bg);
    while let Ok(im) = s.img_rx.try_recv() {
        if let Some(idx) = s.tab_idx_by_id(im.tab_id) {
            if s.tabs[idx].nav_gen == im.nav_gen {
                if let Some(dec) = image::decode_to_bitmap(&im.bytes, 660, 420, bg_argb) {
                    let t = &mut s.tabs[idx];
                    t.images.insert(im.src, dec);
                    t.layout_done = false;
                    need_repaint = true;
                }
            }
        }
    }

    while let Ok(fm) = s.fav_rx.try_recv() {
        s.fav_pending.remove(&fm.host);
        let sz = sc(20, s.dpi).clamp(16, 32);
        if let Some(dec) = image::decode_to_bitmap(&fm.bytes, sz, sz, bg_argb) {
            s.favicons.insert(fm.host, dec);
            need_repaint = true;
        }
    }

    while let Ok(ej) = s.ext_rx.try_recv() {
        match ej {
            ExtJobResult::Installed { name, dir } => {
                let res = s.wv.install_extension_now(&dir);
                s.refresh_ext_cache();
                s.store_installed += 1;
                s.ext_store_status = match res {
                    Ok(()) => format!("Installed and registered: {name}"),
                    Err(e) => format!("Installed ({name}), load note: {e}"),
                };
                s.tabs[s.active].status = s.ext_store_status.clone();
                refresh_internal_if_needed(s);
                need_repaint = true;
            }
            ExtJobResult::SearchHits { query, hits } => {
                s.store_query = query;
                let cnt = hits.len();
                s.store_hits = hits;
                s.ext_store_status = format!("{cnt} Firefox Add-ons results found.");
                s.tabs[s.active].status = s.ext_store_status.clone();
                refresh_internal_if_needed(s);
                need_repaint = true;
            }
            ExtJobResult::Error(e) => {
                s.ext_store_status = format!("error: store: {e}");
                s.tabs[s.active].status = s.ext_store_status.clone();
                refresh_internal_if_needed(s);
                need_repaint = true;
            }
        }
    }

    if let (Some(u), Some(since)) = (&s.hover_url, s.hover_since) {
        if since.elapsed() >= Duration::from_millis(120)
            && (u.starts_with("http://") || u.starts_with("https://"))
            && !crate::adblock::needs_pro_engine(u, s.settings.engine_policy)
            && !s.prefetched.contains(u)
        {
            let clone = u.clone();
            s.prefetched.insert(clone.clone());
            if s.prefetched.len() > 64 {
                s.prefetched.clear();
            }
            net::prefetch(clone);
        }
    }

    if s.wv.is_booted() {
        if s.settings.sleep_tabs_enabled && s.last_sleep_check.elapsed() >= Duration::from_secs(5)
        {
            s.last_sleep_check = Instant::now();
            s.wv.suspend_background_tabs(false);
            for did in s.wv.discard_idle_tabs() {
                if let Some(idx) = s.tab_idx_by_id(did) {
                    s.tabs[idx].discarded = true;
                }
            }
        }
        if s.last_ram_poll.elapsed() >= Duration::from_secs(2) {
            s.last_ram_poll = Instant::now();
            let old_ws = s.ram_ws_mb.round() as i64;
            let sys_mem = memopt::system_memory_info();
            if sys_mem.avail_phys_mb < 600.0 || sys_mem.load_pct >= 88 {
                s.wv.suspend_background_tabs(true);
                for did in s.wv.discard_idle_tabs() {
                    if let Some(idx) = s.tab_idx_by_id(did) {
                        s.tabs[idx].discarded = true;
                    }
                }
            }
            let (ws, priv_u, procs) = memopt::tree_memory_mb();
            s.ram_ws_mb = ws;
            s.ram_priv_mb = priv_u;
            s.ram_procs = procs;
            let in_relief = s.oom_guard.in_relief(Instant::now());
            if s.settings.realtime_compress
                && !s.tabs[s.active].loading
                && s.last_rt_trim.elapsed() >= Duration::from_secs(4)
                && ws > 55.0
            {
                s.last_rt_trim = Instant::now();
                if !in_relief && ws > 140.0 && s.last_cdp_purge.elapsed() >= Duration::from_secs(10) {
                    s.cdp_purges += s.wv.cdp_purge_memory(false, false) as u64;
                    s.last_cdp_purge = Instant::now();
                }
                let (_, eco) = s.wv.apply_realtime_compression(in_relief);
                s.eco_procs = eco;
                s.rt_trims += 1;
                let (ws2, priv2, procs2) = memopt::tree_memory_mb();
                s.ram_ws_mb = ws2;
                s.ram_priv_mb = priv2;
                s.ram_procs = procs2;
            }
            if (s.ram_ws_mb.round() as i64) != old_ws {
                need_repaint = true;
            }
        }
    }

    s.wv.poll_staged_extensions();
    if s.anim.tick(s.tabs[s.active].loading, s.any_floating_popup()) {
        need_repaint = true;
    }

    s.ticks += 1;
    let want_on = s.started.elapsed().as_millis() / 500 % 2 == 0;
    if (s.url_focus || s.find_active || s.focused_form.is_some()) && want_on != s.blink_on {
        s.blink_on = want_on;
        s.blinks += 1;
        need_repaint = true;
    }

    if need_repaint {
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }

    if let Some(secs) = s.auto_exit {
        if s.started.elapsed() >= Duration::from_secs(secs) {
            s.write_metrics();
            unsafe { DestroyWindow(hwnd) };
            return;
        }
    }
    if s.metrics.is_some() && s.last_metric.elapsed() >= Duration::from_secs(1) {
        s.write_metrics();
        s.last_metric = Instant::now();
    }
}

fn on_wv_event(s: &mut State, hwnd: HWND, ev: WvEvent) {
    match ev {
        WvEvent::EnvReady(res) => {
            if let Some(err) = s.wv.on_env_ready(res) {
                s.tabs[s.active].status = format!("error: Pro engine: {err}");
            }
        }
        WvEvent::ControllerReady { tab_id, url, result } => {
            if let Some(err) = s.wv.on_controller_ready(tab_id, url, result) {
                if let Some(idx) = s.tab_idx_by_id(tab_id) {
                    s.tabs[idx].status = format!("error: Pro: {err}");
                    s.tabs[idx].loading = false;
                }
            } else {
                s.sync_webview();
            }
        }
        WvEvent::UrlChanged { tab_id, url } => {
            if let Some(idx) = s.tab_idx_by_id(tab_id) {
                s.tabs[idx].url = url.clone();
                s.tabs[idx].final_url = url.clone();
                if idx == s.active && !s.url_focus {
                    s.caret_pos = url.len();
                }
                store::add_history(&url);
                if (url.contains("myaccount.google.com") || url.contains("mail.google.com/mail"))
                    && s.settings.google_account.is_empty()
                {
                    s.settings.google_account = "Google Account".into();
                    store::save_settings(&s.settings);
                }
            }
        }
        WvEvent::TitleChanged { tab_id, title } => {
            if let Some(idx) = s.tab_idx_by_id(tab_id) {
                s.tabs[idx].title = title;
            }
        }
        WvEvent::Loading { tab_id, loading } => {
            if let Some(idx) = s.tab_idx_by_id(tab_id) {
                let t = &mut s.tabs[idx];
                t.loading = loading;
                if loading {
                    t.load_started = Instant::now();
                    t.status = "Pro loading…".into();
                } else {
                    t.last_fetch_ms = t.load_started.elapsed().as_millis() as u64;
                    t.status = format!(
                        "Pro ready ({} ms · {} ads blocked)",
                        t.last_fetch_ms,
                        s.wv.adblock_count()
                    );
                    if !s.wv.loaded_extensions.is_empty() {
                        s.wv.execute_script(
                            tab_id,
                            "ext_check",
                            "document.documentElement.getAttribute('data-lumen-mv3') || ''",
                        );
                    }
                    if s.settings.realtime_compress {
                        let in_relief = s.oom_guard.in_relief(Instant::now());
                        if !in_relief {
                            s.cdp_purges += s.wv.cdp_purge_memory(false, false) as u64;
                            s.last_cdp_purge = Instant::now();
                        }
                        let (_, eco) = s.wv.apply_realtime_compression(in_relief);
                        s.eco_procs = eco;
                        s.rt_trims += 1;
                        s.last_rt_trim = Instant::now();
                    }
                }
            }
        }
        WvEvent::NewTab(u) => new_tab_with_url(s, &u, true),
        WvEvent::AudioChanged { tab_id, playing } => {
            s.wv.on_audio_changed(tab_id, playing);
            if let Some(idx) = s.tab_idx_by_id(tab_id) {
                s.tabs[idx].playing_audio = playing;
            }
        }
        WvEvent::Suspended { tab_id, ok } => {
            s.wv.on_suspended(tab_id, ok);
        }
        WvEvent::ExtensionLoaded { name, id, dir } => {
            s.wv.record_loaded_extension(&name, &id, &dir);
            s.tabs[s.active].status = format!("Chrome extension active: {name}");
            if let Some((pdir, opts, anchor, dpi)) = s.wv.take_matching_pending_ext_ui(&dir) {
                let u = s.tabs[s.active].url.clone();
                let t = s.tabs[s.active].title.clone();
                if s.wv
                    .open_extension_ui(&pdir, opts, anchor, dpi, (&u, &t))
                    .is_ok()
                {
                    s.ext_ui_opened += 1;
                }
            }
            refresh_internal_if_needed(s);
        }
        WvEvent::ExtensionError(e) => {
            s.tabs[s.active].status = e;
        }
        WvEvent::ExtUiControllerReady { result, url, title } => {
            if let Some(err) = s.wv.on_ext_ui_ready(result, &url, &title) {
                s.tabs[s.active].status = err;
            }
        }
        WvEvent::ExtUiResize { w, h } => {
            s.wv.resize_ext_ui(w, h);
        }
        WvEvent::ExtReloadActive => {
            let aid = s.tabs[s.active].id;
            if s.tabs[s.active].engine == EngineMode::Pro {
                s.wv.reload(aid);
            } else {
                let u = s.tabs[s.active].url.clone();
                navigate_full(s, &u, false, false, None, None);
            }
        }
        WvEvent::InstallStoreUrl(u) => {
            spawn_store_url(s, u);
        }
        WvEvent::GoogleSessionChecked(active) => {
            s.google_session_active = active;
        }
        WvEvent::ScriptResult { tag, json } => {
            if tag == "ext_check" {
                let cleaned = json.trim_matches('"').to_string();
                if !cleaned.is_empty() && cleaned != "null" {
                    s.wv.last_ext_marker = cleaned;
                }
            }
        }
        WvEvent::AccelKey { vk, ctrl, shift, alt } => {
            let _ = handle_shortcut(s, hwnd, vk, ctrl, shift, alt);
        }
        WvEvent::ProcessFailed { tab_id, out_of_memory, browser_exited } => {
            let _ = out_of_memory;
            s.wv.suspend_background_tabs(true);
            for did in s.wv.discard_idle_tabs() {
                if let Some(idx) = s.tab_idx_by_id(did) {
                    s.tabs[idx].discarded = true;
                }
            }
            crate::cache::clear_all();
            let _ = memopt::adaptive_compress_tree(true);

            let action = s.oom_guard.record_crash(Instant::now());
            if browser_exited {
                s.wv.reset_after_browser_crash();
                for t in &mut s.tabs {
                    if t.engine == EngineMode::Pro {
                        t.discarded = true;
                        t.loading = false;
                    }
                }
            }

            if let Some(idx) = s.tab_idx_by_id(tab_id) {
                s.tabs[idx].loading = false;
                match action {
                    memopt::OomAction::AutoReload => {
                        s.oom_recoveries += 1;
                        s.tabs[idx].status =
                            "Memory guard active: page reloaded automatically (adaptive mode)"
                                .into();
                        if browser_exited {
                            if idx == s.active {
                                let u = s.tabs[idx].url.clone();
                                let b = s.wv_bounds();
                                s.tabs[idx].discarded = false;
                                s.tabs[idx].loading = true;
                                s.tabs[idx].load_started = Instant::now();
                                s.wv.open_or_navigate(tab_id, &u, b);
                            }
                        } else {
                            s.wv.reload(tab_id);
                        }
                    }
                    memopt::OomAction::FallbackManual => {
                        s.tabs[idx].status =
                            "error: repeated out-of-memory crash — background tabs paused, press F5 or switch to Lite mode"
                                .into();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_backspace_word_boundaries_utf8_and_url() {
        let s = "hello world  ";
        assert_eq!(prev_word_boundary(s, s.len()), 6);
        assert_eq!(prev_word_boundary(s, 6), 0);

        let url = "https://www.youtube.com/watch?v=abc";
        let p1 = prev_word_boundary(url, url.len());
        assert_eq!(&url[..p1], "https://www.youtube.com/watch?v=");
        let p2 = prev_word_boundary(url, p1);
        assert_eq!(&url[..p2], "https://www.youtube.com/watch?v");
        let p3 = prev_word_boundary(url, p2);
        assert_eq!(&url[..p3], "https://www.youtube.com/watch?");

        let utf8 = "café naïve résumé";
        let p_u = prev_word_boundary(utf8, utf8.len());
        assert_eq!(&utf8[..p_u], "café naïve ");
        assert_eq!(next_word_boundary(utf8, 0), "café".len());
        assert_eq!(next_word_boundary("hello world", 0), 5);
        assert_eq!(next_word_boundary("hello world", 5), "hello world".len());
    }
}
