//! Universal extension popup & background-page bridge (`lumen_ext_bridge.js`)
//!
//! Because WebView2 `AddBrowserExtension` does not run host-registered
//! `AddScriptToExecuteOnDocumentCreated` scripts inside `chrome-extension://` pages,
//! and `chrome.tabs.query({ active: true, currentWindow: true })` often misses the
//! active host tab, Lumen stages installed/imported extensions into `%APPDATA%\lumen\wv2_staged`
//! without ever modifying the original Chrome/Edge installation directories.
//!
//! A CSP-compliant `<script src="/lumen_ext_bridge.js"></script>` tag is injected
//! idempotently into popup HTML and MV2 `background.page` HTML files, wiring
//! `chrome.tabs` / `browser.tabs` queries and dynamic popup auto-sizing.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::extstore;
use crate::json::{Json, app_dir, parse_json};

pub const BRIDGE_VERSION: &str = "v4";

const BRIDGE_JS: &str = r#"(function(){
  if(window.__lumenExtBridgeLoaded)return;
  window.__lumenExtBridgeLoaded=true;
  var LS_URL='__tb_active_url',LS_TITLE='__tb_active_title',LS_TS='__tb_ts';
  var targetUrl='',targetTitle='',hasParam=false;
  try{
    var u=new URL(location.href);
    if(u.searchParams.has('__tb_url')){
      hasParam=true;
      targetUrl=u.searchParams.get('__tb_url')||'';
      targetTitle=u.searchParams.get('__tb_title')||'';
      u.searchParams.delete('__tb_url');
      u.searchParams.delete('__tb_title');
      try{
        localStorage.setItem(LS_URL,targetUrl);
        localStorage.setItem(LS_TITLE,targetTitle);
        localStorage.setItem(LS_TS,String(Date.now()));
      }catch(_){}
      try{history.replaceState(null,'',u.pathname+u.search+u.hash);}catch(_){}
    }else{
      try{
        targetUrl=localStorage.getItem(LS_URL)||'';
        targetTitle=localStorage.getItem(LS_TITLE)||'';
      }catch(_){}
    }
  }catch(_){}

  function isRealHttpUrl(s){
    return typeof s==='string'&&(s.indexOf('http://')===0||s.indexOf('https://')===0);
  }
  function isInternalUrl(s){
    if(typeof s!=='string'||!s)return false;
    var l=s.toLowerCase();
    return l.indexOf('chrome-extension://')===0
      ||l.indexOf('extension://')===0
      ||l.indexOf('edge://')===0
      ||l.indexOf('chrome://')===0
      ||l.indexOf('about:')===0;
  }
  function cloneTab(base,u,t){
    var out={};
    if(base&&typeof base==='object'){
      for(var k in base){if(Object.prototype.hasOwnProperty.call(base,k))out[k]=base[k];}
    }
    if(typeof out.id!=='number'||isNaN(out.id))out.id=1;
    if(typeof out.index!=='number')out.index=0;
    if(typeof out.windowId!=='number')out.windowId=1;
    out.active=true;
    out.highlighted=true;
    out.status=out.status||'complete';
    out.incognito=!!out.incognito;
    if(!isRealHttpUrl(out.url)&&isRealHttpUrl(u))out.url=u;
    if(!out.title&&t)out.title=t;
    return out;
  }
  function queryAllTabs(origQ){
    return new Promise(function(resolve){
      if(typeof origQ!=='function'){resolve([]);return;}
      var settled=false;
      var finish=function(res){
        if(settled)return;
        settled=true;
        resolve(Array.isArray(res)?res:[]);
      };
      var timer=setTimeout(function(){finish([]);},250);
      try{
        if(origQ.length>=2){
          origQ({},function(res){clearTimeout(timer);finish(res);});
        }else{
          var p=origQ({});
          if(p&&typeof p.then==='function'){
            p.then(function(res){clearTimeout(timer);finish(res);})
             .catch(function(){clearTimeout(timer);finish([]);});
          }else{
            origQ({},function(res){clearTimeout(timer);finish(res);});
          }
        }
      }catch(_){
        try{
          origQ({},function(res){clearTimeout(timer);finish(res);});
        }catch(__){clearTimeout(timer);finish([]);}
      }
    });
  }
  function pickBestTab(allTabs,tUrl,tTitle){
    var liveU=tUrl,liveT=tTitle;
    try{
      if(!liveU){liveU=localStorage.getItem(LS_URL)||'';}
      if(!liveT){liveT=localStorage.getItem(LS_TITLE)||'';}
    }catch(_){}
    var tHost='';
    try{if(isRealHttpUrl(liveU))tHost=new URL(liveU).hostname;}catch(_){}
    var nonInternal=[];
    for(var i=0;i<allTabs.length;i++){
      var tab=allTabs[i];
      if(!tab||typeof tab!=='object')continue;
      if(isInternalUrl(tab.url))continue;
      nonInternal.push(tab);
    }
    for(var i=0;i<nonInternal.length;i++){
      if(liveU&&nonInternal[i].url===liveU)return [cloneTab(nonInternal[i],liveU,liveT)];
    }
    if(tHost){
      for(var i=0;i<nonInternal.length;i++){
        try{
          if(isRealHttpUrl(nonInternal[i].url)&&new URL(nonInternal[i].url).hostname===tHost){
            return [cloneTab(nonInternal[i],liveU,liveT)];
          }
        }catch(_){}
      }
    }
    for(var i=0;i<nonInternal.length;i++){
      if(isRealHttpUrl(nonInternal[i].url))return [cloneTab(nonInternal[i],liveU,liveT)];
    }
    if(nonInternal.length>0&&isRealHttpUrl(liveU)){
      return [cloneTab(nonInternal[0],liveU,liveT)];
    }
    if(isRealHttpUrl(liveU)){
      return [cloneTab(null,liveU,liveT)];
    }
    return nonInternal;
  }
  function safeSet(obj,prop,val){
    try{obj[prop]=val;if(obj[prop]===val)return;}catch(_){}
    try{Object.defineProperty(obj,prop,{value:val,configurable:true,writable:true,enumerable:true});}catch(_){}
  }
  function isActiveQuery(q){
    if(!q||typeof q!=='object')return true;
    if(q.active===true||q.currentWindow===true||q.lastFocusedWindow===true)return true;
    return Object.keys(q).length===0;
  }
  function wrapTabsObj(tabs){
    if(!tabs||typeof tabs!=='object'||tabs.__lumenBridged)return;
    safeSet(tabs,'__lumenBridged',true);
    var origQ=typeof tabs.query==='function'?tabs.query.bind(tabs):null;
    safeSet(tabs,'query',function(q,cb){
      var run=function(){
        return queryAllTabs(origQ).then(function(all){
          var picked=pickBestTab(all,targetUrl,targetTitle);
          if(picked.length>0&&isActiveQuery(q))return picked;
          if(!origQ)return picked;
          return new Promise(function(res){
            var done=false;
            var fin=function(v){if(!done){done=true;res(Array.isArray(v)&&v.length?v:picked);}};
            setTimeout(function(){fin(picked);},250);
            try{
              var pr=origQ(q,fin);
              if(pr&&typeof pr.then==='function')pr.then(fin).catch(function(){fin(picked);});
            }catch(_){fin(picked);}
          });
        });
      };
      if(typeof cb==='function'){run().then(function(r){try{cb(r);}catch(_){}});return;}
      return run();
    });
    var origGC=typeof tabs.getCurrent==='function'?tabs.getCurrent.bind(tabs):null;
    safeSet(tabs,'getCurrent',function(cb){
      var run=function(){
        var fallback=function(){
          return queryAllTabs(origQ).then(function(all){
            var p=pickBestTab(all,targetUrl,targetTitle);
            return p[0]||undefined;
          });
        };
        if(!origGC)return fallback();
        return new Promise(function(res){
          var done=false;
          var fin=function(t){
            if(done)return;done=true;
            if(t&&isRealHttpUrl(t.url))res(t);else fallback().then(res);
          };
          setTimeout(function(){fin(null);},200);
          try{
            var pr=origGC(fin);
            if(pr&&typeof pr.then==='function')pr.then(fin).catch(function(){fin(null);});
          }catch(_){fin(null);}
        });
      };
      if(typeof cb==='function'){run().then(function(r){try{cb(r);}catch(_){}});return;}
      return run();
    });
    var origReload=typeof tabs.reload==='function'?tabs.reload.bind(tabs):null;
    safeSet(tabs,'reload',function(tabId,props,cb){
      var callback=typeof props==='function'?props:cb;
      var notifyHost=function(){
        try{if(window.chrome&&window.chrome.webview)window.chrome.webview.postMessage('lumen_ext_reload_active');}catch(_){}
      };
      if(!origReload||tabId===1){
        notifyHost();
        if(typeof callback==='function'){try{callback();}catch(_){}return;}
        return Promise.resolve();
      }
      var p=new Promise(function(resolve){
        try{
          var r=origReload(tabId,typeof props==='object'?props:undefined,function(){
            if(window.chrome&&window.chrome.runtime&&window.chrome.runtime.lastError){notifyHost();}
            resolve();
          });
          if(r&&typeof r.then==='function')r.then(resolve).catch(function(){notifyHost();resolve();});
        }catch(_){notifyHost();resolve();}
      });
      if(typeof callback==='function'){p.then(callback);return;}
      return p;
    });
    var origGet=typeof tabs.get==='function'?tabs.get.bind(tabs):null;
    safeSet(tabs,'get',function(tabId,cb){
      var run=function(){
        var fallback=function(){
          return queryAllTabs(origQ).then(function(all){
            var p=pickBestTab(all,targetUrl,targetTitle);
            return p[0]||cloneTab(null,targetUrl,targetTitle);
          });
        };
        if(!origGet||tabId===1)return fallback();
        return new Promise(function(res){
          var done=false;
          var fin=function(t){
            if(done)return;done=true;
            if(t&&isRealHttpUrl(t.url))res(t);else fallback().then(res);
          };
          setTimeout(function(){fin(null);},200);
          try{
            var pr=origGet(tabId,fin);
            if(pr&&typeof pr.then==='function')pr.then(fin).catch(function(){fin(null);});
          }catch(_){fin(null);}
        });
      };
      if(typeof cb==='function'){run().then(function(r){try{cb(r);}catch(_){}});return;}
      return run();
    });
  }
  try{
    if(window.chrome){
      if(!window.chrome.tabs)safeSet(window.chrome,'tabs',{});
      if(window.chrome.tabs)wrapTabsObj(window.chrome.tabs);
    }
  }catch(_){}
  try{
    if(window.browser){
      if(!window.browser.tabs)safeSet(window.browser,'tabs',{});
      if(window.browser.tabs)wrapTabsObj(window.browser.tabs);
    }
  }catch(_){}

  if(hasParam){
    var lastW=0,lastH=0;
    var postSize=function(){
      try{
        if(!window.chrome||!window.chrome.webview)return;
        var de=document.documentElement,b=document.body;
        var w=0,h=0;
        if(b){
          var br=b.getBoundingClientRect();
          if(br&&br.width>0&&br.width<de.clientWidth)w=Math.max(w,br.width);
          if(br&&br.height>0)h=Math.max(h,br.height);
          var ch=b.children||[];
          for(var i=0;i<ch.length;i++){
            var cs=getComputedStyle(ch[i]);
            if(cs.display==='none'||cs.visibility==='hidden')continue;
            var cr=ch[i].getBoundingClientRect();
            if(cr.width>0&&cr.height>0){
              w=Math.max(w,cr.right);
              h=Math.max(h,cr.bottom);
            }
          }
          w=Math.max(w,b.scrollWidth||0);
          h=Math.max(h,b.scrollHeight||0);
        }
        if(de){
          if(de.scrollWidth>de.clientWidth)w=Math.max(w,de.scrollWidth);
          h=Math.max(h,de.scrollHeight||0);
        }
        w=Math.ceil(w);h=Math.ceil(h);
        if(w>=180&&h>=120&&(Math.abs(w-lastW)>4||Math.abs(h-lastH)>4)){
          lastW=w;lastH=h;
          window.chrome.webview.postMessage('lumen_ext_resize:'+w+'x'+h);
        }
      }catch(_){}
    };
    window.addEventListener('DOMContentLoaded',function(){
      setTimeout(postSize,80);
      setTimeout(postSize,260);
      if(typeof ResizeObserver==='function'&&document.body){
        try{new ResizeObserver(function(){postSize();}).observe(document.body);}catch(_){}
      }
    });
    window.addEventListener('load',function(){setTimeout(postSize,120);});
  }
})();
"#;

