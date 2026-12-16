//! Extension synchronization with the WebView2 profile via `wv2_staged`.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2_13, ICoreWebView2BrowserExtension, ICoreWebView2Profile7,
};
use webview2_com::{
    BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler,
    ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler,
    take_pwstr,
};
use windows_core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR};

use super::{WebViewManager, WvEvent};
use crate::extbridge;
use crate::extstore;
use crate::json::{Json, app_dir, parse_json};
use crate::store;

impl WebViewManager {
    pub fn record_loaded_extension(&mut self, name: &str, id: &str, dir: &str) {
        if !id.is_empty() {
            let norm_dir = dir.trim().to_ascii_lowercase();
            if !norm_dir.is_empty() {
                self.ext_dir_ids.insert(norm_dir, id.to_string());
            }
            if !self.loaded_extensions.iter().any(|(_, eid)| eid == id) {
                self.loaded_extensions
                    .push((name.to_string(), id.to_string()));
            }
        }
    }

    pub fn take_matching_pending_ext_ui(
        &mut self,
        dir: &str,
    ) -> Option<(String, bool, (i32, i32), i32)> {
        let p_dir = self.pending_ext_ui.as_ref()?.0.to_ascii_lowercase();
        let d_low = dir.trim().to_ascii_lowercase();
        if p_dir == d_low || d_low.is_empty() {
            self.pending_ext_ui.take()
        } else {
            None
        }
    }

    fn desired_extension_dirs() -> Vec<String> {
        let mut dirs = store::wv2_extension_dirs();
        if let Ok(env_dir) = std::env::var("LUMEN_WV2_EXT_DIR") {
            if Path::new(&env_dir).join("manifest.json").exists() && !dirs.contains(&env_dir) {
                dirs.push(env_dir);
            }
        }
        dirs
    }

