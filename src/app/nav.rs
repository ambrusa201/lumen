//! Navigation, search, form submission, keyboard shortcuts, and internal actions (`action:...`).

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;

use crate::html::{ControlKind, Document, Kind};
use crate::theme::{Theme, to_argb};
use crate::ui::hit::OmniSuggestion;
use crate::ui::icons::Icon;
use crate::ui::{EngineMode, MAX_TABS, RenderedLine, SPEED_DIAL, apply_dwm_theme, host_of, sc, top_h};
use crate::webview::WebViewManager;
use crate::{adblock, cache, clipboard, extstore, favicon, html, image, import, internal, memopt, net, search, security, store};

use super::state::{ExtJobResult, FavMsg, FetchMsg, ImgMsg, State, Tab};

pub fn request_favicon(s: &mut State, host: &str) {
    if std::env::var("LUMEN_NO_FAVICON").is_ok() {
        return;
    }
    let clean = host.trim().to_ascii_lowercase();
    if clean.is_empty()
        || !clean.contains('.')
        || s.favicons.contains_key(&clean)
        || s.fav_pending.contains(&clean)
        || s.fav_pending.len() >= 12
    {
        return;
    }
    s.fav_pending.insert(clean.clone());
    let tx = s.fav_tx.clone();
    std::thread::spawn(move || {
        if let Some(bytes) = favicon::fetch_favicon_bytes(&clean) {
            let _ = tx.send(FavMsg { host: clean, bytes });
        }
    });
}

pub fn spawn_store_install(s: &mut State, kind: extstore::StoreKind, id_or_slug: String) {
    s.ext_store_status = format!("Downloading and unpacking extension: {id_or_slug}…");
    s.tabs[s.active].status = s.ext_store_status.clone();
    refresh_internal_if_needed(s);
    let tx = s.ext_tx.clone();
    std::thread::spawn(move || {
        let res = match kind {
            extstore::StoreKind::Chrome => extstore::install_from_chrome(&id_or_slug),
            extstore::StoreKind::Firefox => extstore::install_from_firefox(&id_or_slug),
        };
        match res {
            Ok((name, dir)) => {
                let _ = tx.send(ExtJobResult::Installed {
                    name,
                    dir: dir.to_string_lossy().into_owned(),
                });
            }
            Err(e) => {
                let _ = tx.send(ExtJobResult::Error(e));
            }
        }
    });
}

pub fn spawn_store_url(s: &mut State, url: String) {
    s.ext_store_status = "Downloading extension from store…".into();
    s.tabs[s.active].status = s.ext_store_status.clone();
    refresh_internal_if_needed(s);
    let tx = s.ext_tx.clone();
    std::thread::spawn(move || match extstore::install_from_direct_url(&url) {
        Ok((name, dir)) => {
            let _ = tx.send(ExtJobResult::Installed {
                name,
                dir: dir.to_string_lossy().into_owned(),
            });
        }
        Err(e) => {
            let _ = tx.send(ExtJobResult::Error(e));
        }
    });
}

pub fn spawn_firefox_search(s: &mut State, query: String) {
    s.store_query = query.clone();
    s.ext_store_status = format!("Searching Firefox Add-ons store: \"{query}\"…");
    s.tabs[s.active].status = s.ext_store_status.clone();
    refresh_internal_if_needed(s);
    let tx = s.ext_tx.clone();
    std::thread::spawn(move || match extstore::search_firefox_addons(&query) {
        Ok(hits) => {
            let _ = tx.send(ExtJobResult::SearchHits { query, hits });
        }
        Err(e) => {
            let _ = tx.send(ExtJobResult::Error(e));
        }
    });
}

pub fn count_find(lines: &[RenderedLine], query: &str) -> usize {
    if query.is_empty() {
        return 0;
    }
    let q = query.to_ascii_lowercase();
    lines
        .iter()
        .filter(|l| l.plain.to_ascii_lowercase().contains(&q))
        .count()
}

pub fn jump_to_find(s: &mut State, delta: isize) {
    let q = s.find_query.to_ascii_lowercase();
    if q.is_empty() {
        s.find_matches = 0;
        s.find_idx = 0;
        return;
    }
    let top = s.top_h();
    let t = &mut s.tabs[s.active];
    let matching: Vec<i32> = t
        .lines
        .iter()
        .filter(|l| l.plain.to_ascii_lowercase().contains(&q))
        .map(|l| l.y)
        .collect();
    s.find_matches = matching.len();
    if matching.is_empty() {
        s.find_idx = 0;
        return;
    }
    let n = matching.len() as isize;
    let next = ((s.find_idx as isize + delta) % n + n) % n;
    s.find_idx = next as usize;
    let target_y = matching[s.find_idx];
    let max_scroll = (t.content_height - (s.size.1 - top - 40)).max(0);
    t.scroll = (target_y - 120).clamp(0, max_scroll);
}

pub fn search_url(query: &str, engine_idx: usize) -> String {
    let (_, base) = store::SEARCH_ENGINES
        .get(engine_idx)
        .copied()
        .unwrap_or(store::SEARCH_ENGINES[0]);
    format!("{base}{}", net::url_encode(query))
}

pub fn normalize(input: &str, engine_idx: usize) -> Result<security::Target, String> {
    let s = input.trim();
    let has_scheme = s.find(':').is_some_and(|i| {
        i > 0 && s[..i].bytes().all(|b| b.is_ascii_alphabetic())
    });
    let candidate = if has_scheme
        || s.contains("://")
        || s.eq_ignore_ascii_case("about:blank")
        || s.eq_ignore_ascii_case("about:newtab")
    {
        s.to_string()
    } else if s.contains('.') && !s.contains(' ') {
        format!("https://{s}")
    } else if s.is_empty() {
        "about:blank".to_string()
    } else {
        search_url(s, engine_idx)
    };
    security::classify(&candidate)
}