pub fn staged_root() -> PathBuf {
    app_dir().join("wv2_staged")
}

pub fn needs_profile_bridge_reload() -> bool {
    let p = staged_root().join("profile_bridge_ver.txt");
    match std::fs::read_to_string(p) {
        Ok(s) => s.trim() != BRIDGE_VERSION,
        Err(_) => true,
    }
}

pub fn mark_profile_bridge_reloaded() {
    let root = staged_root();
    let _ = std::fs::create_dir_all(&root);
    let _ = std::fs::write(root.join("profile_bridge_ver.txt"), BRIDGE_VERSION);
}

fn fnv64_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    format!("{h:016x}")
}

fn manifest_stamp(orig_dir: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(orig_dir.join("manifest.json")).ok()?;
    let len = meta.len();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((len, mtime))
}

fn copy_tree_skip_metadata(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("stage dir error: {e}"))?;
    let rd = std::fs::read_dir(src).map_err(|e| format!("stage read error ({:?}): {e}", src))?;
    for entry in rd.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.eq_ignore_ascii_case("_metadata") {
            continue;
        }
        let sp = entry.path();
        let dp = dst.join(&name);
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            copy_tree_skip_metadata(&sp, &dp)?;
        } else if ft.is_file() {
            std::fs::copy(&sp, &dp).map_err(|e| format!("stage copy error ({name_str}): {e}"))?;
            if let Ok(m) = std::fs::metadata(&dp) {
                let mut p = m.permissions();
                if p.readonly() {
                    p.set_readonly(false);
                    let _ = std::fs::set_permissions(&dp, p);
                }
            }
        }
    }
    Ok(())
}

