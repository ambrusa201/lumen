//! Lumen — High-DPI Edge-style omnibar browser with real favicons,
//! 1-click Chrome/Firefox extension support, and adaptive EcoQoS memory compression.

#![windows_subsystem = "windows"]
#![allow(non_snake_case)]

mod adblock;
mod app;
mod cache;
mod clipboard;
mod extbridge;
mod extstore;
mod favicon;
mod html;
mod image;
mod import;
mod internal;
mod json;
mod memopt;
mod net;
mod search;
mod security;
mod store;
mod theme;
mod ui;
mod webview;

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::mpsc::channel;
use std::time::Instant;

use app::events::wnd_proc;
use app::nav::{navigate, normalize, request_favicon};
use app::state::{AnimState, ExtJobResult, FavMsg, FetchMsg, ImgMsg, State, Tab};
use theme::Theme;
use ui::{
    CLASS, TITLE, apply_dwm_theme, create_app_icon, enable_dpi_awareness, host_of, sc, system_dpi,
    window_dpi,
};
use webview::{WebViewManager, WvEvent};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DestroyIcon, DispatchMessageW,
    GWLP_USERDATA, GetMessageW, GetSystemMetrics, IDC_ARROW, LoadCursorW, MSG, RegisterClassExW,
    SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SendMessageW, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    WM_SETICON, WNDCLASSEXW, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW,
};

fn install_panic_log() {
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::create_dir_all(json::app_dir());
        let log_path = json::app_dir().join("last_crash.log");
        let _ = std::fs::write(log_path, format!("{info}\n"));
    }));
}

