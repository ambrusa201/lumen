//! Application state (`Tab`, `State`, animations, font/extension caches, and metrics).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use windows_sys::Win32::Foundation::HWND;

use crate::extstore;
use crate::html::Document;
use crate::image::DecodedImage;
use crate::internal::InternalStats;
use crate::net;
use crate::store;
use crate::theme::Theme;
use crate::ui::hit::{ContextMenu, HoverTarget, OmniSuggestion};
use crate::ui::{EngineMode, Fonts, FormBox, HrBox, ImageBox, RenderedLine, TableRowBox, search_left_x, top_h};
use crate::webview::{WebViewManager, WvEvent};

pub struct Tab {
    pub id: u64,
    pub engine: EngineMode,
    pub discarded: bool,
    pub playing_audio: bool,
    pub keep_awake: bool,
    pub url: String,
    pub final_url: String,
    pub title: String,
    pub status: String,
    pub loading: bool,
    pub load_started: Instant,
    pub last_fetch_ms: u64,
    pub from_cache: bool,
    pub doc: Document,
    pub lines: Vec<RenderedLine>,
    pub image_boxes: Vec<ImageBox>,
    pub table_rows: Vec<TableRowBox>,
    pub form_boxes: Vec<FormBox>,
    pub hr_boxes: Vec<HrBox>,
    pub images: HashMap<String, DecodedImage>,
    pub form_values: HashMap<usize, String>,
    pub content_height: i32,
    pub layout_done: bool,
    pub scroll: i32,
    pub hist: Vec<String>,
    pub hist_pos: usize,
    pub nav_gen: u64,
}

impl Tab {
    pub fn new(id: u64, url: String) -> Self {
        Self {
            id,
            engine: EngineMode::Lite,
            discarded: false,
            playing_audio: false,
            keep_awake: false,
            final_url: url.clone(),
            url: url.clone(),
            title: String::new(),
            status: "ready".into(),
            loading: false,
            load_started: Instant::now(),
            last_fetch_ms: 0,
            from_cache: false,
            doc: Document::default(),
            lines: Vec::new(),
            image_boxes: Vec::new(),
            table_rows: Vec::new(),
            form_boxes: Vec::new(),
            hr_boxes: Vec::new(),
            images: HashMap::new(),
            form_values: HashMap::new(),
            content_height: 0,
            layout_done: false,
            scroll: 0,
            hist: vec![url],
            hist_pos: 0,
            nav_gen: 0,
        }
    }

    pub fn can_back(&self) -> bool {
        self.hist_pos > 0 || self.engine == EngineMode::Pro
    }

    pub fn can_forward(&self) -> bool {
        self.hist_pos + 1 < self.hist.len() || self.engine == EngineMode::Pro
    }
}

pub struct FetchMsg {
    pub tab_id: u64,
    pub nav_gen: u64,
    pub result: Result<net::PageResponse, String>,
}

pub struct ImgMsg {
    pub tab_id: u64,
    pub nav_gen: u64,
    pub src: String,
    pub bytes: Vec<u8>,
}

pub struct FavMsg {
    pub host: String,
    pub bytes: Vec<u8>,
}

pub enum ExtJobResult {
    Installed {
        name: String,
        dir: String,
    },
    SearchHits {
        query: String,
        hits: Vec<extstore::AmoHit>,
    },
    Error(String),
}

#[derive(Clone, Debug)]
pub struct ExtMenuEntry {
    pub dir: String,
    pub name: String,
    pub has_options: bool,
}

pub struct AnimState {
    pub hover_t: f32,
    pub popup_t: f32,
    pub spinner_deg: f32,
    pub last_frame: Instant,
}

impl AnimState {
    pub fn new() -> Self {
        Self {
            hover_t: 1.0,
            popup_t: 1.0,
            spinner_deg: 0.0,
            last_frame: Instant::now(),
        }
    }

    pub fn on_hover_change(&mut self) {
        self.hover_t = 0.0;
        self.last_frame = Instant::now();
    }

