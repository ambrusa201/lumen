//! Full WebView2 (Pro) engine — initialized lazily on demand via MoE routing.
//! Modules:
//! - `mod.rs`: WebView2 environment, tab lifecycle, sleeping/discarded tabs, CDP memory purge
//! - `ext_sync.rs`: Safe extension staging and WebView2 profile synchronization
//! - `ext_ui.rs`: Extension popup/options window lifecycle + dynamic auto-resizing

mod ext_sync;
mod ext_ui;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc::{Receiver, Sender, channel}};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_REASON, COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, CreateCoreWebView2EnvironmentWithOptions,
    ICoreWebView2, ICoreWebView2_2, ICoreWebView2_3, ICoreWebView2_4, ICoreWebView2_8,
    ICoreWebView2_19, ICoreWebView2Controller, ICoreWebView2Environment,
    ICoreWebView2EnvironmentOptions, ICoreWebView2ProcessFailedEventArgs2,
};
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DocumentTitleChangedEventHandler,
    DownloadStartingEventHandler, ExecuteScriptCompletedHandler, GetCookiesCompletedHandler,
    IsDocumentPlayingAudioChangedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, ProcessFailedEventHandler,
    SourceChangedEventHandler, TrySuspendCompletedHandler, WebMessageReceivedEventHandler,
    WebResourceRequestedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows_core::{HSTRING, Interface, PCWSTR, PWSTR, w};
use windows_sys::Win32::Foundation::HWND as SYS_HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState;

use crate::adblock;
use crate::extstore;
use crate::json::json_escape_str;
use crate::memopt;

pub fn init_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

#[derive(Debug)]
pub enum WvEvent {
    EnvReady(Result<ICoreWebView2Environment, String>),
    ControllerReady {
        tab_id: u64,
        url: String,
        result: Result<ICoreWebView2Controller, String>,
    },
    UrlChanged {
        tab_id: u64,
        url: String,
    },
    TitleChanged {
        tab_id: u64,
        title: String,
    },
    Loading {
        tab_id: u64,
        loading: bool,
    },
    NewTab(String),
    AudioChanged {
        tab_id: u64,
        playing: bool,
    },
    Suspended {
        tab_id: u64,
        ok: bool,
    },
    ExtensionLoaded {
        name: String,
        id: String,
        dir: String,
    },
    ExtensionError(String),
    ExtUiControllerReady {
        result: Result<ICoreWebView2Controller, String>,
        url: String,
        title: String,
    },
    ExtUiResize {
        w: i32,
        h: i32,
    },
    ExtReloadActive,
    InstallStoreUrl(String),
    GoogleSessionChecked(bool),
    ScriptResult {
        tag: String,
        json: String,
    },
    AccelKey {
        vk: u32,
        ctrl: bool,
        shift: bool,
        alt: bool,
    },
    ProcessFailed {
        tab_id: u64,
        out_of_memory: bool,
        browser_exited: bool,
    },
}