fn inject_bridge_script_into_html(html_path: &Path) -> Result<(), String> {
    if !html_path.is_file() {
        return Ok(());
    }
    let raw = std::fs::read_to_string(html_path)
        .map_err(|e| format!("HTML read error ({:?}): {e}", html_path))?;
    if raw.contains("lumen_ext_bridge.js") {
        return Ok(());
    }
    let tag = "<script src=\"/lumen_ext_bridge.js\"></script>";
    let lower = raw.to_ascii_lowercase();
    let insert_at = if let Some(hpos) = lower.find("<head") {
        if let Some(gt) = lower[hpos..].find('>') {
            hpos + gt + 1
        } else {
            0
        }
    } else if let Some(dpos) = lower.find("<!doctype") {
        if let Some(gt) = lower[dpos..].find('>') {
            dpos + gt + 1
        } else {
            0
        }
    } else {
        0
    };
    let mut patched = String::with_capacity(raw.len() + tag.len() + 2);
    patched.push_str(&raw[..insert_at]);
    patched.push_str(tag);
    patched.push_str(&raw[insert_at..]);
    std::fs::write(html_path, patched).map_err(|e| format!("HTML write error ({:?}): {e}", html_path))
}

fn clean_rel_html_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim()
        .trim_start_matches("./")
        .trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('\\') {
        return None;
    }
    let mut pb = PathBuf::new();
    for seg in trimmed.split('/') {
        if !seg.is_empty() {
            pb.push(seg);
        }
    }
    if pb.as_os_str().is_empty() {
        None
    } else {
        Some(pb)
    }
}