    pub fn on_popup_open(&mut self) {
        self.popup_t = 0.0;
        self.last_frame = Instant::now();
    }

    pub fn tick(&mut self, loading: bool, any_popup: bool) -> bool {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().clamp(0.005, 0.1);
        self.last_frame = now;
        let mut active = false;
        if self.hover_t < 1.0 {
            self.hover_t = (self.hover_t + dt / 0.12).min(1.0);
            active = true;
        }
        if any_popup && self.popup_t < 1.0 {
            self.popup_t = (self.popup_t + dt / 0.11).min(1.0);
            active = true;
        } else if !any_popup {
            self.popup_t = 1.0;
        }
        if loading {
            self.spinner_deg = (self.spinner_deg + dt * 360.0) % 360.0;
            active = true;
        }
        active
    }
}

pub struct State {
    pub hwnd: HWND,
    pub dpi: i32,
    pub dpi_aware: bool,
    pub next_tab_id: u64,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub closed_tabs: Vec<String>,
    pub settings: store::Settings,
    pub theme: Theme,
    pub wv: WebViewManager,
    pub wv_rx: Receiver<WvEvent>,
    pub url_focus: bool,
    pub url_selected_all: bool,
    pub focused_form: Option<usize>,
    pub menu_open: bool,
    pub profile_open: bool,
    pub ext_popup_open: bool,
    pub bm_overflow_open: bool,
    pub context_menu: Option<ContextMenu>,
    pub last_ctx_kind: &'static str,
    pub last_ctx_items: usize,
    pub tx: Sender<FetchMsg>,
    pub rx: Receiver<FetchMsg>,
    pub img_tx: Sender<ImgMsg>,
    pub img_rx: Receiver<ImgMsg>,
    pub fav_tx: Sender<FavMsg>,
    pub fav_rx: Receiver<FavMsg>,
    pub ext_tx: Sender<ExtJobResult>,
    pub ext_rx: Receiver<ExtJobResult>,
    pub favicons: HashMap<String, DecodedImage>,
    pub fav_pending: HashSet<String>,
    pub size: (i32, i32),
    pub navs: u64,
    pub blocked: u64,
    pub paints: u64,
    pub ticks: u64,
    pub cache_hits: u64,
    pub zoom: i32,
    pub find_active: bool,
    pub find_query: String,
    pub find_matches: usize,
    pub find_idx: usize,
    pub bookmarks: Vec<store::Bookmark>,
    pub ext_cache: Vec<ExtMenuEntry>,
    pub fonts_cache: Option<(i32, i32, Fonts)>,
    pub anim: AnimState,
    pub hit_regions: Vec<(i32, i32, i32, i32, String)>,
    pub speed_dial_rects: Vec<(i32, i32, i32, i32, String)>,
    pub newtab_pill_rects: Vec<(i32, i32, i32, i32, String)>,
    pub newtab_search_rect: Option<(i32, i32, i32, i32)>,
    pub omni_suggestions: Vec<OmniSuggestion>,
    pub omni_sel: Option<usize>,
    pub caret_pos: usize,
    pub blink_on: bool,
    pub blinks: u64,
    pub vertical: usize,
    pub hover: HoverTarget,
    pub hover_url: Option<String>,
    pub hover_since: Option<Instant>,
    pub prefetched: HashSet<String>,
    pub dragging_scroll: bool,
    pub scroll_drag_offset: i32,
    pub selecting: bool,
    pub sel_start_line: Option<usize>,
    pub sel_end_line: Option<usize>,
    pub last_click: (i32, i32),
    pub started: Instant,
    pub last_metric: Instant,
    pub last_sleep_check: Instant,
    pub last_ram_poll: Instant,
    pub last_rt_trim: Instant,
    pub last_cdp_purge: Instant,
    pub ram_ws_mb: f64,
    pub ram_priv_mb: f64,
    pub ram_procs: usize,
    pub eco_procs: usize,
    pub rt_trims: u64,
    pub cdp_purges: u64,
    pub oom_guard: crate::memopt::OomGuard,
    pub oom_recoveries: u64,
    pub ext_ui_opened: u64,
    pub google_session_active: bool,
    pub store_installed: u64,
    pub ext_store_status: String,
    pub store_hits: Vec<extstore::AmoHit>,
    pub store_query: String,
    pub import_summary: String,
    pub import_browsers_count: usize,
    pub auto_exit: Option<u64>,
    pub metrics: Option<String>,
}

