//! Built-in internal pages (`lumen://history`, `lumen://bookmarks`,
//! `lumen://downloads`, `lumen://settings`, `lumen://extensions`, `lumen://import`).

use crate::extstore::{self, AmoHit, StoreKind};
use crate::html::{Block, ControlKind, Document, FormDef, Kind, Span};
use crate::import;
use crate::store::{self, SEARCH_ENGINES, Settings};

fn heading(level: u8, text: &str) -> Block {
    Block {
        spans: vec![Span {
            text: text.to_string(),
            bold: true,
            ..Default::default()
        }],
        kind: Kind::Heading(level),
        ..Default::default()
    }
}

fn para(text: &str) -> Block {
    Block {
        spans: vec![Span {
            text: text.to_string(),
            ..Default::default()
        }],
        kind: Kind::Normal,
        ..Default::default()
    }
}

fn action_row(label: &str, href: &str, note: Option<&str>) -> Block {
    let mut spans = vec![Span {
        text: label.to_string(),
        link: Some(href.to_string()),
        bold: true,
        ..Default::default()
    }];
    if let Some(n) = note {
        spans.push(Span {
            text: format!("   {n}"),
            ..Default::default()
        });
    }
    Block {
        spans,
        kind: Kind::List {
            ordered: None,
            depth: 1,
        },
        ..Default::default()
    }
}

fn nav_tabs() -> Block {
    let items = [
        ("Import", "lumen://import"),
        ("History", "lumen://history"),
        ("Bookmarks", "lumen://bookmarks"),
        ("Downloads", "lumen://downloads"),
        ("Extensions", "lumen://extensions"),
        ("Settings", "lumen://settings"),
        ("New Tab", "about:blank"),
    ];
    let mut spans = Vec::new();
    for (idx, (lbl, url)) in items.iter().enumerate() {
        if idx > 0 {
            spans.push(Span {
                text: "   ·   ".into(),
                ..Default::default()
            });
        }
        spans.push(Span {
            text: (*lbl).into(),
            link: Some((*url).into()),
            bold: true,
            ..Default::default()
        });
    }
    Block {
        spans,
        kind: Kind::NavBar,
        ..Default::default()
    }
}

pub struct InternalStats<'a> {
    pub wv2_loaded_exts: &'a [(String, String)],
    pub adblock_hits: u64,
    pub suspended_tabs: u64,
    pub discarded_tabs: u64,
    pub pro_tabs: usize,
    pub ram_ws_mb: f64,
    pub ram_priv_mb: f64,
    pub ram_procs: usize,
    pub rt_trims: u64,
    pub eco_procs: usize,
    pub dpi: i32,
    pub import_summary: &'a str,
    pub ext_store_status: &'a str,
    pub store_hits: &'a [AmoHit],
    pub store_query: &'a str,
}