pub fn build_omnibox(s: &mut State) {
    s.omni_suggestions.clear();
    let q = s.tabs[s.active].url.trim().to_string();
    let ql = q.to_ascii_lowercase();
    let mut seen = HashSet::new();

    for (name, _, url, _) in SPEED_DIAL {
        if !q.is_empty()
            && (name.to_ascii_lowercase().contains(&ql) || url.to_ascii_lowercase().contains(&ql))
            && seen.insert(url.to_string())
        {
            s.omni_suggestions.push(OmniSuggestion {
                icon: Icon::Globe,
                label: format!("{name} — {url}"),
                url: url.to_string(),
            });
        }
        if s.omni_suggestions.len() >= 2 {
            break;
        }
    }

    for b in &s.bookmarks {
        if q.is_empty()
            || b.label.to_ascii_lowercase().contains(&ql)
            || b.url.to_ascii_lowercase().contains(&ql)
        {
            if seen.insert(b.url.clone()) {
                s.omni_suggestions.push(OmniSuggestion {
                    icon: Icon::StarFilled,
                    label: format!("{} — {}", b.label, b.url),
                    url: b.url.clone(),
                });
            }
        }
        if s.omni_suggestions.len() >= 4 {
            break;
        }
    }

    for u in store::history().into_iter().rev() {
        if q.is_empty() || u.to_ascii_lowercase().contains(&ql) {
            if seen.insert(u.clone()) {
                s.omni_suggestions.push(OmniSuggestion {
                    icon: Icon::HistoryClock,
                    label: u.clone(),
                    url: u,
                });
            }
        }
        if s.omni_suggestions.len() >= 5 {
            break;
        }
    }

    if ql.starts_with("lumen") {
        for (lbl, u) in [
            ("Import", "lumen://import"),
            ("Extensions", "lumen://extensions"),
            ("Settings", "lumen://settings"),
            ("History", "lumen://history"),
            ("Bookmarks", "lumen://bookmarks"),
            ("Downloads", "lumen://downloads"),
        ] {
            if u.contains(&ql) && seen.insert(u.to_string()) && s.omni_suggestions.len() < 6 {
                s.omni_suggestions.push(OmniSuggestion {
                    icon: Icon::Gear,
                    label: format!("{lbl} ({u})"),
                    url: u.to_string(),
                });
            }
        }
    }

    if !q.is_empty()
        && !q.starts_with("http://")
        && !q.starts_with("https://")
        && !q.starts_with("lumen://")
        && !q.starts_with("about:")
    {
        let eng = store::SEARCH_ENGINES
            .get(s.settings.search_engine)
            .unwrap_or(&store::SEARCH_ENGINES[0])
            .0;
        s.omni_suggestions.push(OmniSuggestion {
            icon: Icon::Search,
            label: format!("Search: \"{q}\" ({eng})"),
            url: search_url(&q, s.settings.search_engine),
        });
    }
    if let Some(sel) = s.omni_sel {
        if sel >= s.omni_suggestions.len() {
            s.omni_sel = None;
        }
    }
}

pub fn apply_import_report(s: &mut State, rep: import::ImportReport) {
    for dir in &rep.extension_dirs {
        let _ = s.wv.install_extension_now(dir);
    }
    s.refresh_ext_cache();
    if let Some(acc) = &rep.account_set {
        if s.settings.google_account.is_empty() {
            s.settings.google_account = acc.clone();
            store::save_settings(&s.settings);
            s.wv.set_google_email_hint(&s.settings.google_account);
        }
    }
    s.bookmarks = store::bookmarks();
    s.import_summary = format!(
        "{} imported: +{} bookmarks, +{} history, +{} new extensions",
        rep.browser_name, rep.bookmarks_added, rep.history_added, rep.extensions_added
    );
    s.tabs[s.active].status = s.import_summary.clone();
}

