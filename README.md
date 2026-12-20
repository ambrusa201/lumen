# Lumen

A lightweight, high-DPI Windows web browser written in Rust with a hybrid **Lite + Pro** rendering engine, real-time memory compression, and built-in Chrome & Firefox extension support.

---

## Key Features

- **Hybrid Dual Engine (`Lite` / `Pro`)**
  - **Lite engine:** Pure Win32 GDI + WinHTTP renderer for instant, ultra-low-RAM reading, documentation, search, and built-in pages (`lumen://settings`, `lumen://extensions`, `lumen://import`, `lumen://bookmarks`, `lumen://history`, `lumen://downloads`).
  - **Pro engine:** Embedded Windows WebView2 runtime activated on demand for modern web apps (YouTube, Spotify/DRM media, Twitch, Google Account sign-in, GitHub) and full DevTools (`F12`).
- **Low-Memory Design & OOM Fault-Tolerance**
  - Working-set trimming (`SetProcessWorkingSetSizeEx`), background tab suspension / sleeping, CDP cache/GC purges on background tabs, and adaptive Windows EcoQoS (`SetProcessInformation`) for background WebView2 processes.
  - Dynamic V8 heap & renderer scaling based on physical system RAM (`GlobalMemoryStatusEx`) plus automatic `ProcessFailed` Out-of-Memory recovery with crash-loop protection.
  - Real-time process tree memory readout directly in the top bar (one-click trim pill).
  - See [BENCHMARKS.md](BENCHMARKS.md) for measured head-to-head memory comparisons against Microsoft Edge and Google Chrome (`41–48 MB` Working Set; `-94%` to `-97%` Working Set and `-54%` to `-97%` Private Bytes).
- **Extensions (Chrome MV2/MV3 & Firefox Add-ons)**
  - One-click download & install from the Chrome Web Store and Firefox Add-ons (AMO), or load unpacked extensions from disk.
  - Built-in toolbar Extensions popup that opens an extension's native popup UI (`default_popup`) or options page in a dedicated host window.
  - Bundled optional **LumenBooster** MV3 starter extension (`action:install_sample_ext`).
- **One-Click Browser Import**
  - Import bookmarks, browsing history, extensions, and Google account hints from Chrome or Edge without third-party dependencies.
- **Modern Frameless High-DPI UI**
  - Edge-style custom title bar with integrated window controls, crisp Win32 GDI vector icons, dark/light themes, omnibox autocomplete, customizable default search engine (DuckDuckGo Lite, Google, Bing, DuckDuckGo, Brave Search, Startpage, Yahoo, Wikipedia), speed dial, bookmark overflow menu, and context-aware right-click menus.
- **Privacy & Security First**
  - Built-in host/tracking ad-blocker and HTML sanitizer for Lite mode.
  - URL scheme & navigation allow-listing, zero telemetry, zero analytics.

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+L` / `F6` / Click Address Bar | Focus and select entire URL bar |
| `Ctrl+Enter` | Autocomplete `.com` in URL bar and navigate |
| `Ctrl+Backspace` / `Ctrl+Delete` | Delete previous / next word or URL segment |
| `Ctrl+Left` / `Ctrl+Right` | Jump by word or URL segment in URL bar |
| `Ctrl+T` / `Ctrl+W` / `Ctrl+Shift+T` | New tab / Close tab / Reopen closed tab |
| `F5` | Reload current tab |
| `Ctrl++` / `Ctrl+-` | Zoom in / Zoom out |
| `Ctrl+F` | Find in page |
| `Ctrl+H` / `Ctrl+B` / `Ctrl+J` | History / Bookmarks / Downloads |
| `F12` | Open Developer Tools (auto-switches HTTP(S) tabs to Pro mode) |

---

## Architecture (`src/`)

- `src/main.rs` — Application entry point, Win32 window initialization, and message loop.
- `src/app/` — State management (`state.rs`), navigation/actions/shortcuts (`nav.rs`), and Win32 input/event dispatch (`events.rs`).
- `src/ui/` — Custom title bar and toolbar (`chrome.rs`), floating overlays (`popups.rs`), page/New Tab rendering (`page.rs`), vector GDI icons (`icons.rs`), hit-testing (`hit.rs`), and buffered painting (`mod.rs`).
- `src/html/` — HTML tokenizer/DOM parser (`mod.rs`) and CSS color/entity helpers (`css.rs`).
- `src/webview/` — Hybrid WebView2 COM host (`mod.rs`), extension popup/options window (`ext_ui.rs`), and extension state synchronization (`ext_sync.rs`).
- `src/net.rs`, `src/cache.rs`, `src/image.rs`, `src/favicon.rs`, `src/search.rs` — WinHTTP networking, LZ-style page/image cache, WIC bitmap decoding, favicons, and DuckDuckGo Lite search parser.
- `src/memopt.rs`, `src/adblock.rs`, `src/security.rs` — Working-set compression, EcoQoS, host/request ad-blocker, and HTML/URL sanitization.
- `src/extstore.rs`, `src/extbridge.rs`, `src/import.rs`, `src/internal.rs`, `src/store.rs`, `src/json.rs`, `src/theme.rs`, `src/clipboard.rs` — Store installer, MV3 extension bridge, Chrome/Edge importer, `lumen://` built-in pages, persistent JSON storage (`%APPDATA%\lumen`), themes, and clipboard helpers.

---

## Building on Windows

### Prerequisites
- Windows 10 or Windows 11 (x64)
- [Rust](https://www.rust-lang.org/tools/install){target="_blank"} (edition 2024 toolchain, MSVC target)
- Microsoft Edge WebView2 Runtime (preinstalled on Windows 11 and most Windows 10 systems; only needed when using **Pro** mode)

### Build & Run
```powershell
cargo test
cargo build --release
.\target\release\lumen.exe
```

User data (settings, bookmarks, history, downloaded extensions, and cache) is stored locally under `%APPDATA%\lumen`.

---

## License

Released under the [MIT License](LICENSE).