fn main() {
    install_panic_log();
    let dpi_aware = enable_dpi_awareness();
    webview::init_com();

    let home = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("LUMEN_URL").ok())
        .unwrap_or_else(|| "about:blank".into());
    let auto_exit = std::env::var("LUMEN_AUTO_EXIT_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok());
    let metrics = std::env::var("LUMEN_METRICS_FILE").ok();

    let mut settings = store::load_settings();
    if let Ok(t) = std::env::var("LUMEN_THEME") {
        if t.eq_ignore_ascii_case("light") {
            settings.dark_mode = false;
        } else if t.eq_ignore_ascii_case("dark") {
            settings.dark_mode = true;
        }
    }
    if let Ok(m) = std::env::var("LUMEN_ENGINE") {
        if m.eq_ignore_ascii_case("pro") {
            settings.engine_policy = 1;
        } else if m.eq_ignore_ascii_case("lite") {
            settings.engine_policy = 2;
        }
    }
    let theme = Theme::for_mode(settings.dark_mode);

    let (tx, rx) = channel::<FetchMsg>();
    let (img_tx, img_rx) = channel::<ImgMsg>();
    let (wv_tx, wv_rx) = channel::<WvEvent>();
    let (fav_tx, fav_rx) = channel::<FavMsg>();
    let (ext_tx, ext_rx) = channel::<ExtJobResult>();

    unsafe {
        let init_dpi = system_dpi();
        let icon_big = create_app_icon(32);
        let icon_sm = create_app_icon(16);
        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: icon_big,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: CLASS.as_ptr(),
            hIconSm: icon_sm,
        };
        if RegisterClassExW(&wc) == 0 {
            return;
        }
        let bookmarks = store::bookmarks();
        let import_browsers_count = import::detect_browsers().len();
        let (init_ws, init_priv, init_procs) = memopt::tree_memory_mb();

        let first_url = match normalize(&home, settings.search_engine) {
            Ok(security::Target::Web(u)) => u,
            Ok(security::Target::Internal(p)) => format!("lumen://{p}"),
            _ => "about:blank".to_string(),
        };

        let sw = GetSystemMetrics(SM_CXSCREEN).max(800);
        let sh = GetSystemMetrics(SM_CYSCREEN).max(600);
        let init_w = sc(1280, init_dpi).min(sw - 32).max(640);
        let init_h = sc(800, init_dpi).min(sh - 48).max(480);

        let hwnd = CreateWindowExW(
            0,
            CLASS.as_ptr(),
            TITLE.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            init_w,
            init_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        if !icon_big.is_null() {
            SendMessageW(hwnd, WM_SETICON, 1, icon_big as isize);
        }
        if !icon_sm.is_null() {
            SendMessageW(hwnd, WM_SETICON, 0, icon_sm as isize);
        }
        let real_dpi = window_dpi(hwnd);
        apply_dwm_theme(hwnd, &theme);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );

        let mut wv = WebViewManager::new(
            hwnd as *mut c_void,
            wv_tx,
            settings.adblock_enabled,
            settings.realtime_compress,
        );
        wv.dark_ui = settings.dark_mode;
        wv.set_google_email_hint(&settings.google_account);
        let mut state = Box::new(State {
            hwnd,
            dpi: real_dpi,
            dpi_aware,
            next_tab_id: 2,
            tabs: vec![Tab::new(1, first_url)],
            active: 0,
            closed_tabs: Vec::new(),
            settings,
            theme,
            wv,
            wv_rx,
            url_focus: false,
            url_selected_all: false,
            focused_form: None,
            menu_open: false,
            profile_open: false,
            ext_popup_open: false,
            bm_overflow_open: false,
            context_menu: None,
            last_ctx_kind: "none",
            last_ctx_items: 0,
            tx,
            rx,
            img_tx,
            img_rx,
            fav_tx,
            fav_rx,
            ext_tx,
            ext_rx,
            favicons: HashMap::new(),
            fav_pending: HashSet::new(),
            size: (init_w, init_h),
            navs: 0,
            blocked: 0,
            paints: 0,
            ticks: 0,
            cache_hits: 0,
            zoom: 100,
            find_active: false,
            find_query: String::new(),
            find_matches: 0,
            find_idx: 0,
            bookmarks,
            ext_cache: Vec::new(),
            fonts_cache: None,
            anim: AnimState::new(),
            hit_regions: Vec::new(),
            speed_dial_rects: Vec::new(),
            newtab_pill_rects: Vec::new(),
            newtab_search_rect: None,
            omni_suggestions: Vec::new(),
            omni_sel: None,
            caret_pos: 0,
            blink_on: true,
            blinks: 0,
            vertical: 0,
            hover: ui::hit::HoverTarget::None,
            hover_url: None,
            hover_since: None,
            prefetched: HashSet::new(),
            dragging_scroll: false,
            scroll_drag_offset: 0,
            selecting: false,
            sel_start_line: None,
            sel_end_line: None,
            last_click: (0, 0),
            started: Instant::now(),
            last_metric: Instant::now(),
            last_sleep_check: Instant::now(),
            last_ram_poll: Instant::now(),
            last_rt_trim: Instant::now(),
            last_cdp_purge: Instant::now(),
            ram_ws_mb: init_ws,
            ram_priv_mb: init_priv,
            ram_procs: init_procs,
            eco_procs: 0,
            rt_trims: 0,
            cdp_purges: 0,
            oom_guard: memopt::OomGuard::default(),
            oom_recoveries: 0,
            ext_ui_opened: 0,
            google_session_active: false,
            store_installed: 0,
            ext_store_status: String::new(),
            store_hits: Vec::new(),
            store_query: String::new(),
            import_summary: String::new(),
            import_browsers_count,
            auto_exit,
            metrics,
        });
        state.refresh_ext_cache();

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut State) as isize);
        let bm_hosts: Vec<String> = state
            .bookmarks
            .iter()
            .take(6)
            .map(|b| host_of(&b.url))
            .collect();
        for bh in bm_hosts {
            request_favicon(&mut state, &bh);
        }
        if std::env::var("LUMEN_QUIET").is_err() {
            ShowWindow(hwnd, 9);
        }
        navigate(&mut state, &home, false);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !icon_big.is_null() {
            DestroyIcon(icon_big);
        }
        if !icon_sm.is_null() {
            DestroyIcon(icon_sm);
        }
    }
}