    /// Returns `(original_dir, staged_dir)` pairs — the staged copy includes
    /// `/lumen_ext_bridge.js` and omits `_metadata`.
    fn desired_extension_pairs() -> Vec<(String, String)> {
        Self::desired_extension_dirs()
            .into_iter()
            .map(|orig| {
                let staged = extbridge::stage_extension(Path::new(&orig))
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| orig.clone());
                (orig, staged)
            })
            .collect()
    }

    fn extension_name_variants(dir: &str) -> Vec<String> {
        let p = Path::new(dir);
        let mut out: Vec<String> = Vec::new();
        let push_norm = |s: &str, v: &mut Vec<String>| {
            let n = s.trim().to_lowercase();
            if !n.is_empty() && !v.contains(&n) {
                v.push(n);
            }
        };
        let resolved = extstore::read_manifest_name(p, "");
        push_norm(&resolved, &mut out);
        if let Ok(raw) = std::fs::read_to_string(p.join("manifest.json")) {
            if let Ok(j) = parse_json(&raw) {
                if let Some(raw_name) = j.get("name").and_then(Json::as_str) {
                    push_norm(raw_name, &mut out);
                    if let Some(inner) = raw_name
                        .strip_prefix("__MSG_")
                        .and_then(|s| s.strip_suffix("__"))
                    {
                        for lang in ["en", "en_US", "en_GB"] {
                            let mp = p.join("_locales").join(lang).join("messages.json");
                            if let Ok(mraw) = std::fs::read_to_string(&mp) {
                                if let Ok(mj) = parse_json(&mraw) {
                                    if let Some(msg) = mj
                                        .get(inner)
                                        .and_then(|v| v.get("message"))
                                        .and_then(Json::as_str)
                                    {
                                        push_norm(msg, &mut out);
                                    }
                                    if let Some(entries) = mj.as_obj() {
                                        for (k, v) in entries {
                                            if k.eq_ignore_ascii_case(inner) {
                                                if let Some(msg) =
                                                    v.get("message").and_then(Json::as_str)
                                                {
                                                    push_norm(msg, &mut out);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(fname) = p.file_name().and_then(|s| s.to_str()) {
            push_norm(fname, &mut out);
        }
        out
    }

    fn navigate_now(wv: &ICoreWebView2, url: &str) {
        let u = HSTRING::from(url);
        unsafe {
            let _ = wv.Navigate(PCWSTR(u.as_ptr()));
        }
    }

    fn add_staged_sequentially(
        prof: ICoreWebView2Profile7,
        to_add: Arc<Vec<(String, String)>>,
        idx: usize,
        tx: std::sync::mpsc::Sender<WvEvent>,
    ) {
        if idx >= to_add.len() {
            return;
        }
        let (orig_dir, staged_dir) = to_add[idx].clone();
        let path_h = HSTRING::from(staged_dir.as_str());
        let prof_next = prof.clone();
        let to_add_next = to_add.clone();
        let tx_next = tx.clone();
        let tx_cb = tx.clone();
        let add_h = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |hr, ext| {
            if hr.is_ok() {
                if let Some(ext) = ext {
                    unsafe {
                        let mut np = PWSTR::null();
                        let mut ip = PWSTR::null();
                        let name = if ext.Name(&mut np).is_ok() {
                            take_pwstr(np)
                        } else {
                            orig_dir.clone()
                        };
                        let id = if ext.Id(&mut ip).is_ok() {
                            take_pwstr(ip)
                        } else {
                            String::new()
                        };
                        let _ = tx_cb.send(WvEvent::ExtensionLoaded {
                            name,
                            id,
                            dir: orig_dir.clone(),
                        });
                    }
                }
            } else {
                let _ = tx_cb.send(WvEvent::ExtensionError(format!(
                    "Extension load error ({orig_dir}): {hr:?}"
                )));
            }
            Self::add_staged_sequentially(prof_next.clone(), to_add_next.clone(), idx + 1, tx_next.clone());
            Ok(())
        }));
        unsafe {
            if prof.AddBrowserExtension(PCWSTR(path_h.as_ptr()), &add_h).is_err() {
                Self::add_staged_sequentially(prof, to_add, idx + 1, tx);
            }
        }
    }

    pub fn apply_staged_extensions(&self, desired_pairs: Vec<(String, String)>) {
        let Some(any_tab) = self.tabs.values().next() else {
            return;
        };
        let webview = &any_tab.webview;
        unsafe {
            let Ok(wv13) = webview.cast::<ICoreWebView2_13>() else {
                let _ = self
                    .tx
                    .send(WvEvent::ExtensionError("Profile API unavailable".into()));
                return;
            };
            let Ok(prof) = wv13.Profile() else {
                let _ = self
                    .tx
                    .send(WvEvent::ExtensionError("WebView2 profile error".into()));
                return;
            };
            let Ok(prof7) = prof.cast::<ICoreWebView2Profile7>() else {
                let _ = self.tx.send(WvEvent::ExtensionError(
                    "Profile7 (extensions API) unavailable".into(),
                ));
                return;
            };

            let desired_variants: Vec<Vec<String>> = desired_pairs
                .iter()
                .map(|(orig, _)| Self::extension_name_variants(orig))
                .collect();
            let force_reload = extbridge::needs_profile_bridge_reload();
            let prof_cb = prof7.clone();
            let tx = self.tx.clone();

            let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(
                move |hr, list| {
                    let mut matched: HashSet<usize> = HashSet::new();
                    let mut to_remove: Vec<ICoreWebView2BrowserExtension> = Vec::new();
                    if hr.is_ok() {
                        if let Some(list) = list {
                            let mut count = 0u32;
                            if list.Count(&mut count).is_ok() {
                                for i in 0..count {
                                    let Ok(ext) = list.GetValueAtIndex(i) else {
                                        continue;
                                    };
                                    let mut np = PWSTR::null();
                                    let mut ip = PWSTR::null();
                                    let name = if ext.Name(&mut np).is_ok() {
                                        take_pwstr(np)
                                    } else {
                                        String::new()
                                    };
                                    let id = if ext.Id(&mut ip).is_ok() {
                                        take_pwstr(ip)
                                    } else {
                                        String::new()
                                    };
                                    if force_reload {
                                        to_remove.push(ext);
                                        continue;
                                    }
                                    let norm = name.trim().to_lowercase();
                                    let found_idx = desired_variants.iter().enumerate().find_map(
                                        |(idx, vars)| {
                                            if !matched.contains(&idx)
                                                && vars.iter().any(|v| v == &norm)
                                            {
                                                Some(idx)
                                            } else {
                                                None
                                            }
                                        },
                                    );
                                    if let Some(idx) = found_idx {
                                        matched.insert(idx);
                                        let mut enabled = BOOL(0);
                                        if ext.IsEnabled(&mut enabled).is_ok() && !enabled.as_bool()
                                        {
                                            let eh = BrowserExtensionEnableCompletedHandler::create(
                                                Box::new(|_| Ok(())),
                                            );
                                            let _ = ext.Enable(true, &eh);
                                        }
                                        let orig_dir = desired_pairs[idx].0.clone();
                                        let _ = tx.send(WvEvent::ExtensionLoaded {
                                            name,
                                            id,
                                            dir: orig_dir,
                                        });
                                    } else {
                                        to_remove.push(ext);
                                    }
                                }
                            }
                        }
                    }

                    let to_add = Arc::new(
                        desired_pairs
                            .iter()
                            .enumerate()
                            .filter(|(idx, _)| !matched.contains(idx))
                            .map(|(_, pair)| pair.clone())
                            .collect::<Vec<(String, String)>>(),
                    );

                    if to_remove.is_empty() {
                        if force_reload {
                            extbridge::mark_profile_bridge_reloaded();
                        }
                        Self::add_staged_sequentially(prof_cb.clone(), to_add, 0, tx.clone());
                        return Ok(());
                    }

                    let rem_pending = Arc::new(AtomicUsize::new(to_remove.len()));
                    for ext in to_remove {
                        let rp = rem_pending.clone();
                        let p_after = prof_cb.clone();
                        let add_after = to_add.clone();
                        let tx_after = tx.clone();
                        let finish_rem = move || {
                            if rp.fetch_sub(1, Ordering::AcqRel) == 1 {
                                if force_reload {
                                    extbridge::mark_profile_bridge_reloaded();
                                }
                                Self::add_staged_sequentially(
                                    p_after.clone(),
                                    add_after.clone(),
                                    0,
                                    tx_after.clone(),
                                );
                            }
                        };
                        let rh = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |_| {
                            finish_rem();
                            Ok(())
                        }));
                        if ext.Remove(&rh).is_err() {
                            if rem_pending.fetch_sub(1, Ordering::AcqRel) == 1 {
                                if force_reload {
                                    extbridge::mark_profile_bridge_reloaded();
                                }
                                Self::add_staged_sequentially(
                                    prof_cb.clone(),
                                    to_add.clone(),
                                    0,
                                    tx.clone(),
                                );
                            }
                        }
                    }
                    Ok(())
                },
            ));
            let _ = prof7.GetBrowserExtensions(&handler);
        }
    }

    pub(super) fn spawn_stage_and_sync(&self) {
        let tx = self.staged_tx.clone();
        std::thread::spawn(move || {
            let pairs = Self::desired_extension_pairs();
            let _ = tx.send(pairs);
        });
    }

    pub fn poll_staged_extensions(&self) {
        while let Ok(pairs) = self.staged_rx.try_recv() {
            self.apply_staged_extensions(pairs);
        }
    }

    pub(super) fn boot_profile_extensions(
        &self,
        webview: &ICoreWebView2,
        initial_nav: Option<String>,
    ) {
        if let Some(ref u) = initial_nav {
            Self::navigate_now(webview, u);
        }
        self.spawn_stage_and_sync();
    }

    pub fn sync_profile_extensions(&mut self) {
        self.loaded_extensions.clear();
        self.ext_dir_ids.clear();
        self.spawn_stage_and_sync();
    }

    pub fn install_extension_now(&self, dir: &str) -> Result<(), String> {
        if !Path::new(dir).join("manifest.json").exists() {
            return Err("No manifest.json found in directory".into());
        }
        store::add_wv2_extension_dir(dir);
        if let Some(any_tab) = self.tabs.values().next() {
            self.load_extension_on_webview(&any_tab.webview, dir);
        }
        Ok(())
    }

    fn load_extension_on_webview(&self, webview: &ICoreWebView2, orig_dir: &str) {
        let staged_dir = extbridge::stage_extension(Path::new(orig_dir))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| orig_dir.to_string());
        unsafe {
            let Ok(wv13) = webview.cast::<ICoreWebView2_13>() else {
                let _ = self
                    .tx
                    .send(WvEvent::ExtensionError("Profile API unavailable".into()));
                return;
            };
            let Ok(prof) = wv13.Profile() else {
                let _ = self
                    .tx
                    .send(WvEvent::ExtensionError("WebView2 profile error".into()));
                return;
            };
            let Ok(prof7) = prof.cast::<ICoreWebView2Profile7>() else {
                let _ = self.tx.send(WvEvent::ExtensionError(
                    "Profile7 (extensions API) unavailable".into(),
                ));
                return;
            };
            let path_h = HSTRING::from(staged_dir.as_str());
            let tx = self.tx.clone();
            let dir_s = orig_dir.to_string();
            let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(
                move |hr, ext| {
                    if hr.is_ok() {
                        if let Some(ext) = ext {
                            let mut np = PWSTR::null();
                            let mut ip = PWSTR::null();
                            let name = if ext.Name(&mut np).is_ok() {
                                take_pwstr(np)
                            } else {
                                dir_s.clone()
                            };
                            let id = if ext.Id(&mut ip).is_ok() {
                                take_pwstr(ip)
                            } else {
                                String::new()
                            };
                            let _ = tx.send(WvEvent::ExtensionLoaded {
                                name,
                                id,
                                dir: dir_s.clone(),
                            });
                        }
                    } else {
                        let _ = tx.send(WvEvent::ExtensionError(format!(
                            "Extension load error ({dir_s}): {hr:?}"
                        )));
                    }
                    Ok(())
                },
            ));
            let _ = prof7.AddBrowserExtension(PCWSTR(path_h.as_ptr()), &handler);
        }
    }

    pub fn create_sample_mv3_extension() -> Result<String, String> {
        let dir = app_dir().join("wv2_extensions").join("lumen_booster_mv3");
        std::fs::create_dir_all(&dir).map_err(|e| format!("directory error: {e}"))?;
        let manifest = r#"{
  "manifest_version": 3,
  "name": "LumenBooster MV3",
  "version": "1.0.0",
  "description": "Real Chrome MV3 extension for Lumen: indicates active extension engine.",
  "content_scripts": [
    {
      "matches": ["http://*/*", "https://*/*"],
      "js": ["content.js"],
      "run_at": "document_idle"
    }
  ]
}"#;
        let content_js = r#"(function(){
  try {
    document.documentElement.setAttribute('data-lumen-mv3', 'active');
  } catch(e) {}
})();"#;
        std::fs::write(dir.join("manifest.json"), manifest).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("content.js"), content_js).map_err(|e| e.to_string())?;
        Ok(dir.to_string_lossy().into_owned())
    }
}