impl State {
    pub fn top_h(&self) -> i32 {
        top_h(self.dpi)
    }

    pub fn tab_idx_by_id(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn wv_bounds(&self) -> windows::Win32::Foundation::RECT {
        windows::Win32::Foundation::RECT {
            left: 0,
            top: self.top_h(),
            right: self.size.0,
            bottom: self.size.1,
        }
    }

    pub fn overlay_active(&self) -> bool {
        self.menu_open
            || self.profile_open
            || self.ext_popup_open
            || self.bm_overflow_open
            || (self.url_focus && !self.omni_suggestions.is_empty())
            || self.context_menu.is_some()
    }

    pub fn any_floating_popup(&self) -> bool {
        self.menu_open
            || self.profile_open
            || self.ext_popup_open
            || self.bm_overflow_open
            || self.context_menu.is_some()
    }

    pub fn close_overlays(&mut self) {
        self.menu_open = false;
        self.profile_open = false;
        self.ext_popup_open = false;
        self.bm_overflow_open = false;
        self.context_menu = None;
    }

    pub fn ensure_fonts(&mut self) {
        let need = !matches!(
            &self.fonts_cache,
            Some((z, d, _)) if *z == self.zoom && *d == self.dpi
        );
        if need {
            let f = unsafe { Fonts::new(self.zoom, self.dpi) };
            self.fonts_cache = Some((self.zoom, self.dpi, f));
        }
    }

    pub fn fonts_ref(&self) -> &Fonts {
        &self
            .fonts_cache
            .as_ref()
            .expect("ensure_fonts() must be called before painting")
            .2
    }

    pub fn refresh_ext_cache(&mut self) {
        let dirs = store::wv2_extension_dirs();
        self.ext_cache = dirs
            .into_iter()
            .map(|d| {
                let p = Path::new(&d);
                let leaf = p
                    .file_name()
                    .map(|x| x.to_string_lossy().into_owned())
                    .unwrap_or_else(|| d.clone());
                let name = extstore::read_manifest_name(p, &leaf);
                let ui = extstore::read_manifest_ui(p);
                ExtMenuEntry {
                    dir: d,
                    name,
                    has_options: ui.options.is_some(),
                }
            })
            .collect();
    }

    pub fn sync_webview(&mut self) {
        let idx = self.active;
        if self.tabs[idx].engine == EngineMode::Pro && self.tabs[idx].discarded {
            self.tabs[idx].discarded = false;
            self.tabs[idx].loading = true;
            self.tabs[idx].load_started = Instant::now();
            self.tabs[idx].status = "Waking hibernated tab…".into();
            let tid = self.tabs[idx].id;
            let u = self.tabs[idx].url.clone();
            let b = self.wv_bounds();
            self.wv.open_or_navigate(tid, &u, b);
        }
        let active_pro = if self.tabs[idx].engine == EngineMode::Pro {
            Some(self.tabs[idx].id)
        } else {
            None
        };
        self.wv.sync_visibility(active_pro);
        self.wv.set_overlay_hidden(self.overlay_active());
    }

    pub fn internal_stats(&self) -> InternalStats<'_> {
        InternalStats {
            wv2_loaded_exts: &self.wv.loaded_extensions,
            adblock_hits: self.wv.adblock_count(),
            suspended_tabs: self.wv.suspended_count,
            discarded_tabs: self.wv.discarded_count,
            pro_tabs: self.wv.active_pro_count(),
            ram_ws_mb: self.ram_ws_mb,
            ram_priv_mb: self.ram_priv_mb,
            ram_procs: self.ram_procs,
            rt_trims: self.rt_trims,
            eco_procs: self.eco_procs,
            dpi: self.dpi,
            import_summary: &self.import_summary,
            ext_store_status: &self.ext_store_status,
            store_hits: &self.store_hits,
            store_query: &self.store_query,
        }
    }