pub(super) fn check_google_cookies_on(webview: &ICoreWebView2, tx: &Sender<WvEvent>) {
    unsafe {
        let Ok(wv2) = webview.cast::<ICoreWebView2_2>() else {
            return;
        };
        let Ok(cm) = wv2.CookieManager() else {
            return;
        };
        let tx_c = tx.clone();
        let h = GetCookiesCompletedHandler::create(Box::new(move |hr, list| {
            let mut found = false;
            if hr.is_ok() {
                if let Some(list) = list {
                    let mut cnt = 0u32;
                    if list.Count(&mut cnt).is_ok() {
                        for i in 0..cnt {
                            if let Ok(c) = list.GetValueAtIndex(i) {
                                let mut np = PWSTR::null();
                                if c.Name(&mut np).is_ok() {
                                    let cname = take_pwstr(np);
                                    if matches!(
                                        cname.as_str(),
                                        "SID"
                                            | "HSID"
                                            | "SSID"
                                            | "SAPISID"
                                            | "__Secure-1PSID"
                                            | "__Secure-3PSID"
                                    ) {
                                        found = true;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let _ = tx_c.send(WvEvent::GoogleSessionChecked(found));
            Ok(())
        }));
        let _ = cm.GetCookies(w!("https://accounts.google.com"), &h);
    }
}

pub(super) struct WvTab {
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
    visible: bool,
    suspended: bool,
    playing_audio: bool,
    keep_awake: bool,
    muted: bool,
    hidden_since: Option<Instant>,
}

pub struct WebViewManager {
    pub(super) parent: HWND,
    pub(super) tx: Sender<WvEvent>,
    pub(super) staged_tx: Sender<Vec<(String, String)>>,
    pub(super) staged_rx: Receiver<Vec<(String, String)>>,
    pub(super) env: Option<ICoreWebView2Environment>,
    env_creating: bool,
    pending: Vec<(u64, String)>,
    pub(super) tabs: HashMap<u64, WvTab>,
    bounds: RECT,
    active_tab: Option<u64>,
    pub(super) extensions_booted: bool,
    pub loaded_extensions: Vec<(String, String)>,
    pub ext_dir_ids: HashMap<String, String>,
    pub(super) ext_ui_hwnd: SYS_HWND,
    pub(super) ext_ui_ctrl: Option<ICoreWebView2Controller>,
    pub(super) ext_ui_wv: Option<ICoreWebView2>,
    pub(super) pending_ext_ui: Option<(String, bool, (i32, i32), i32)>,
    pub(super) last_active_tab_info: (String, String),
    pub(super) ext_ui_anchor: (i32, i32),
    pub(super) ext_ui_dpi: i32,
    pub(super) ext_ui_is_options: Arc<AtomicBool>,
    google_email_hint: Arc<Mutex<String>>,
    pub dark_ui: bool,
    pub adblock_enabled: Arc<AtomicBool>,
    pub adblock_hits: Arc<AtomicU64>,
    pub realtime_compress: bool,
    pub suspended_count: u64,
    pub discarded_count: u64,
    pub last_ext_marker: String,
}

impl WebViewManager {
    pub fn new(
        parent_raw: *mut std::ffi::c_void,
        tx: Sender<WvEvent>,
        adblock_on: bool,
        realtime_compress: bool,
    ) -> Self {
        let (staged_tx, staged_rx) = channel();
        Self {
            parent: HWND(parent_raw),
            tx,
            staged_tx,
            staged_rx,
            env: None,
            env_creating: false,
            pending: Vec::new(),
            tabs: HashMap::new(),
            bounds: RECT {
                left: 0,
                top: 98,
                right: 1280,
                bottom: 800,
            },
            active_tab: None,
            extensions_booted: false,
            loaded_extensions: Vec::new(),
            ext_dir_ids: HashMap::new(),
            ext_ui_hwnd: std::ptr::null_mut(),
            ext_ui_ctrl: None,
            ext_ui_wv: None,
            pending_ext_ui: None,
            last_active_tab_info: (String::new(), String::new()),
            ext_ui_anchor: (0, 0),
            ext_ui_dpi: 96,
            ext_ui_is_options: Arc::new(AtomicBool::new(false)),
            google_email_hint: Arc::new(Mutex::new(String::new())),
            dark_ui: true,
            adblock_enabled: Arc::new(AtomicBool::new(adblock_on)),
            adblock_hits: Arc::new(AtomicU64::new(0)),
            realtime_compress,
            suspended_count: 0,
            discarded_count: 0,
            last_ext_marker: String::new(),
        }
    }

    pub fn set_google_email_hint(&self, email: &str) {
        if let Ok(mut g) = self.google_email_hint.lock() {
            if email.contains('@') {
                *g = email.trim().to_string();
            } else {
                g.clear();
            }
        }
    }

    pub fn check_google_session(&self) {
        if let Some(t) = self.tabs.values().next() {
            check_google_cookies_on(&t.webview, &self.tx);
        }
    }

    pub fn is_booted(&self) -> bool {
        self.env.is_some() || self.env_creating
    }

    pub fn active_pro_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn set_adblock(&self, on: bool) {
        self.adblock_enabled.store(on, Ordering::Relaxed);
    }

    pub fn set_realtime_compress(&mut self, on: bool) {
        self.realtime_compress = on;
        if on {
            self.apply_realtime_compression(false);
        } else if let Some(aid) = self.active_tab {
            if let Some(t) = self.tabs.get(&aid) {
                unsafe {
                    if let Ok(wv19) = t.webview.cast::<ICoreWebView2_19>() {
                        let _ = wv19.SetMemoryUsageTargetLevel(
                            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
                        );
                    }
                }
            }
        }
    }

    pub fn reset_after_browser_crash(&mut self) {
        for (_, t) in self.tabs.drain() {
            unsafe {
                let _ = t.controller.Close();
            }
        }
        self.pending.clear();
        self.env = None;
        self.env_creating = false;
        self.active_tab = None;
        self.extensions_booted = false;
    }

    pub fn adblock_count(&self) -> u64 {
        self.adblock_hits.load(Ordering::Relaxed)
    }

    /// Creates the WebView2 environment on the first Pro tab (lazy boot + adaptive OOM-safe flags).
    pub(super) fn ensure_env(&mut self) {
        if self.env.is_some() || self.env_creating {
            return;
        }
        self.env_creating = true;

        let profile_dir = crate::json::app_dir().join("wv2_profile");
        let _ = std::fs::create_dir_all(&profile_dir);
        let user_data = HSTRING::from(profile_dir.to_string_lossy().as_ref());

        // Adaptive RAM budget: prevents tight V8 heap caps from causing Out-of-Memory aborts
        let sys_mem = memopt::system_memory_info();
        let v8_heap_mb = memopt::recommended_v8_heap_mb(sys_mem.total_phys_mb);
        let renderer_limit = memopt::recommended_renderer_limit(sys_mem.total_phys_mb);
        let args = format!(
            "--renderer-process-limit={renderer_limit} \
            --process-per-site \
            --disable-site-isolation-trials \
            --js-flags=\"--optimize-for-size --max-old-space-size={v8_heap_mb} --memory-reducer\" \
            --force-gpu-mem-discardable-limit-mb=64 \
            --max-decoded-image-size-mb=24 \
            --num-raster-threads=1 \
            --blink-settings=primaryFontCacheSize=262144,inactiveFontCacheSize=131072 \
            --disk-cache-size=8388608 \
            --media-cache-size=8388608 \
            --disable-gpu-shader-disk-cache \
            --disable-gpu-memory-buffer-video-frames \
            --enable-features=UseEcoQoSForBackgroundProcess,QuickIntensiveWakeUpThrottlingAfterLoading,PartitionAllocMemoryReclaimer,PartitionAllocSortActiveSlotSpans,PartitionAllocSortSmallerSlotSpanFreeLists \
            --disable-features=IsolateOrigins,site-per-process,StrictOriginIsolation,BackForwardCache,SpareRendererForSitePerProcess,Translate,AutofillServerCommunication,OptimizationHints,MediaRouter,CalculateNativeWinOcclusion,msEdgeSidebarV2,EdgeCollections,msImplicitSignIn,PreloadMediaEngagementData,PaintHolding \
            --disable-domain-reliability \
            --disable-breakpad \
            --disable-crash-reporter \
            --disable-sync \
            --no-first-run"
        );

        let opts = CoreWebView2EnvironmentOptions::default();
        unsafe {
            opts.set_additional_browser_arguments(args);
            opts.set_language("en-US".to_string());
            opts.set_enable_tracking_prevention(true);
            opts.set_are_browser_extensions_enabled(true);
        }
        let env_opts: ICoreWebView2EnvironmentOptions = opts.into();

        let tx = self.tx.clone();
        let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |hr, env| {
                let res = if hr.is_ok() {
                    env.ok_or_else(|| "Empty WebView2 environment".to_string())
                } else {
                    Err(format!("WebView2 startup error: {hr:?}"))
                };
                let _ = tx.send(WvEvent::EnvReady(res));
                Ok(())
            },
        ));

        let hr = unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(user_data.as_ptr()),
                &env_opts,
                &handler,
            )
        };
        if let Err(e) = hr {
            self.env_creating = false;
            let _ = self
                .tx
                .send(WvEvent::EnvReady(Err(format!("WebView2 startup failed: {e}"))));
        }
    }

    pub fn open_or_navigate(&mut self, tab_id: u64, url: &str, bounds: RECT) {
        self.bounds = bounds;
        self.active_tab = Some(tab_id);
        if self.tabs.contains_key(&tab_id) {
            self.wake_tab_internal(tab_id);
            if let Some(t) = self.tabs.get(&tab_id) {
                let u = HSTRING::from(url);
                unsafe {
                    let _ = t.webview.Navigate(PCWSTR(u.as_ptr()));
                }
            }
            self.sync_visibility(Some(tab_id));
            return;
        }
        if let Some(p) = self.pending.iter_mut().find(|(id, _)| *id == tab_id) {
            p.1 = url.to_string();
            return;
        }
        if let Some(env) = self.env.clone() {
            self.spawn_controller(&env, tab_id, url.to_string());
        } else {
            self.pending.push((tab_id, url.to_string()));
            self.ensure_env();
        }
    }

    fn spawn_controller(&self, env: &ICoreWebView2Environment, tab_id: u64, url: String) {
        let tx = self.tx.clone();
        let parent = self.parent;
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |hr, ctrl| {
                let res = if hr.is_ok() {
                    ctrl.ok_or_else(|| "Empty WebView2 controller".to_string())
                } else {
                    Err(format!("Controller error: {hr:?}"))
                };
                let _ = tx.send(WvEvent::ControllerReady {
                    tab_id,
                    url: url.clone(),
                    result: res,
                });
                Ok(())
            },
        ));
        unsafe {
            let _ = env.CreateCoreWebView2Controller(parent, &handler);
        }
    }

    pub fn on_env_ready(&mut self, res: Result<ICoreWebView2Environment, String>) -> Option<String> {
        self.env_creating = false;
        match res {
            Ok(env) => {
                self.env = Some(env.clone());
                let queued = std::mem::take(&mut self.pending);
                let has_queued = !queued.is_empty();
                for (tid, url) in queued {
                    self.spawn_controller(&env, tid, url);
                }
                if !has_queued {
                    if let Some((dir, opts, anchor, dpi)) = self.pending_ext_ui.clone() {
                        let (tu, tt) = self.last_active_tab_info.clone();
                        let _ = self.open_extension_ui(&dir, opts, anchor, dpi, (&tu, &tt));
                    }
                }
                None
            }
            Err(e) => {
                self.pending.clear();
                self.pending_ext_ui = None;
                Some(e)
            }
        }
    }

    pub fn on_controller_ready(
        &mut self,
        tab_id: u64,
        url: String,
        res: Result<ICoreWebView2Controller, String>,
    ) -> Option<String> {
        let ctrl = match res {
            Ok(c) => c,
            Err(e) => return Some(e),
        };
        let webview = match unsafe { ctrl.CoreWebView2() } {
            Ok(w) => w,
            Err(e) => return Some(format!("CoreWebView2 error: {e}")),
        };

        unsafe {
            let _ = ctrl.SetBounds(self.bounds);
            let vis = self.active_tab == Some(tab_id);
            let _ = ctrl.SetIsVisible(vis);

            if let Ok(settings) = webview.Settings() {
                let _ = settings.SetAreDevToolsEnabled(true);
                let _ = settings.SetAreDefaultContextMenusEnabled(true);
                let _ = settings.SetIsStatusBarEnabled(true);
                let _ = settings.SetIsZoomControlEnabled(true);
            }

            // 1) SourceChanged
            let tx1 = self.tx.clone();
            let mut tok = 0i64;
            let _ = webview.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |wv, _| {
                    if let Some(wv) = wv {
                        let mut p = PWSTR::null();
                        if wv.Source(&mut p).is_ok() {
                            let s = take_pwstr(p);
                            let _ = tx1.send(WvEvent::UrlChanged { tab_id, url: s });
                        }
                    }
                    Ok(())
                })),
                &mut tok,
            );

            // 2) DocumentTitleChanged
            let tx2 = self.tx.clone();
            let _ = webview.add_DocumentTitleChanged(
                &DocumentTitleChangedEventHandler::create(Box::new(move |wv, _| {
                    if let Some(wv) = wv {
                        let mut p = PWSTR::null();
                        if wv.DocumentTitle(&mut p).is_ok() {
                            let s = take_pwstr(p);
                            let _ = tx2.send(WvEvent::TitleChanged { tab_id, title: s });
                        }
                    }
                    Ok(())
                })),
                &mut tok,
            );

            // 3) NavigationStarting / Completed
            let tx3 = self.tx.clone();
            let _ = webview.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, _| {
                    let _ = tx3.send(WvEvent::Loading {
                        tab_id,
                        loading: true,
                    });
                    Ok(())
                })),
                &mut tok,
            );
            let tx4 = self.tx.clone();
            let hint_nav = self.google_email_hint.clone();
            let _ = webview.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |wv, _| {
                    let _ = tx4.send(WvEvent::Loading {
                        tab_id,
                        loading: false,
                    });
                    if let Some(wv) = wv {
                        let mut sp = PWSTR::null();
                        let src = if wv.Source(&mut sp).is_ok() {
                            take_pwstr(sp)
                        } else {
                            String::new()
                        };
                        let js = w!("(function(){try{if(!document.getElementById('__lumen_mem_diet')){var s=document.createElement('style');s.id='__lumen_mem_diet';s.textContent='ytd-rich-item-renderer,ytd-compact-video-renderer,ytd-comment-thread-renderer,ytd-video-renderer,[data-a-target=\"card-container\"]{content-visibility:auto;contain-intrinsic-size:auto 240px;}';(document.head||document.documentElement).appendChild(s);}document.querySelectorAll('img').forEach(function(i){if(!i.loading)i.loading='lazy';if(!i.decoding)i.decoding='async';});document.querySelectorAll('video').forEach(function(v){if(v.paused&&v.muted)v.preload='none';});}catch(e){}})();");
                        let h = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
                        let _ = wv.ExecuteScript(js, &h);

                        if src.starts_with("https://accounts.google.com/") {
                            let hint = hint_nav.lock().ok().map(|g| g.clone()).unwrap_or_default();
                            if hint.contains('@') {
                                let esc = json_escape_str(&hint);
                                let fill = format!(
                                    "(function(){{try{{var e={esc};var i=document.querySelector('input[type=\"email\"],#identifierId');if(i&&!i.value){{i.focus();i.value=e;i.dispatchEvent(new Event('input',{{bubbles:true}}));i.dispatchEvent(new Event('change',{{bubbles:true}}));}}}}catch(x){{}}}})();"
                                );
                                let fh = HSTRING::from(fill);
                                let cb = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
                                let _ = wv.ExecuteScript(PCWSTR(fh.as_ptr()), &cb);
                            }
                        }

                        if src.contains("chromewebstore.google.com")
                            || src.contains("chrome.google.com/webstore")
                            || src.contains("addons.mozilla.org")
                        {
                            let store_js = w!("(function(){if(window.__lumenStoreHook)return;window.__lumenStoreHook=1;document.addEventListener('click',function(ev){try{var el=ev.target&&ev.target.closest?ev.target.closest('button,a'):null;if(!el)return;var href=el.getAttribute('href')||'';var txt=(el.innerText||'').toLowerCase();var isXpi=/\\.xpi(\\?|$)/i.test(href);var isDetail=/\\/detail\\/|\\/addon\\//.test(location.pathname);var isAdd=txt.indexOf('add to')>=0||txt.indexOf('install')>=0;if(isXpi||(isDetail&&isAdd)){ev.preventDefault();ev.stopPropagation();if(window.chrome&&window.chrome.webview)window.chrome.webview.postMessage('lumen_install_ext:'+(isXpi?el.href:location.href));}}catch(e){}},true);})();");
                            let cb = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
                            let _ = wv.ExecuteScript(store_js, &cb);
                        }

                        if src.contains("google.com") || src.contains("youtube.com") {
                            check_google_cookies_on(&wv, &tx4);
                        }
                    }
                    Ok(())
                })),
                &mut tok,
            );

            // Intercept Chrome/Firefox .crx/.xpi downloads
            if let Ok(wv4) = webview.cast::<ICoreWebView2_4>() {
                let tx_dl = self.tx.clone();
                let _ = wv4.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(move |wv, args| {
                        if let Some(args) = args {
                            let dl_uri = args
                                .DownloadOperation()
                                .ok()
                                .and_then(|op| {
                                    let mut p = PWSTR::null();
                                    op.Uri(&mut p).ok().map(|_| take_pwstr(p))
                                })
                                .unwrap_or_default();
                            let page_uri = wv
                                .and_then(|w| {
                                    let mut p = PWSTR::null();
                                    w.Source(&mut p).ok().map(|_| take_pwstr(p))
                                })
                                .unwrap_or_default();
                            let low = dl_uri.to_ascii_lowercase();
                            let is_ext_dl = low.contains(".crx")
                                || low.contains(".xpi")
                                || low.contains("clients2.google.com")
                                || low.contains("clients2.googleusercontent.com")
                                || low.contains("extensionwebstorebase")
                                || low.contains("addons.mozilla.org/firefox/downloads");
                            if is_ext_dl {
                                let _ = args.SetCancel(true);
                                let _ = args.SetHandled(true);
                                let target = if extstore::detect_store_target(&page_uri).is_some() {
                                    page_uri
                                } else {
                                    dl_uri
                                };
                                let _ = tx_dl.send(WvEvent::InstallStoreUrl(target));
                            }
                        }
                        Ok(())
                    })),
                    &mut tok,
                );
            }

            let tx_msg = self.tx.clone();
            let _ = webview.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut p = PWSTR::null();
                        if args.TryGetWebMessageAsString(&mut p).is_ok() {
                            let msg = take_pwstr(p);
                            if let Some(url) = msg.strip_prefix("lumen_install_ext:") {
                                let _ = tx_msg.send(WvEvent::InstallStoreUrl(url.to_string()));
                            }
                        }
                    }
                    Ok(())
                })),
                &mut tok,
            );

            // 4) NewWindowRequested
            let tx5 = self.tx.clone();
            let _ = webview.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut p = PWSTR::null();
                        if args.Uri(&mut p).is_ok() {
                            let u = take_pwstr(p);
                            let _ = args.SetHandled(true);
                            if u.starts_with("http://") || u.starts_with("https://") {
                                let _ = tx5.send(WvEvent::NewTab(u));
                            }
                        }
                    }
                    Ok(())
                })),
                &mut tok,
            );

            // 5) Audio playback tracking
            if let Ok(wv8) = webview.cast::<ICoreWebView2_8>() {
                let tx6 = self.tx.clone();
                let _ = wv8.add_IsDocumentPlayingAudioChanged(
                    &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |wv, _| {
                        if let Some(wv) = wv {
                            if let Ok(w8) = wv.cast::<ICoreWebView2_8>() {
                                let mut playing = windows_core::BOOL(0);
                                if w8.IsDocumentPlayingAudio(&mut playing).is_ok() {
                                    let _ = tx6.send(WvEvent::AudioChanged {
                                        tab_id,
                                        playing: playing.as_bool(),
                                    });
                                }
                            }
                        }
                        Ok(())
                    })),
                    &mut tok,
                );
            }

            // 6) Accelerator key forwarding
            let tx_acc = self.tx.clone();
            let _ = ctrl.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut kind = Default::default();
                        if args.KeyEventKind(&mut kind).is_ok()
                            && (kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                                || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN)
                        {
                            let mut vk = 0u32;
                            if args.VirtualKey(&mut vk).is_ok() {
                                let ctrl_down = (GetKeyState(0x11) as u16 & 0x8000) != 0;
                                let shift_down = (GetKeyState(0x10) as u16 & 0x8000) != 0;
                                let alt_down = (GetKeyState(0x12) as u16 & 0x8000) != 0;
                                let forward = matches!(vk, 0x74 | 0x75 | 0x7B)
                                    || (ctrl_down
                                        && matches!(
                                            vk,
                                            0x54 | 0x57 | 0x4B | 0x4C | 0x52 | 0x48 | 0x42 | 0x4A
                                                | 0x09 | 0x45 | 0x49 | 0xBB | 0x6B | 0xBD | 0x6D
                                                | 0x30 | 0x60 | 0x31..=0x39
                                        ))
                                    || (alt_down && matches!(vk, 0x25 | 0x27 | 0x44));
                                if forward {
                                    let _ = args.SetHandled(true);
                                    let _ = tx_acc.send(WvEvent::AccelKey {
                                        vk,
                                        ctrl: ctrl_down,
                                        shift: shift_down,
                                        alt: alt_down,
                                    });
                                }
                            }
                        }
                    }
                    Ok(())
                })),
                &mut tok,
            );

            // 7) Network ad & tracker blocker
            if let Some(env_clone) = self.env.clone() {
                let _ = webview.AddWebResourceRequestedFilter(
                    w!("*"),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                );
                let flag = self.adblock_enabled.clone();
                let counter = self.adblock_hits.clone();
                let _ = webview.add_WebResourceRequested(
                    &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                        if !flag.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        if let Some(args) = args {
                            if let Ok(req) = args.Request() {
                                let mut p = PWSTR::null();
                                if req.Uri(&mut p).is_ok() {
                                    let uri = take_pwstr(p);
                                    if adblock::should_block_resource(&uri) {
                                        if let Ok(resp) = env_clone.CreateWebResourceResponse(
                                            None,
                                            204,
                                            w!("No Content"),
                                            w!(""),
                                        ) {
                                            let _ = args.SetResponse(&resp);
                                            counter.fetch_add(1, Ordering::Relaxed);
                                        }
                                    }
                                }
                            }
                        }
                        Ok(())
                    })),
                    &mut tok,
                );
            }

            let vis_init = self.active_tab == Some(tab_id);
            if self.realtime_compress && !vis_init {
                if let Ok(wv19) = webview.cast::<ICoreWebView2_19>() {
                    let _ = wv19
                        .SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
                }
            }

            // 7b) Renderer / Browser ProcessFailed (OOM fault tolerance)
            let tx_pf = self.tx.clone();
            let _ = webview.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    let mut out_of_memory = false;
                    let mut browser_exited = false;
                    if let Some(args) = args {
                        if args.ProcessFailedKind(&mut kind).is_ok() {
                            browser_exited =
                                kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED;
                        }
                        if let Ok(a2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                            let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                            if a2.Reason(&mut reason).is_ok() {
                                out_of_memory =
                                    reason == COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY;
                            }
                        }
                    }
                    let _ = tx_pf.send(WvEvent::ProcessFailed {
                        tab_id,
                        out_of_memory,
                        browser_exited,
                    });
                    Ok(())
                })),
                &mut tok,
            );

            // 8) Synchronize extensions before initial navigation
            if !self.extensions_booted {
                self.extensions_booted = true;
                self.boot_profile_extensions(&webview, Some(url.clone()));
            } else {
                let u = HSTRING::from(url.as_str());
                let _ = webview.Navigate(PCWSTR(u.as_ptr()));
            }
        }

        let vis = self.active_tab == Some(tab_id);
        check_google_cookies_on(&webview, &self.tx);
        self.tabs.insert(
            tab_id,
            WvTab {
                controller: ctrl,
                webview,
                visible: vis,
                suspended: false,
                playing_audio: false,
                keep_awake: false,
                muted: false,
                hidden_since: if vis { None } else { Some(Instant::now()) },
            },
        );
        self.sync_visibility(self.active_tab);
        None
    }

    pub fn set_bounds(&mut self, bounds: RECT) {
        self.bounds = bounds;
        for t in self.tabs.values() {
            unsafe {
                let _ = t.controller.SetBounds(bounds);
            }
        }
    }

    pub fn sync_visibility(&mut self, active_pro_tab: Option<u64>) {
        self.active_tab = active_pro_tab;
        if let Some(aid) = active_pro_tab {
            self.wake_tab_internal(aid);
        }
        let target_active = COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL;
        let ids: Vec<u64> = self.tabs.keys().copied().collect();
        for id in ids {
            let want_vis = active_pro_tab == Some(id);
            if let Some(t) = self.tabs.get_mut(&id) {
                if t.visible != want_vis {
                    t.visible = want_vis;
                    unsafe {
                        let _ = t.controller.SetIsVisible(want_vis);
                    }
                    if want_vis {
                        t.hidden_since = None;
                        unsafe {
                            let _ = t.controller.SetBounds(self.bounds);
                            if let Ok(wv19) = t.webview.cast::<ICoreWebView2_19>() {
                                let _ = wv19.SetMemoryUsageTargetLevel(target_active);
                            }
                        }
                    } else {
                        t.hidden_since = Some(Instant::now());
                        unsafe {
                            if let Ok(wv19) = t.webview.cast::<ICoreWebView2_19>() {
                                let _ = wv19.SetMemoryUsageTargetLevel(
                                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn set_overlay_hidden(&mut self, hide: bool) {
        if let Some(aid) = self.active_tab {
            if let Some(t) = self.tabs.get(&aid) {
                if t.visible {
                    unsafe {
                        let _ = t.controller.SetIsVisible(!hide);
                    }
                }
            }
        }
    }

    fn wake_tab_internal(&mut self, tab_id: u64) {
        let target = COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL;
        if let Some(t) = self.tabs.get_mut(&tab_id) {
            if t.suspended {
                unsafe {
                    if let Ok(wv3) = t.webview.cast::<ICoreWebView2_3>() {
                        let _ = wv3.Resume();
                    }
                }
                t.suspended = false;
            }
            unsafe {
                if let Ok(wv19) = t.webview.cast::<ICoreWebView2_19>() {
                    let _ = wv19.SetMemoryUsageTargetLevel(target);
                }
            }
        }
    }

    pub fn set_keep_awake(&mut self, tab_id: u64, on: bool) {
        if on {
            self.wake_tab_internal(tab_id);
        }
        if let Some(t) = self.tabs.get_mut(&tab_id) {
            t.keep_awake = on;
            unsafe {
                if let Ok(wv19) = t.webview.cast::<ICoreWebView2_19>() {
                    let lvl = if on || !self.realtime_compress {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                    } else {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                    };
                    let _ = wv19.SetMemoryUsageTargetLevel(lvl);
                }
            }
        }
    }

    pub fn has_any_keep_awake(&self) -> bool {
        self.tabs.values().any(|t| t.keep_awake || t.playing_audio)
    }

    pub fn is_keep_awake(&self, tab_id: u64) -> bool {
        self.tabs.get(&tab_id).is_some_and(|t| t.keep_awake)
    }

    pub fn toggle_mute(&mut self, tab_id: u64) -> Option<bool> {
        let t = self.tabs.get_mut(&tab_id)?;
        let next = !t.muted;
        unsafe {
            if let Ok(wv8) = t.webview.cast::<ICoreWebView2_8>() {
                let _ = wv8.SetIsMuted(next);
            }
        }
        t.muted = next;
        Some(next)
    }

    pub fn is_muted(&self, tab_id: u64) -> bool {
        self.tabs.get(&tab_id).is_some_and(|t| t.muted)
    }

    pub fn cdp_purge_memory(&self, critical: bool, include_active: bool) -> usize {
        let mut purged = 0usize;
        let level = if critical {
            w!("{\"level\":\"critical\"}")
        } else {
            w!("{\"level\":\"moderate\"}")
        };
        for (id, t) in &self.tabs {
            if t.keep_awake || t.suspended || (!include_active && self.active_tab == Some(*id)) {
                continue;
            }
            unsafe {
                let h1 = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = t.webview.CallDevToolsProtocolMethod(
                    w!("Memory.simulatePressureNotification"),
                    level,
                    &h1,
                );
                let h2 = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = t.webview.CallDevToolsProtocolMethod(
                    w!("HeapProfiler.collectGarbage"),
                    w!("{}"),
                    &h2,
                );
            }
            purged += 1;
        }
        purged
    }

    pub fn apply_realtime_compression(&self, relief_mode: bool) -> (usize, usize) {
        for (id, t) in &self.tabs {
            unsafe {
                if let Ok(wv19) = t.webview.cast::<ICoreWebView2_19>() {
                    let keep_normal = t.keep_awake
                        || t.playing_audio
                        || self.active_tab == Some(*id)
                        || !self.realtime_compress;
                    let lvl = if keep_normal {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                    } else {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                    };
                    let _ = wv19.SetMemoryUsageTargetLevel(lvl);
                }
            }
        }
        memopt::adaptive_compress_tree(self.has_any_keep_awake() || relief_mode)
    }

    pub fn suspend_background_tabs(&mut self, force_now: bool) -> usize {
        let mut requested = 0usize;
        let ids: Vec<u64> = self.tabs.keys().copied().collect();
        for id in ids {
            let should = self.tabs.get(&id).is_some_and(|t| {
                !t.visible
                    && !t.suspended
                    && !t.playing_audio
                    && !t.keep_awake
                    && (force_now
                        || t.hidden_since
                            .is_some_and(|s| s.elapsed() >= Duration::from_secs(15)))
            });
            if should {
                if let Some(t) = self.tabs.get(&id) {
                    unsafe {
                        let hc = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                            |_, _| Ok(()),
                        ));
                        let _ = t.webview.CallDevToolsProtocolMethod(
                            w!("Memory.simulatePressureNotification"),
                            w!("{\"level\":\"critical\"}"),
                            &hc,
                        );
                        if let Ok(wv19) = t.webview.cast::<ICoreWebView2_19>() {
                            let _ = wv19.SetMemoryUsageTargetLevel(
                                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
                            );
                        }
                        if let Ok(wv3) = t.webview.cast::<ICoreWebView2_3>() {
                            let tx = self.tx.clone();
                            let h = TrySuspendCompletedHandler::create(Box::new(move |hr, ok| {
                                let _ = tx.send(WvEvent::Suspended {
                                    tab_id: id,
                                    ok: hr.is_ok() && ok,
                                });
                                Ok(())
                            }));
                            if wv3.TrySuspend(&h).is_ok() {
                                requested += 1;
                            }
                        }
                    }
                }
            }
        }
        if force_now || requested > 0 {
            let _ = memopt::adaptive_compress_tree(self.has_any_keep_awake());
        }
        requested
    }

    pub fn discard_idle_tabs(&mut self) -> Vec<u64> {
        let to_discard: Vec<u64> = self
            .tabs
            .iter()
            .filter(|(_, t)| {
                !t.visible
                    && !t.playing_audio
                    && !t.keep_awake
                    && t.hidden_since
                        .is_some_and(|s| s.elapsed() >= Duration::from_secs(90))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &to_discard {
            if let Some(t) = self.tabs.remove(id) {
                unsafe {
                    let _ = t.controller.Close();
                }
                self.discarded_count += 1;
            }
        }
        if !to_discard.is_empty() {
            let _ = memopt::adaptive_compress_tree(self.has_any_keep_awake());
        }
        to_discard
    }

    pub fn on_suspended(&mut self, tab_id: u64, ok: bool) {
        if ok {
            if let Some(t) = self.tabs.get_mut(&tab_id) {
                t.suspended = true;
            }
            self.suspended_count += 1;
            memopt::trim_process_tree();
        }
    }

    pub fn on_audio_changed(&mut self, tab_id: u64, playing: bool) {
        if let Some(t) = self.tabs.get_mut(&tab_id) {
            t.playing_audio = playing;
        }
    }

    pub fn close_tab(&mut self, tab_id: u64) {
        self.pending.retain(|(id, _)| *id != tab_id);
        if let Some(t) = self.tabs.remove(&tab_id) {
            unsafe {
                let _ = t.controller.Close();
            }
        }
        if self.active_tab == Some(tab_id) {
            self.active_tab = None;
        }
        if self.tabs.is_empty() && self.is_booted() {
            memopt::trim_process_tree();
        }
    }

    pub fn go_back(&self, tab_id: u64) -> bool {
        if let Some(t) = self.tabs.get(&tab_id) {
            unsafe {
                let mut can = windows_core::BOOL(0);
                if t.webview.CanGoBack(&mut can).is_ok() && can.as_bool() {
                    let _ = t.webview.GoBack();
                    return true;
                }
            }
        }
        false
    }

    pub fn go_forward(&self, tab_id: u64) -> bool {
        if let Some(t) = self.tabs.get(&tab_id) {
            unsafe {
                let mut can = windows_core::BOOL(0);
                if t.webview.CanGoForward(&mut can).is_ok() && can.as_bool() {
                    let _ = t.webview.GoForward();
                    return true;
                }
            }
        }
        false
    }

    pub fn reload(&self, tab_id: u64) {
        if let Some(t) = self.tabs.get(&tab_id) {
            unsafe {
                let _ = t.webview.Reload();
            }
        }
    }

    pub fn set_zoom(&self, tab_id: u64, zoom_pct: i32) {
        if let Some(t) = self.tabs.get(&tab_id) {
            unsafe {
                let _ = t.controller.SetZoomFactor((zoom_pct as f64) / 100.0);
            }
        }
    }

    pub fn open_devtools(&self, tab_id: u64) -> bool {
        if let Some(t) = self.tabs.get(&tab_id) {
            unsafe {
                return t.webview.OpenDevToolsWindow().is_ok();
            }
        }
        false
    }

    pub fn execute_script(&self, tab_id: u64, tag: &str, js: &str) {
        if let Some(t) = self.tabs.get(&tab_id) {
            let tx = self.tx.clone();
            let tag_s = tag.to_string();
            let code = HSTRING::from(js);
            unsafe {
                let h = ExecuteScriptCompletedHandler::create(Box::new(move |hr, res| {
                    if hr.is_ok() {
                        let _ = tx.send(WvEvent::ScriptResult {
                            tag: tag_s.clone(),
                            json: res,
                        });
                    }
                    Ok(())
                }));
                let _ = t.webview.ExecuteScript(PCWSTR(code.as_ptr()), &h);
            }
        }
    }
}