pub fn build_internal(page: &str, settings: &Settings, stats: &InternalStats) -> Document {
    let mut doc = Document::default();
    doc.blocks.push(nav_tabs());

    match page {
        "import" => {
            doc.title = "Import from Other Browsers".into();
            doc.blocks.push(heading(1, "Import Data & Extensions"));
            doc.blocks.push(para(
                "Transfer bookmarks, browsing history, and unpacked Chrome/Edge extensions with one click — locally, without modifying your other browser profiles.",
            ));
            if !stats.import_summary.is_empty() {
                doc.blocks.push(Block {
                    spans: vec![Span {
                        text: format!("[Done] {}", stats.import_summary),
                        bold: true,
                        ..Default::default()
                    }],
                    kind: Kind::Blockquote,
                    ..Default::default()
                });
            }
            doc.blocks.push(Block {
                kind: Kind::HorizontalRule,
                ..Default::default()
            });

            let sources = import::detect_browsers();
            if sources.is_empty() {
                doc.blocks.push(para(
                    "No supported browser profiles (Chrome, Edge, Brave, Opera) found in standard locations.",
                ));
            } else {
                for (idx, src) in sources.iter().enumerate() {
                    let acc_note = match &src.account_hint {
                        Some(a) => format!(" · Profile: {a}"),
                        None => String::new(),
                    };
                    doc.blocks.push(heading(2, &format!("{}{acc_note}", src.name)));
                    doc.blocks.push(para(&format!(
                        "Detected: {} bookmarks  ·  history database: {}  ·  {} extensions",
                        src.bookmarks_count,
                        if src.has_history { "yes" } else { "no" },
                        src.extensions_count
                    )));
                    doc.blocks.push(action_row(
                        &format!("Import everything from {}", src.name),
                        &format!("action:import_all:{idx}"),
                        Some("(bookmarks + history + extensions)"),
                    ));
                    if src.bookmarks_count > 0 {
                        doc.blocks.push(action_row(
                            &format!("Import bookmarks only ({} items)", src.bookmarks_count),
                            &format!("action:import_bm:{idx}"),
                            None,
                        ));
                    }
                    if src.has_history {
                        doc.blocks.push(action_row(
                            "Import history only (latest 400 pages)",
                            &format!("action:import_hist:{idx}"),
                            None,
                        ));
                    }
                    if src.extensions_count > 0 {
                        doc.blocks.push(action_row(
                            &format!("Import Chrome/Edge extensions only ({} items)", src.extensions_count),
                            &format!("action:import_ext:{idx}"),
                            None,
                        ));
                    }
                }
            }

            doc.blocks.push(Block {
                kind: Kind::HorizontalRule,
                ..Default::default()
            });
            doc.blocks.push(heading(2, "Passwords & Google Account"));
            doc.blocks.push(para(
                "Chrome and Edge encrypt saved passwords and cookies using your Windows user key; for security, Lumen never attempts to decrypt them. Sign in with your Google Account directly for YouTube, Gmail, and synced web sessions:",
            ));
            doc.blocks.push(action_row(
                "Sign in with Google Account",
                "action:google_signin",
                None,
            ));
        }
        "history" => {
            doc.title = "History".into();
            doc.blocks.push(heading(1, "History"));
            let mut hist = store::history();
            hist.reverse();
            doc.blocks.push(action_row(
                "Clear all history",
                "action:clear_history",
                Some(&format!("({} entries)", hist.len())),
            ));
            doc.blocks.push(Block {
                kind: Kind::HorizontalRule,
                ..Default::default()
            });
            if hist.is_empty() {
                doc.blocks.push(para("No browsing history saved yet."));
            } else {
                for u in hist.into_iter().take(200) {
                    doc.blocks.push(action_row(&u, &u, None));
                }
            }
        }
        "bookmarks" => {
            doc.title = "Bookmarks".into();
            doc.blocks.push(heading(1, "Bookmarks"));
            let bms = store::bookmarks();
            doc.blocks.push(para(&format!(
                "Saved bookmarks: {} (click a link to open or click Remove).",
                bms.len()
            )));
            doc.blocks.push(Block {
                kind: Kind::HorizontalRule,
                ..Default::default()
            });
            for b in bms {
                doc.blocks.push(Block {
                    spans: vec![
                        Span {
                            text: format!("{}  ", b.label),
                            link: Some(b.url.clone()),
                            bold: true,
                            ..Default::default()
                        },
                        Span {
                            text: format!("({})   ", b.url),
                            ..Default::default()
                        },
                        Span {
                            text: "[Remove]".into(),
                            link: Some(format!("action:del_bm:{}", b.url)),
                            ..Default::default()
                        },
                    ],
                    kind: Kind::List {
                        ordered: None,
                        depth: 1,
                    },
                    ..Default::default()
                });
            }
        }
        "downloads" => {
            doc.title = "Downloads".into();
            doc.blocks.push(heading(1, "Downloads"));
            let dls = store::downloads();
            if dls.is_empty() {
                doc.blocks.push(para(
                    "No downloaded files yet. Downloads are saved directly to your Windows Downloads folder.",
                ));
            } else {
                doc.blocks.push(para(&format!(
                    "Total {} downloaded file(s) in your Downloads folder:",
                    dls.len()
                )));
                doc.blocks.push(Block {
                    kind: Kind::HorizontalRule,
                    ..Default::default()
                });
                for d in dls.into_iter().rev() {
                    doc.blocks.push(Block {
                        spans: vec![
                            Span {
                                text: format!("{}  ({} KB) — ", d.filename, d.size_kb),
                                bold: true,
                                ..Default::default()
                            },
                            Span {
                                text: d.path,
                                code: true,
                                ..Default::default()
                            },
                        ],
                        kind: Kind::List {
                            ordered: None,
                            depth: 1,
                        },
                        ..Default::default()
                    });
                }
            }
        }
        "extensions" => {
            doc.title = "Extensions & Store (Chrome & Firefox)".into();
            doc.blocks.push(heading(1, "Extensions & 1-Click Store"));
            doc.blocks.push(para(
                "Install Chrome Web Store or Firefox Add-ons extensions in one click, or import unpacked extensions from your existing browsers.",
            ));
            if !stats.ext_store_status.is_empty() {
                doc.blocks.push(Block {
                    spans: vec![Span {
                        text: stats.ext_store_status.to_string(),
                        bold: true,
                        ..Default::default()
                    }],
                    kind: Kind::Blockquote,
                    ..Default::default()
                });
            }

            doc.blocks.push(heading(2, "Search Firefox Add-ons or Install by Store URL / ID"));
            let form_id = doc.forms.len();
            doc.forms.push(FormDef {
                action: "action:store_search".into(),
                method: "GET".into(),
                hidden: Vec::new(),
            });
            doc.blocks.push(Block {
                kind: Kind::FormControl {
                    form_id,
                    kind: ControlKind::TextInput,
                    name: "q".into(),
                    value: stats.store_query.to_string(),
                    placeholder: "Keyword (e.g. adblock, dark) OR Chrome/Firefox extension URL or ID...".into(),
                },
                ..Default::default()
            });
            doc.blocks.push(Block {
                kind: Kind::FormControl {
                    form_id,
                    kind: ControlKind::Submit,
                    name: String::new(),
                    value: "Search / 1-Click Install".into(),
                    placeholder: String::new(),
                },
                ..Default::default()
            });

            if !stats.store_hits.is_empty() {
                doc.blocks.push(heading(2, &format!("Firefox Add-ons results: \"{}\"", stats.store_query)));
                for hit in stats.store_hits {
                    let k = hit.users / 1000;
                    doc.blocks.push(action_row(
                        &format!("[Install] {} ({}k+ users)", hit.name, k),
                        &format!("action:install_amo:{}", hit.slug),
                        Some(&hit.summary),
                    ));
                }
            }

            doc.blocks.push(heading(2, "Popular Extensions — 1-Click Install"));
            for e in &extstore::CATALOG {
                let (badge, href) = match e.kind {
                    StoreKind::Chrome => ("Chrome", format!("action:install_cws:{}", e.id_or_slug)),
                    StoreKind::Firefox => ("Firefox", format!("action:install_amo:{}", e.id_or_slug)),
                };
                doc.blocks.push(action_row(
                    &format!("[{badge}] {} — Install", e.name),
                    &href,
                    Some(e.desc),
                ));
            }

            doc.blocks.push(Block { kind: Kind::HorizontalRule, ..Default::default() });
            doc.blocks.push(heading(2, "Browse Stores & Import"));
            doc.blocks.push(para(
                "When viewing an extension page on Chrome Web Store or Firefox Add-ons, click the [Install] button in the address bar to add it immediately:",
            ));
            doc.blocks.push(action_row(
                "Open Chrome Web Store",
                "https://chromewebstore.google.com/",
                None,
            ));
            doc.blocks.push(action_row(
                "Open Firefox Add-ons",
                "https://addons.mozilla.org/en-US/firefox/extensions/",
                None,
            ));
            doc.blocks.push(action_row(
                "Import installed extensions from Chrome / Edge / Brave",
                "lumen://import",
                Some("(1-click import)"),
            ));
            doc.blocks.push(action_row(
                "Install & test sample MV3 extension (LumenBooster)",
                "action:install_sample_ext",
                None,
            ));
            doc.blocks.push(action_row(
                "Clean up duplicate & internal system extensions",
                "action:cleanup_exts",
                Some("(removes internal browser helpers and duplicate entries)"),
            ));
            doc.blocks.push(Block {
                kind: Kind::HorizontalRule,
                ..Default::default()
            });

            doc.blocks.push(heading(2, "Active & Registered Pro Extensions"));
            if !stats.wv2_loaded_exts.is_empty() {
                for (name, id) in stats.wv2_loaded_exts {
                    doc.blocks.push(para(&format!("[Active] {name}  (ID: {id})")));
                }
            }
            let dirs = store::wv2_extension_dirs();
            if dirs.is_empty() && stats.wv2_loaded_exts.is_empty() {
                doc.blocks.push(para("No Pro extensions installed yet. Pick one above or import from Chrome/Edge."));
            } else {
                for d in dirs {
                    let dp = std::path::Path::new(&d);
                    let leaf = dp
                        .file_name()
                        .map(|x| x.to_string_lossy().into_owned())
                        .unwrap_or_else(|| d.clone());
                    let disp = extstore::read_manifest_name(dp, &leaf);
                    let ui = extstore::read_manifest_ui(dp);
                    let mut spans = vec![Span {
                        text: format!("{disp}   "),
                        bold: true,
                        ..Default::default()
                    }];
                    if ui.popup.is_some() {
                        spans.push(Span {
                            text: "[Open UI]  ".into(),
                            link: Some(format!("action:open_ext_ui:{d}")),
                            bold: true,
                            ..Default::default()
                        });
                    }
                    if ui.options.is_some() {
                        spans.push(Span {
                            text: "[Options]  ".into(),
                            link: Some(format!("action:open_ext_opts:{d}")),
                            ..Default::default()
                        });
                    }
                    spans.push(Span {
                        text: "[Remove]".into(),
                        link: Some(format!("action:del_ext:{d}")),
                        ..Default::default()
                    });
                    doc.blocks.push(Block {
                        spans,
                        kind: Kind::List { ordered: None, depth: 1 },
                        ..Default::default()
                    });
                }
            }
        }
        "settings" => {
            doc.title = "Settings".into();
            doc.blocks.push(heading(1, "Lumen Settings"));

            doc.blocks.push(heading(2, "Real-Time Memory, EcoQoS & Display"));
            doc.blocks.push(para(&format!(
                "Working Set RAM: {:.1} MB  ·  Private: {:.1} MB  ·  Processes: {}  ·  EcoQoS throttled: {}  ·  Trims: {}  ·  DPI: {} ({}%)",
                stats.ram_ws_mb, stats.ram_priv_mb, stats.ram_procs, stats.eco_procs, stats.rt_trims, stats.dpi, (stats.dpi * 100 + 48) / 96
            )));

            doc.blocks.push(heading(2, "Engine Policy (Mixture-of-Experts Hybrid)"));
            let policies = [
                (
                    "Smart Hybrid (Recommended)",
                    "Simple pages use the ~11 MB Lite engine; YouTube/Spotify/Twitch/Google open in Full (Pro) mode automatically",
                ),
                (
                    "Always Full (Chrome/Edge Compatibility)",
                    "Open every website using the full WebView2 engine",
                ),
                (
                    "Always Lightweight (Ultra-Low RAM)",
                    "Render all sites using the built-in Lite engine (switchable per tab at any time)",
                ),
            ];
            for (i, (name, desc)) in policies.iter().enumerate() {
                let mark = if i == settings.engine_policy { "[Active] " } else { "[ ] " };
                doc.blocks.push(action_row(
                    &format!("{mark}{name}"),
                    &format!("action:policy:{i}"),
                    Some(desc),
                ));
            }

            doc.blocks.push(heading(2, "Real-Time Memory Compression & Speed"));
            let rt_lbl = if settings.realtime_compress {
                "LumenMem (CDP + PartitionAlloc + Role-EcoQoS): [On]"
            } else {
                "LumenMem: [Off]"
            };
            doc.blocks.push(action_row(
                rt_lbl,
                "action:toggle_realtime_compress",
                Some("(real-time V8/CDP memory purge, GPU/PartitionAlloc caps, and role-based OS EcoQoS)"),
            ));
            let ad_lbl = if settings.adblock_enabled {
                "Ad & Tracker Blocker (Network Pruning): [On]"
            } else {
                "Ad & Tracker Blocker (Network Pruning): [Off]"
            };
            doc.blocks.push(action_row(
                ad_lbl,
                "action:toggle_adblock",
                Some(&format!("({} requests blocked so far)", stats.adblock_hits)),
            ));
            let sl_lbl = if settings.sleep_tabs_enabled {
                "Sleeping & Hibernated Tabs (15s suspend, 90s full discard): [On]"
            } else {
                "Sleeping & Hibernated Tabs: [Off]"
            };
            doc.blocks.push(action_row(
                sl_lbl,
                "action:toggle_sleep",
                Some(&format!(
                    "({} active Pro tabs, {} suspended, {} discarded)",
                    stats.pro_tabs, stats.suspended_tabs, stats.discarded_tabs
                )),
            ));
            doc.blocks.push(action_row(
                "Compress memory & suspend background tabs NOW",
                "action:trim_mem",
                None,
            ));

            doc.blocks.push(heading(2, "Data Import & Google Account"));
            doc.blocks.push(action_row(
                "Import bookmarks, history & extensions (Chrome/Edge/Brave/Opera)",
                "lumen://import",
                None,
            ));
            if settings.google_account.is_empty() {
                doc.blocks.push(action_row(
                    "Sign in with Google Account",
                    "action:google_signin",
                    Some("(standard Google sign-in with persistent session)"),
                ));
            } else {
                doc.blocks.push(para(&format!("[Active] Signed in as: {}", settings.google_account)));
                doc.blocks.push(action_row(
                    "Clear signed-in badge",
                    "action:google_signout",
                    None,
                ));
            }

            doc.blocks.push(heading(2, "Appearance & Images"));
            let theme_lbl = if settings.dark_mode {
                "Theme: Dark Mode (click to switch to Light Mode)"
            } else {
                "Theme: Light Mode (click to switch to Dark Mode)"
            };
            doc.blocks
                .push(action_row(theme_lbl, "action:toggle_theme", None));
            let img_lbl = if settings.images_enabled {
                "Load Images (Lite mode): [On]"
            } else {
                "Load Images (Lite mode): [Off]"
            };
            doc.blocks
                .push(action_row(img_lbl, "action:toggle_images", None));

            doc.blocks.push(heading(2, "Default Search Engine"));
            for (i, (name, _)) in SEARCH_ENGINES.iter().enumerate() {
                let mark = if i == settings.search_engine { "[Active] " } else { "[ ] " };
                doc.blocks.push(action_row(
                    &format!("{mark}{name}"),
                    &format!("action:engine:{i}"),
                    if i == settings.search_engine { Some("(active)") } else { None },
                ));
            }

            doc.blocks.push(heading(2, "Cache & Privacy"));
            let (pc, pb, ic, ib) = crate::cache::stats();
            doc.blocks.push(para(&format!(
                "Lite memory cache: {pc} page(s) ({} KB) and {ic} image(s) ({} KB).",
                pb / 1024,
                ib / 1024
            )));
            doc.blocks.push(action_row(
                "Clear cache & Lite cookies",
                "action:clear_cache",
                None,
            ));
        }
        _ => {
            doc.title = "Unknown Page".into();
            doc.blocks.push(heading(1, "Unknown Internal Page"));
        }
    }
    doc
}