    pub fn write_metrics(&self) {
        let Some(path) = &self.metrics else {
            return;
        };
        let t = &self.tabs[self.active];
        let eng = if t.engine == EngineMode::Pro {
            "pro"
        } else {
            "lite"
        };
        let json = format!(
            "{{\"tabs\":{},\"active\":{},\"url\":{},\"status\":{},\"title\":{},\"navs\":{},\"blocked\":{},\"paints\":{},\"ticks\":{},\"blocks\":{},\"lines\":{},\"zoom\":{},\"find_active\":{},\"find_matches\":{},\"menu\":{},\"click\":[{},{}],\"width\":{},\"bookmarks\":{},\"extensions\":{},\"caret_on\":{},\"caret_pos\":{},\"blinks\":{},\"vertical\":{},\"results\":{},\"video_ms\":{},\"cache_hits\":{},\"images_loaded\":{},\"last_fetch_ms\":{},\"dark_mode\":{},\"closed_tabs\":{},\"forms\":{},\"downloads\":{},\"engine\":{},\"wv2_booted\":{},\"wv2_pro_tabs\":{},\"wv2_extensions\":{},\"wv2_suspended\":{},\"wv2_discarded\":{},\"adblock_hits\":{},\"search_x\":{},\"profile_open\":{},\"google_signed_in\":{},\"google_session_active\":{},\"ext_marker\":{},\"ram_ws_mb\":{:.1},\"ram_priv_mb\":{:.1},\"ram_procs\":{},\"rt_trims\":{},\"cdp_purges\":{},\"ext_ui_opened\":{},\"import_browsers\":{},\"dpi\":{},\"dpi_aware\":{},\"custom_titlebar\":true,\"ext_popup\":{},\"keep_awake\":{},\"favicons_loaded\":{},\"ctx_kind\":{},\"ctx_items\":{},\"eco_procs\":{},\"store_installed\":{},\"sec\":{:.1}}}",
            self.tabs.len(),
            self.active,
            serde_string(&t.url),
            serde_string(&t.status),
            serde_string(&t.title),
            self.navs,
            self.blocked,
            self.paints,
            self.ticks,
            t.doc.blocks.len(),
            t.lines.len(),
            self.zoom,
            self.find_active,
            self.find_matches,
            self.menu_open,
            self.last_click.0,
            self.last_click.1,
            self.size.0,
            self.bookmarks.len(),
            self.ext_cache.len(),
            self.blink_on,
            self.caret_pos,
            self.blinks,
            self.vertical,
            t.doc.results.len(),
            0u32,
            self.cache_hits,
            t.images.len(),
            t.last_fetch_ms,
            self.theme.dark,
            self.closed_tabs.len(),
            t.doc.forms.len(),
            store::downloads().len(),
            serde_string(eng),
            self.wv.is_booted(),
            self.wv.active_pro_count(),
            self.wv.loaded_extensions.len(),
            self.wv.suspended_count,
            self.wv.discarded_count,
            self.wv.adblock_count(),
            search_left_x(self.size.0, self.dpi),
            self.profile_open,
            self.google_session_active,
            self.google_session_active,
            serde_string(&self.wv.last_ext_marker),
            self.ram_ws_mb,
            self.ram_priv_mb,
            self.ram_procs,
            self.rt_trims,
            self.cdp_purges,
            self.ext_ui_opened,
            self.import_browsers_count,
            self.dpi,
            self.dpi_aware,
            self.ext_popup_open,
            t.keep_awake,
            self.favicons.len(),
            serde_string(self.last_ctx_kind),
            self.last_ctx_items,
            self.eco_procs,
            self.store_installed,
            self.started.elapsed().as_secs_f64(),
        );
        let _ = std::fs::write(path, json);
    }
}

fn serde_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