pub fn handle_action(s: &mut State, action: &str) -> bool {
    if action == "action:toggle_theme" {
        s.settings.dark_mode = !s.settings.dark_mode;
        s.theme = Theme::for_mode(s.settings.dark_mode);
        s.wv.dark_ui = s.settings.dark_mode;
        store::save_settings(&s.settings);
        unsafe { apply_dwm_theme(s.hwnd, &s.theme) };
        refresh_internal_if_needed(s);
        return true;
    }
    if action == "action:toggle_images" {
        s.settings.images_enabled = !s.settings.images_enabled;
        store::save_settings(&s.settings);
        refresh_internal_if_needed(s);
        return true;
    }
    if action == "action:toggle_adblock" {
        s.settings.adblock_enabled = !s.settings.adblock_enabled;
        s.wv.set_adblock(s.settings.adblock_enabled);
        store::save_settings(&s.settings);
        refresh_internal_if_needed(s);
        return true;
    }
    if action == "action:toggle_sleep" {
        s.settings.sleep_tabs_enabled = !s.settings.sleep_tabs_enabled;
        store::save_settings(&s.settings);
        refresh_internal_if_needed(s);
        return true;
    }
    if action == "action:toggle_realtime_compress" {
        s.settings.realtime_compress = !s.settings.realtime_compress;
        s.wv.set_realtime_compress(s.settings.realtime_compress);
        store::save_settings(&s.settings);
        refresh_internal_if_needed(s);
        return true;
    }
    if action == "action:toggle_keep_awake" {
        let idx = s.active;
        let next = !s.tabs[idx].keep_awake;
        s.tabs[idx].keep_awake = next;
        let tid = s.tabs[idx].id;
        s.wv.set_keep_awake(tid, next);
        s.tabs[idx].status = if next {
            "Tab kept awake (audio/video will not sleep)".into()
        } else {
            "Keep awake disabled".into()
        };
        return true;
    }
    if let Some(id) = action.strip_prefix("action:install_cws:") {
        spawn_store_install(s, extstore::StoreKind::Chrome, id.trim().to_string());
        return true;
    }
    if let Some(slug) = action.strip_prefix("action:install_amo:") {
        spawn_store_install(s, extstore::StoreKind::Firefox, slug.trim().to_string());
        return true;
    }
    if action == "action:trim_mem" {
        let susp = s.wv.suspend_background_tabs(true);
        let (_, ws, priv_u) = memopt::trim_working_set_aggressive();
        s.ram_ws_mb = ws;
        s.ram_priv_mb = priv_u;
        s.rt_trims += 1;
        s.tabs[s.active].status = format!(
            "memory trimmed ({ws:.1} MB working set, {susp} background tabs suspended)"
        );
        refresh_internal_if_needed(s);
        return true;
    }
    if let Some(rest) = action.strip_prefix("action:import_all:") {
        if let Ok(idx) = rest.parse::<usize>() {
            let list = import::detect_browsers();
            if let Some(src) = list.get(idx) {
                let rep = import::import_all(src);
                apply_import_report(s, rep);
                refresh_internal_if_needed(s);
            }
        }
        return true;
    }
    if let Some(rest) = action.strip_prefix("action:import_bm:") {
        if let Ok(idx) = rest.parse::<usize>() {
            let list = import::detect_browsers();
            if let Some(src) = list.get(idx) {
                let rep = import::import_bookmarks(src);
                apply_import_report(s, rep);
                refresh_internal_if_needed(s);
            }
        }
        return true;
    }
    if let Some(rest) = action.strip_prefix("action:import_hist:") {
        if let Ok(idx) = rest.parse::<usize>() {
            let list = import::detect_browsers();
            if let Some(src) = list.get(idx) {
                let rep = import::import_history(src);
                apply_import_report(s, rep);
                refresh_internal_if_needed(s);
            }
        }
        return true;
    }
    if let Some(rest) = action.strip_prefix("action:import_ext:") {
        if let Ok(idx) = rest.parse::<usize>() {
            let list = import::detect_browsers();
            if let Some(src) = list.get(idx) {
                let rep = import::import_extensions(src);
                apply_import_report(s, rep);
                refresh_internal_if_needed(s);
            }
        }
        return true;
    }
    if let Some(rest) = action.strip_prefix("action:policy:") {
        if let Ok(idx) = rest.parse::<usize>() {
            if idx <= 2 {
                s.settings.engine_policy = idx;
                store::save_settings(&s.settings);
                refresh_internal_if_needed(s);
            }
        }
        return true;
    }
    if let Some(rest) = action.strip_prefix("action:engine:") {
        if let Ok(idx) = rest.parse::<usize>() {
            if idx < store::SEARCH_ENGINES.len() {
                s.settings.search_engine = idx;
                store::save_settings(&s.settings);
                s.tabs[s.active].status =
                    format!("Search engine: {}", store::SEARCH_ENGINES[idx].0);
                refresh_internal_if_needed(s);
            }
        }
        return true;
    }
    if action == "action:google_signin" {
        s.profile_open = false;
        let url = if s.settings.google_account.contains('@') {
            format!(
                "https://accounts.google.com/AccountChooser?Email={}&continue=https://myaccount.google.com/",
                net::url_encode(&s.settings.google_account)
            )
        } else {
            "https://accounts.google.com/ServiceLogin?continue=https://myaccount.google.com/"
                .to_string()
        };
        navigate_mode(s, &url, true, Some(EngineMode::Pro));
        return true;
    }
    if action == "action:google_signout" {
        s.settings.google_account.clear();
        s.google_session_active = false;
        s.wv.set_google_email_hint("");
        store::save_settings(&s.settings);
        refresh_internal_if_needed(s);
        return true;
    }
    if action == "action:switch_to_pro" {
        let u = s.tabs[s.active].url.clone();
        navigate_mode(s, &u, false, Some(EngineMode::Pro));
        return true;
    }
    if let Some(d) = action.strip_prefix("action:open_ext_ui:") {
        let dpi = s.dpi;
        let anchor = (s.size.0 - sc(150, dpi), top_h(dpi));
        let u = s.tabs[s.active].url.clone();
        let t = s.tabs[s.active].title.clone();
        match s.wv.open_extension_ui(d, false, anchor, dpi, (&u, &t)) {
            Ok(msg) => {
                s.ext_ui_opened += 1;
                s.tabs[s.active].status = msg;
            }
            Err(e) => s.tabs[s.active].status = e,
        }
        return true;
    }
    if let Some(d) = action.strip_prefix("action:open_ext_opts:") {
        let dpi = s.dpi;
        let anchor = (s.size.0 - sc(150, dpi), top_h(dpi));
        let u = s.tabs[s.active].url.clone();
        let t = s.tabs[s.active].title.clone();
        match s.wv.open_extension_ui(d, true, anchor, dpi, (&u, &t)) {
            Ok(msg) => {
                s.ext_ui_opened += 1;
                s.tabs[s.active].status = msg;
            }
            Err(e) => s.tabs[s.active].status = e,
        }
        return true;
    }
    if action == "action:install_sample_ext" {
        match WebViewManager::create_sample_mv3_extension() {
            Ok(dir) => match s.wv.install_extension_now(&dir) {
                Ok(()) => {
                    s.refresh_ext_cache();
                    s.tabs[s.active].status =
                        "Installed LumenBooster MV3 extension (active in Pro engine)".into();
                }
                Err(e) => s.tabs[s.active].status = format!("error: extension: {e}"),
            },
            Err(e) => s.tabs[s.active].status = format!("error: extension: {e}"),
        }
        refresh_internal_if_needed(s);
        return true;
    }
    if action == "action:cleanup_exts" {
        let removed = store::cleanup_wv2_extensions();
        s.refresh_ext_cache();
        s.wv.sync_profile_extensions();
        s.ext_store_status =
            format!("Cleanup done: {removed} duplicate / built-in system extensions removed.");
        s.tabs[s.active].status = s.ext_store_status.clone();
        refresh_internal_if_needed(s);
        return true;
    }
    if let Some(d) = action.strip_prefix("action:del_ext:") {
        store::remove_wv2_extension_dir(d);
        s.refresh_ext_cache();
        s.wv.sync_profile_extensions();
        refresh_internal_if_needed(s);
        return true;
    }
    if action == "action:clear_cache" {
        cache::clear_all();
        net::clear_cookies();
        s.prefetched.clear();
        s.tabs[s.active].status = "cache and cookies cleared".into();
        refresh_internal_if_needed(s);
        return true;
    }
    if action == "action:clear_history" {
        store::clear_history();
        refresh_internal_if_needed(s);
        return true;
    }
    if let Some(u) = action.strip_prefix("action:del_bm:") {
        store::remove_bookmark(u);
        s.bookmarks = store::bookmarks();
        refresh_internal_if_needed(s);
        return true;
    }
    false
}