fn background_page_path(manifest_dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(manifest_dir.join("manifest.json")).ok()?;
    let j = parse_json(&raw).ok()?;
    j.get("background")
        .and_then(|bg| bg.get("page"))
        .and_then(Json::as_str)
        .map(|s| s.to_string())
}

/// Copies the extension into `wv2_staged` (leaving the original untouched), writes
/// `lumen_ext_bridge.js`, and idempotently wires popup + MV2 background HTML files.
pub fn stage_extension(orig_dir: &Path) -> Result<PathBuf, String> {
    let Some((m_len, m_mtime)) = manifest_stamp(orig_dir) else {
        return Err("missing manifest.json".into());
    };
    let orig_str = orig_dir.to_string_lossy().into_owned();
    let orig_low = orig_str.trim().to_ascii_lowercase();
    let dest = staged_root().join(fnv64_hex(&orig_low));
    let meta_path = dest.join("lumen_ext_bridge.meta");
    let expected_meta = format!("{BRIDGE_VERSION}\n{orig_low}\n{m_len}\n{m_mtime}");

    if dest.join("manifest.json").is_file() && dest.join("lumen_ext_bridge.js").is_file() {
        if let Ok(saved) = std::fs::read_to_string(&meta_path) {
            if saved.trim() == expected_meta {
                return Ok(dest);
            }
        }
    }

    let _ = std::fs::remove_dir_all(&dest);
    copy_tree_skip_metadata(orig_dir, &dest)?;
    std::fs::write(dest.join("lumen_ext_bridge.js"), BRIDGE_JS)
        .map_err(|e| format!("bridge JS write error: {e}"))?;

    let ui = extstore::read_manifest_ui(&dest);
    if let Some(pop) = ui.popup.as_deref().and_then(clean_rel_html_path) {
        inject_bridge_script_into_html(&dest.join(pop))?;
    }
    if let Some(bg) = background_page_path(&dest)
        .as_deref()
        .and_then(clean_rel_html_path)
    {
        inject_bridge_script_into_html(&dest.join(bg))?;
    }

    let _ = std::fs::write(meta_path, expected_meta);
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("lumen_stage_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn mv3_staging_skips_metadata_and_is_idempotent() {
        let src = mk_tmp("mv3");
        std::fs::create_dir_all(src.join("_metadata")).unwrap();
        std::fs::create_dir_all(src.join("interface/popup")).unwrap();
        std::fs::write(
            src.join("_metadata/verified_contents.json"),
            r#"{"signed":true}"#,
        )
        .unwrap();
        std::fs::write(
            src.join("manifest.json"),
            r#"{"manifest_version":3,"name":"CookieTest","version":"1.0","action":{"default_popup":"interface/popup/cookie-list.html"}}"#,
        )
        .unwrap();
        let orig_html = "<!doctype html><html><head><meta charset=\"utf-8\"></head><body>Hi</body></html>";
        std::fs::write(src.join("interface/popup/cookie-list.html"), orig_html).unwrap();

        let staged = stage_extension(&src).unwrap();
        assert!(!staged.join("_metadata").exists(), "_metadata should be skipped");
        assert!(staged.join("lumen_ext_bridge.js").is_file());

        let patched = std::fs::read_to_string(staged.join("interface/popup/cookie-list.html")).unwrap();
        assert!(patched.contains("<script src=\"/lumen_ext_bridge.js\"></script>"));
        assert_eq!(patched.matches("lumen_ext_bridge.js").count(), 1);

        // Original directory remains completely untouched
        let orig_after = std::fs::read_to_string(src.join("interface/popup/cookie-list.html")).unwrap();
        assert_eq!(orig_after, orig_html);

        // Second call hits cache and stays idempotent
        let staged2 = stage_extension(&src).unwrap();
        assert_eq!(staged, staged2);
        let patched2 = std::fs::read_to_string(staged.join("interface/popup/cookie-list.html")).unwrap();
        assert_eq!(patched2.matches("lumen_ext_bridge.js").count(), 1);

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&staged);
    }

    #[test]
    fn mv2_popup_and_background_page_injection() {
        let src = mk_tmp("mv2");
        std::fs::write(
            src.join("manifest.json"),
            r#"{"manifest_version":2,"name":"uBO","version":"1.0","background":{"page":"background.html"},"browser_action":{"default_popup":"popup-fenix.html"}}"#,
        )
        .unwrap();
        std::fs::write(src.join("background.html"), "<html><head></head><body></body></html>").unwrap();
        std::fs::write(src.join("popup-fenix.html"), "<!DOCTYPE html><html><body>OK</body></html>").unwrap();

        let staged = stage_extension(&src).unwrap();
        let bg = std::fs::read_to_string(staged.join("background.html")).unwrap();
        let pop = std::fs::read_to_string(staged.join("popup-fenix.html")).unwrap();
        assert!(bg.contains("/lumen_ext_bridge.js"));
        assert!(pop.contains("/lumen_ext_bridge.js"));

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&staged);
    }
}
