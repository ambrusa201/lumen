# Memory Benchmarks

Head-to-head process-tree memory comparison between **Lumen** (`v0.1.0`, release build), **Microsoft Edge**, and **Google Chrome** on Windows 11.

---

## Test Environment

- **OS:** Microsoft Windows 11 Home (10.0.26300)
- **CPU:** 11th Gen Intel Core i5-11400H @ 2.70 GHz
- **RAM:** 15.8 GB
- **Lumen binary:** `lumen.exe` (`0.73 MB`, compiled with `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`)

## Methodology

Each browser was launched in a clean, isolated temporary profile (`--user-data-dir` for Edge and Chrome; isolated `APPDATA` for Lumen) with a single window navigating directly to each test target:

1. **New Tab / Idle** (`about:blank`, settled 6 seconds)
2. **Reading Page** (`https://en.wikipedia.org/wiki/Rust_(programming_language)`, settled 10 seconds)
3. **Heavy Web App (SPA)** (`https://www.youtube.com/`, settled 12 seconds)

For every run, total **Working Set (MB)**, total **Private Bytes (MB)**, and active **Process Count** were summed across the entire spawned process tree (browser + GPU + network + renderer + helper processes).

---

## Results

### 1. New Tab / Idle (`about:blank`)

| Browser | Engine Used | Working Set | Private Bytes | Processes | Lumen Savings (WS / Private) |
| --- | --- | ---: | ---: | ---: | --- |
| **Lumen** | **Lite (Win32 + WinHTTP)** | **41.0 MB** | **13.2 MB** | **1** | baseline |
| Microsoft Edge | Chromium | 892.4 MB | 422.9 MB | 17 | **-95.4% WS** / **-96.9% Private** |
| Google Chrome | Chromium | 707.5 MB | 331.3 MB | 13 | **-94.2% WS** / **-96.0% Private** |

### 2. Wikipedia Article (`Rust_(programming_language)`)

| Browser | Engine Used | Working Set | Private Bytes | Processes | Lumen Savings (WS / Private) |
| --- | --- | ---: | ---: | ---: | --- |
| **Lumen** | **Lite (Win32 + WinHTTP)** | **48.1 MB** | **20.1 MB** | **1** | baseline |
| Microsoft Edge | Chromium | 1066.9 MB | 554.2 MB | 18 | **-95.5% WS** / **-96.4% Private** |
| Google Chrome | Chromium | 849.1 MB | 440.3 MB | 13 | **-94.3% WS** / **-95.4% Private** |

### 3. YouTube Home (`www.youtube.com`)

| Browser | Engine Used | Working Set | Private Bytes | Processes | Lumen Savings (WS / Private) |
| --- | --- | ---: | ---: | ---: | --- |
| **Lumen** | **Pro (WebView2 + Compression)** | **45.4 MB** | **418.8 MB** | **8** | baseline |
| Microsoft Edge | Chromium | 1481.0 MB | 919.0 MB | 20 | **-96.9% WS** / **-54.4% Private** |
| Google Chrome | Chromium | 1232.6 MB | 925.1 MB | 17 | **-96.3% WS** / **-54.7% Private** |

---

## Why the Numbers Look Like This

- **Dual-Engine Routing (`Lite` vs `Pro`):** `about:blank` and Wikipedia are handled entirely by Lumen's native Win32/WinHTTP Lite renderer (`1` process, `13.2–20.1 MB` private commit), eliminating Chromium process overhead for everyday reading.
- **Working Set vs Private Bytes on YouTube (`Pro` mode):** When loading modern SPAs like YouTube, Lumen spawns its embedded WebView2 engine (`8` processes vs `17–20` in Chrome/Edge). Real-time OS working-set trimming (`SetProcessWorkingSetSizeEx(-1, -1)` + Windows `EcoQoS` for non-media background helpers) keeps physical **Working Set at `45.4 MB`** while adaptive V8/renderer limits (`--max-old-space-size` scaled to system RAM) and host/ad blocking cut **Private Bytes by 54.4–54.7%** without starving the active tab into Out-of-Memory crashes.
- **Adaptive OOM Fault-Tolerance:** Instead of hard-capping V8 at an inflexible small heap or triggering critical GC pressure on the active tab, Lumen scales V8 heap/renderer limits dynamically via `GlobalMemoryStatusEx`, proactively suspends/discards background tabs when physical RAM pressure rises (`< 600 MB` free or `>= 88%` load), and catches `ProcessFailed` events to clear caches, relieve memory pressure, and automatically recover (with crash-loop protection).