pub fn refresh_internal_if_needed(s: &mut State) {
    let cur = s.tabs[s.active].url.clone();
    if let Some(page) = cur.strip_prefix("lumen://") {
        let doc = internal::build_internal(page, &s.settings, &s.internal_stats());
        let t = &mut s.tabs[s.active];
        t.title = doc.title.clone();
        t.doc = doc;
        t.layout_done = false;
    }
}

pub fn navigate(s: &mut State, input: &str, push: bool) {
    navigate_full(s, input, push, true, None, None);
}

pub fn navigate_mode(s: &mut State, input: &str, push: bool, forced: Option<EngineMode>) {
    navigate_full(s, input, push, true, None, forced);
}

pub fn navigate_full(
    s: &mut State,
    input: &str,
    push: bool,
    allow_cache: bool,
    post_body: Option<String>,
    forced_mode: Option<EngineMode>,
) {
    if input.starts_with("action:") && handle_action(s, input) {
        s.sync_webview();
        unsafe { InvalidateRect(s.hwnd, std::ptr::null(), 0) };
        return;
    }
    s.close_overlays();
    s.omni_sel = None;
    s.focused_form = None;
    s.sel_start_line = None;
    s.sel_end_line = None;

    let target = match normalize(input, s.settings.search_engine) {
        Ok(t) => t,
        Err(e) => {
            s.tabs[s.active].status = format!("BLOCKED: {e}");
            s.blocked += 1;
            s.sync_webview();
            unsafe { InvalidateRect(s.hwnd, std::ptr::null(), 0) };
            return;
        }
    };

    match target {
        security::Target::Blank => {
            let tab = &mut s.tabs[s.active];
            if push && tab.hist.get(tab.hist_pos).map(|s| s.as_str()) != Some("about:blank") {
                tab.hist.truncate(tab.hist_pos + 1);
                tab.hist.push("about:blank".into());
                tab.hist_pos = tab.hist.len() - 1;
            }
            tab.engine = EngineMode::Lite;
            tab.discarded = false;
            tab.nav_gen += 1;
            tab.url = "about:blank".into();
            tab.final_url = "about:blank".into();
            tab.status = "ready (new tab)".into();
            tab.loading = false;
            tab.doc = Document::default();
            tab.lines.clear();
            tab.image_boxes.clear();
            tab.table_rows.clear();
            tab.form_boxes.clear();
            tab.hr_boxes.clear();
            tab.images.clear();
            tab.form_values.clear();
            tab.title = "New Tab".into();
            tab.layout_done = false;
            tab.scroll = 0;
            let cp = tab.url.len();
            s.navs += 1;
            s.url_focus = false;
            s.url_selected_all = false;
            s.caret_pos = cp;
            s.sync_webview();
            unsafe { InvalidateRect(s.hwnd, std::ptr::null(), 0) };
        }
        security::Target::Internal(page) => {
            let full = format!("lumen://{page}");
            let doc = internal::build_internal(&page, &s.settings, &s.internal_stats());
            let tab = &mut s.tabs[s.active];
            if push && tab.hist.get(tab.hist_pos) != Some(&full) {
                tab.hist.truncate(tab.hist_pos + 1);
                tab.hist.push(full.clone());
                tab.hist_pos = tab.hist.len() - 1;
            }
            tab.engine = EngineMode::Lite;
            tab.discarded = false;
            tab.nav_gen += 1;
            tab.url = full.clone();
            tab.final_url = full;
            tab.title = doc.title.clone();
            tab.status = format!("ready · {}", tab.title);
            tab.loading = false;
            tab.last_fetch_ms = 0;
            tab.from_cache = true;
            tab.doc = doc;
            tab.images.clear();
            tab.form_values.clear();
            tab.layout_done = false;
            tab.scroll = 0;
            let cp = tab.url.len();
            s.navs += 1;
            s.url_focus = false;
            s.url_selected_all = false;
            s.caret_pos = cp;
            s.sync_webview();
            unsafe { InvalidateRect(s.hwnd, std::ptr::null(), 0) };
        }
        security::Target::Web(url) => {
            let use_pro = match forced_mode {
                Some(EngineMode::Pro) => true,
                Some(EngineMode::Lite) => false,
                None => adblock::needs_pro_engine(&url, s.settings.engine_policy),
            };

            let idx = s.active;
            let tab_id = s.tabs[idx].id;
            {
                let tab = &mut s.tabs[idx];
                if push && tab.hist.get(tab.hist_pos) != Some(&url) {
                    tab.hist.truncate(tab.hist_pos + 1);
                    tab.hist.push(url.clone());
                    tab.hist_pos = tab.hist.len() - 1;
                }
                tab.nav_gen += 1;
                tab.discarded = false;
                tab.url = url.clone();
                tab.final_url = url.clone();
                tab.loading = true;
                tab.load_started = Instant::now();
                tab.from_cache = false;
            }
            s.navs += 1;
            s.url_focus = false;
            s.url_selected_all = false;
            s.caret_pos = url.len();
            store::add_history(&url);
            let h_fav = host_of(&url);
            request_favicon(s, &h_fav);

            if use_pro {
                let bounds = s.wv_bounds();
                {
                    let tab = &mut s.tabs[idx];
                    tab.engine = EngineMode::Pro;
                    tab.status = "Starting Pro engine…".into();
                    tab.doc = Document::default();
                    tab.lines.clear();
                    tab.images.clear();
                }
                s.wv.open_or_navigate(tab_id, &url, bounds);
                s.sync_webview();
                unsafe { InvalidateRect(s.hwnd, std::ptr::null(), 0) };
                return;
            }

            let nav_gen = s.tabs[idx].nav_gen;
            {
                let tab = &mut s.tabs[idx];
                tab.engine = EngineMode::Lite;
                tab.status = "loading…".into();
                tab.doc = Document::default();
                tab.lines.clear();
                tab.image_boxes.clear();
                tab.table_rows.clear();
                tab.form_boxes.clear();
                tab.hr_boxes.clear();
                tab.images.clear();
                tab.form_values.clear();
                tab.title.clear();
                tab.layout_done = false;
                tab.scroll = 0;
            }
            s.sync_webview();

            if allow_cache && post_body.is_none() {
                if let Some(hit) = cache::get_page(&url) {
                    let resp = net::PageResponse {
                        status: hit.status,
                        final_url: hit.final_url,
                        body: hit.body,
                        raw_bytes: Vec::new(),
                        is_download: false,
                        elapsed_ms: 0,
                        from_cache: true,
                    };
                    apply_page_response(s, tab_id, nav_gen, resp);
                    unsafe { InvalidateRect(s.hwnd, std::ptr::null(), 0) };
                    return;
                }
            }

            unsafe { InvalidateRect(s.hwnd, std::ptr::null(), 0) };
            let tx = s.tx.clone();
            std::thread::spawn(move || {
                let r = net::fetch_page(&url, allow_cache, post_body.as_deref());
                let _ = tx.send(FetchMsg {
                    tab_id,
                    nav_gen,
                    result: r,
                });
            });
        }
    }
}

pub fn apply_page_response(s: &mut State, tab_id: u64, nav_gen: u64, resp: net::PageResponse) {
    let Some(tab_idx) = s.tab_idx_by_id(tab_id) else {
        return;
    };
    if s.tabs[tab_idx].nav_gen != nav_gen || s.tabs[tab_idx].engine != EngineMode::Lite {
        return;
    }

    if resp.is_download {
        match net::save_download(&resp.final_url, &resp.raw_bytes) {
            Ok((name, path)) => {
                let kb = (resp.raw_bytes.len() / 1024).max(1);
                store::add_download(&name, &path.to_string_lossy(), &resp.final_url, kb);
                let doc = internal::build_internal("downloads", &s.settings, &s.internal_stats());
                let t = &mut s.tabs[tab_idx];
                t.loading = false;
                t.status = format!("downloaded: {name} ({kb} KB) -> Downloads");
                t.doc = doc;
                t.title = format!("Downloaded: {name}");
                t.layout_done = false;
            }
            Err(e) => {
                s.tabs[tab_idx].loading = false;
                s.tabs[tab_idx].status = format!("error: download: {e}");
            }
        }
        return;
    }

    if resp.from_cache {
        s.cache_hits += 1;
    }

    let clean = security::sanitize_html(&resp.body);
    let mut doc = html::parse(&clean);
    if let Some(hits) = search::parse(&clean) {
        doc.blocks.clear();
        doc.results = hits;
    }

    let mut img_urls: Vec<String> = Vec::new();
    let mut seen_img = HashSet::new();
    let base_url = resp.final_url.clone();
    if s.settings.images_enabled {
        for b in &doc.blocks {
            if let Kind::Image { src, .. } = &b.kind {
                if let Some(full) = security::safe_href(src, &base_url) {
                    if seen_img.insert(full.clone()) {
                        img_urls.push(full);
                        if img_urls.len() >= 14 {
                            break;
                        }
                    }
                }
            }
        }
    }

    let mut fvals = HashMap::new();
    for (bi, b) in doc.blocks.iter().enumerate() {
        if let Kind::FormControl {
            kind: ControlKind::TextInput | ControlKind::Password,
            value,
            ..
        } = &b.kind
        {
            fvals.insert(bi, value.clone());
        }
    }

    let kb = resp.body.len() / 1024;
    let cache_tag = if resp.from_cache { " · cache" } else { "" };
    let title = doc.title.clone();
    let mut status = format!(
        "ready ({}, {} KB, {} ms{cache_tag})",
        resp.status, kb, resp.elapsed_ms
    );
    if !title.is_empty() {
        status.push_str(&format!(" · {title}"));
    }

    let t = &mut s.tabs[tab_idx];
    t.final_url = resp.final_url;
    t.loading = false;
    t.last_fetch_ms = resp.elapsed_ms;
    t.from_cache = resp.from_cache;
    t.doc = doc;
    t.form_values = fvals;
    t.status = status;
    t.title = title;
    t.lines.clear();
    t.layout_done = false;

    if !resp.raw_bytes.is_empty() && !img_urls.is_empty() {
        if let Some(dec) =
            image::decode_to_bitmap(&resp.raw_bytes, 660, 440, to_argb(s.theme.main_bg))
        {
            t.images.insert(img_urls[0].clone(), dec);
        }
        return;
    }

    if !img_urls.is_empty() {
        let img_tx = s.img_tx.clone();
        std::thread::spawn(move || {
            for src in img_urls {
                if let Ok(bytes) = net::fetch_image_bytes(&src) {
                    if img_tx
                        .send(ImgMsg {
                            tab_id,
                            nav_gen,
                            src,
                            bytes,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        });
    }
}

pub fn submit_form(s: &mut State, form_id: usize) {
    let tab = &s.tabs[s.active];
    let Some(fdef) = tab.doc.forms.get(form_id).cloned() else {
        return;
    };
    let mut pairs: Vec<(String, String)> = fdef.hidden.clone();
    for (bi, b) in tab.doc.blocks.iter().enumerate() {
        if let Kind::FormControl {
            form_id: fid,
            kind: ControlKind::TextInput | ControlKind::Password,
            name,
            ..
        } = &b.kind
        {
            if *fid == form_id && !name.is_empty() {
                let val = tab.form_values.get(&bi).cloned().unwrap_or_default();
                pairs.push((name.clone(), val));
            }
        }
    }
    let query = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", net::url_encode(k), net::url_encode(v)))
        .collect::<Vec<_>>()
        .join("&");

    let base = tab.final_url.clone();
    if fdef.action == "action:store_search" && base.starts_with("lumen://") {
        let q_raw = pairs
            .first()
            .map(|(_, v)| v.trim().to_string())
            .unwrap_or_default();
        if q_raw.is_empty() {
            return;
        }
        if let Some((kind, id)) = extstore::detect_store_target(&q_raw) {
            spawn_store_install(s, kind, id);
        } else {
            spawn_firefox_search(s, q_raw);
        }
        s.sync_webview();
        unsafe { InvalidateRect(s.hwnd, std::ptr::null(), 0) };
        return;
    }
    let target = if fdef.action.is_empty() {
        base
    } else {
        match security::safe_href(&fdef.action, &base) {
            Some(u) => u,
            None => {
                s.tabs[s.active].status = "BLOCKED: unsafe form target".into();
                s.blocked += 1;
                return;
            }
        }
    };

    if fdef.method == "POST" {
        navigate_full(s, &target, true, false, Some(query), None);
    } else {
        let sep = if target.contains('?') { '&' } else { '?' };
        let full = if query.is_empty() {
            target
        } else {
            format!("{target}{sep}{query}")
        };
        navigate_full(s, &full, true, false, None, None);
    }
}

pub fn toggle_active_engine(s: &mut State) {
    let cur = s.tabs[s.active].url.clone();
    if !cur.starts_with("http://") && !cur.starts_with("https://") {
        return;
    }
    let next = if s.tabs[s.active].engine == EngineMode::Lite {
        EngineMode::Pro
    } else {
        EngineMode::Lite
    };
    navigate_mode(s, &cur, false, Some(next));
}

pub fn go_history(s: &mut State, delta: isize) {
    let tab = &mut s.tabs[s.active];
    if tab.engine == EngineMode::Pro {
        let tid = tab.id;
        let handled = if delta < 0 {
            s.wv.go_back(tid)
        } else {
            s.wv.go_forward(tid)
        };
        if handled {
            return;
        }
    }
    let tab = &mut s.tabs[s.active];
    let new_pos = tab.hist_pos as isize + delta;
    if new_pos < 0 || new_pos >= tab.hist.len() as isize {
        return;
    }
    tab.hist_pos = new_pos as usize;
    let url = tab.hist[tab.hist_pos].clone();
    navigate(s, &url, false);
}

pub fn new_tab_with_url(s: &mut State, url: &str, switch: bool) {
    if s.tabs.len() >= MAX_TABS {
        return;
    }
    let id = s.next_tab_id;
    s.next_tab_id += 1;
    let idx = s.tabs.len();
    s.tabs.push(Tab::new(id, "about:blank".into()));
    let prev = s.active;
    s.active = idx;
    s.url_focus = false;
    if url != "about:blank" {
        navigate(s, url, false);
    }
    if !switch {
        s.active = prev;
    }
    s.sync_webview();
    unsafe { InvalidateRect(s.hwnd, std::ptr::null(), 0) };
}

pub fn new_tab(s: &mut State) {
    new_tab_with_url(s, "about:blank", true);
}

pub fn close_tab(s: &mut State, idx: usize) {
    if s.tabs.len() <= 1 || idx >= s.tabs.len() {
        return;
    }
    let closed_id = s.tabs[idx].id;
    let closed_url = s.tabs[idx].url.clone();
    s.wv.close_tab(closed_id);
    if closed_url != "about:blank" {
        s.closed_tabs.push(closed_url);
        if s.closed_tabs.len() > 20 {
            s.closed_tabs.remove(0);
        }
    }
    s.tabs.remove(idx);
    if s.active >= s.tabs.len() {
        s.active = s.tabs.len() - 1;
    }
    s.sync_webview();
    unsafe { InvalidateRect(s.hwnd, std::ptr::null(), 0) };
}

pub fn reopen_closed_tab(s: &mut State) {
    if let Some(u) = s.closed_tabs.pop() {
        new_tab_with_url(s, &u, true);
    }
}

pub fn open_devtools_for_active(s: &mut State) {
    let tid = s.tabs[s.active].id;
    if s.tabs[s.active].engine == EngineMode::Pro {
        if s.wv.open_devtools(tid) {
            s.tabs[s.active].status = "DevTools opened (F12)".into();
        }
    } else {
        let u = s.tabs[s.active].url.clone();
        if u.starts_with("http://") || u.starts_with("https://") {
            navigate_mode(s, &u, false, Some(EngineMode::Pro));
            s.tabs[s.active].status = "Switched to Pro mode — press F12 for DevTools".into();
        } else {
            s.tabs[s.active].status = "DevTools is available on web pages (F12)".into();
        }
    }
}

pub fn selected_text(s: &State) -> String {
    let (Some(a), Some(b)) = (s.sel_start_line, s.sel_end_line) else {
        return String::new();
    };
    let (lo, hi) = (a.min(b), a.max(b));
    let lines = &s.tabs[s.active].lines;
    if lines.is_empty() {
        return String::new();
    }
    lines[lo..=hi.min(lines.len() - 1)]
        .iter()
        .map(|l| l.plain.as_str())
        .collect::<Vec<_>>()
        .join("\r\n")
}

pub fn execute_menu_item(s: &mut State, idx: i32, hwnd: HWND) {
    match idx {
        0 => new_tab(s),
        1 => {
            if s.tabs[s.active].engine == EngineMode::Pro {
                let tid = s.tabs[s.active].id;
                s.wv.reload(tid);
            } else {
                let u = s.tabs[s.active].url.clone();
                navigate_full(s, &u, false, false, None, None);
            }
        }
        2 => {
            s.zoom = (s.zoom + 10).min(200);
            let tid = s.tabs[s.active].id;
            if s.tabs[s.active].engine == EngineMode::Pro {
                s.wv.set_zoom(tid, s.zoom);
            }
            for t in &mut s.tabs {
                t.layout_done = false;
            }
        }
        3 => {
            s.zoom = (s.zoom - 10).max(50);
            let tid = s.tabs[s.active].id;
            if s.tabs[s.active].engine == EngineMode::Pro {
                s.wv.set_zoom(tid, s.zoom);
            }
            for t in &mut s.tabs {
                t.layout_done = false;
            }
        }
        4 => reopen_closed_tab(s),
        5 => navigate(s, "lumen://import", true),
        6 => toggle_active_engine(s),
        7 => navigate(s, "lumen://extensions", true),
        8 => open_devtools_for_active(s),
        9 => {
            handle_action(s, "action:trim_mem");
        }
        10 => navigate(s, "lumen://history", true),
        11 => navigate(s, "lumen://bookmarks", true),
        12 => navigate(s, "lumen://downloads", true),
        13 => navigate(s, "lumen://settings", true),
        14 => unsafe {
            DestroyWindow(hwnd);
        },
        _ => {}
    }
}

pub fn handle_shortcut(
    s: &mut State,
    hwnd: HWND,
    vk: u32,
    ctrl: bool,
    shift: bool,
    alt: bool,
) -> bool {
    let url = s.tabs[s.active].url.clone();
    if ctrl {
        match vk {
            0x54 if shift => reopen_closed_tab(s),
            0x45 if shift => toggle_active_engine(s),
            0x49 if shift => open_devtools_for_active(s),
            0x54 => new_tab(s),
            0x57 => {
                let a = s.active;
                close_tab(s, a);
            }
            0x4C | 0x4B => {
                s.url_focus = true;
                s.url_selected_all = !s.tabs[s.active].url.is_empty();
                s.focused_form = None;
                s.caret_pos = s.tabs[s.active].url.len();
                build_omnibox(s);
                s.sync_webview();
            }
            0x52 => {
                if s.tabs[s.active].engine == EngineMode::Pro {
                    let tid = s.tabs[s.active].id;
                    s.wv.reload(tid);
                } else {
                    navigate_full(s, &url, false, false, None, None);
                }
            }
            0x46 => {
                s.find_active = true;
                s.url_focus = false;
                s.focused_form = None;
                s.find_idx = 0;
                s.find_matches = count_find(&s.tabs[s.active].lines, &s.find_query);
            }
            0x48 => navigate(s, "lumen://history", true),
            0x42 => navigate(s, "lumen://bookmarks", true),
            0x4A => navigate(s, "lumen://downloads", true),
            0x41 => {
                if s.url_focus {
                    s.url_selected_all = true;
                } else if !s.tabs[s.active].lines.is_empty() {
                    s.sel_start_line = Some(0);
                    s.sel_end_line = Some(s.tabs[s.active].lines.len() - 1);
                }
            }
            0x43 => {
                if s.url_focus {
                    clipboard::copy_text(hwnd, &s.tabs[s.active].url);
                } else if s.find_active {
                    clipboard::copy_text(hwnd, &s.find_query);
                } else if let Some(bi) = s.focused_form {
                    if let Some(val) = s.tabs[s.active].form_values.get(&bi) {
                        clipboard::copy_text(hwnd, val);
                    }
                } else {
                    let txt = selected_text(s);
                    if !txt.is_empty() {
                        clipboard::copy_text(hwnd, &txt);
                        s.tabs[s.active].status = "selection copied to clipboard".into();
                    }
                }
            }
            0x58 => {
                if s.url_focus {
                    let u = s.tabs[s.active].url.clone();
                    clipboard::copy_text(hwnd, &u);
                    s.tabs[s.active].url.clear();
                    s.caret_pos = 0;
                    s.url_selected_all = false;
                    s.omni_sel = None;
                    build_omnibox(s);
                    s.sync_webview();
                } else if s.find_active {
                    let q = s.find_query.clone();
                    clipboard::copy_text(hwnd, &q);
                    s.find_query.clear();
                    s.find_idx = 0;
                    s.find_matches = count_find(&s.tabs[s.active].lines, &s.find_query);
                } else if let Some(bi) = s.focused_form {
                    if let Some(val) = s.tabs[s.active].form_values.get_mut(&bi) {
                        let copied = val.clone();
                        val.clear();
                        clipboard::copy_text(hwnd, &copied);
                    }
                }
            }
            0x56 => {
                if let Some(pasted) = clipboard::paste_text(hwnd) {
                    let clean = pasted.replace(['\r', '\n'], " ");
                    if s.url_focus {
                        if s.url_selected_all {
                            s.tabs[s.active].url.clear();
                            s.caret_pos = 0;
                            s.url_selected_all = false;
                        }
                        let u = &mut s.tabs[s.active].url;
                        let cp = s.caret_pos.min(u.len());
                        u.insert_str(cp, &clean);
                        s.caret_pos = cp + clean.len();
                        build_omnibox(s);
                    } else if let Some(bi) = s.focused_form {
                        s.tabs[s.active]
                            .form_values
                            .entry(bi)
                            .or_default()
                            .push_str(&clean);
                    } else if s.find_active {
                        s.find_query.push_str(&clean);
                        s.find_matches = count_find(&s.tabs[s.active].lines, &s.find_query);
                    }
                }
            }
            0xBB | 0x6B => {
                s.zoom = (s.zoom + 10).min(200);
                let tid = s.tabs[s.active].id;
                if s.tabs[s.active].engine == EngineMode::Pro {
                    s.wv.set_zoom(tid, s.zoom);
                }
                for t in &mut s.tabs {
                    t.layout_done = false;
                }
            }
            0xBD | 0x6D => {
                s.zoom = (s.zoom - 10).max(50);
                let tid = s.tabs[s.active].id;
                if s.tabs[s.active].engine == EngineMode::Pro {
                    s.wv.set_zoom(tid, s.zoom);
                }
                for t in &mut s.tabs {
                    t.layout_done = false;
                }
            }
            0x30 | 0x60 => {
                s.zoom = 100;
                let tid = s.tabs[s.active].id;
                if s.tabs[s.active].engine == EngineMode::Pro {
                    s.wv.set_zoom(tid, 100);
                }
                for t in &mut s.tabs {
                    t.layout_done = false;
                }
            }
            0x09 => {
                let n = s.tabs.len();
                if n > 1 {
                    s.active = if shift {
                        (s.active + n - 1) % n
                    } else {
                        (s.active + 1) % n
                    };
                    s.sync_webview();
                }
            }
            0x31..=0x39 => {
                let i = (vk - 0x31) as usize;
                if i < s.tabs.len() {
                    s.active = i;
                    s.sync_webview();
                }
            }
            _ => return false,
        }
        return true;
    }
    if alt {
        match vk {
            0x25 => go_history(s, -1),
            0x27 => go_history(s, 1),
            0x44 => {
                s.url_focus = true;
                s.url_selected_all = true;
                s.caret_pos = s.tabs[s.active].url.len();
                build_omnibox(s);
                s.sync_webview();
            }
            _ => return false,
        }
        return true;
    }
    match vk {
        0x7B => open_devtools_for_active(s),
        0x72 => {
            if s.find_active && !s.find_query.is_empty() {
                jump_to_find(s, if shift { -1 } else { 1 });
            } else {
                s.find_active = true;
                s.find_matches = count_find(&s.tabs[s.active].lines, &s.find_query);
            }
        }
        0x74 => {
            if s.tabs[s.active].engine == EngineMode::Pro {
                let tid = s.tabs[s.active].id;
                s.wv.reload(tid);
            } else {
                navigate_full(s, &url, false, false, None, None);
            }
        }
        0x75 => {
            s.url_focus = true;
            s.url_selected_all = !s.tabs[s.active].url.is_empty();
            s.focused_form = None;
            s.caret_pos = s.tabs[s.active].url.len();
            build_omnibox(s);
            s.sync_webview();
        }
        0x1B => {
            s.find_active = false;
            s.url_focus = false;
            s.url_selected_all = false;
            s.focused_form = None;
            s.close_overlays();
            s.omni_sel = None;
            s.sync_webview();
        }
        _ => return false,
    }
    true
}
