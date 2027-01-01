# NotchBar

A lightweight, macOS Dynamic Island–style top notch for Windows — **proudly built in Rust** with native Win32 APIs and `tiny-skia` so it **barely uses system resources** (no Electron, no WebView, no bloat).

![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D4?style=flat-square&logo=windows)
![Built with Rust](https://img.shields.io/badge/proudly%20built%20in-Rust-orange?style=flat-square&logo=rust)
![Version](https://img.shields.io/badge/version-v0.2.0-3b82f6?style=flat-square)
![Binary Size](https://img.shields.io/badge/binary-~1.8%20MB-22c55e?style=flat-square)
![License](https://img.shields.io/badge/license-MIT-a855f7?style=flat-square)

<p align="center">
  <img src="docs/preview-media.png" alt="NotchBar expanded Media tab with Aurora glow" width="760">
</p>

> **Why Rust?** NotchBar is proudly built in pure Rust as a single **~1.8 MB** executable that barely touches your PC — near-zero idle CPU, minimal memory footprint, adaptive timer intervals (redraws only when animating), partial-row `UpdateLayeredWindow` blitting, and lazy font loading. Run it silently in the background all day without feeling it in games or heavy apps.

---

## Download & Quick Start

**You only need one file: `notchbar.exe` (~1.8 MB).** Everything is built right into it — no installer, no extra folders, no Rust, and no source code required.

1. **Download [`notchbar.exe`](https://github.com/njaun/notchbar/releases/latest/download/notchbar.exe)** *(or pick a version on the [Releases page](https://github.com/njaun/notchbar/releases))*.
2. **Put it in a folder you want to keep it in** (e.g. `Documents\NotchBar`) and **double-click `notchbar.exe`** to run it.
   > *If Windows SmartScreen pops up (normal for unsigned open-source apps), click **More info → Run anyway** — or build it yourself below.*
3. *(Optional)* Right-click the notch or its **system tray icon** (under `^` near your clock) and tick **Start with Windows** so it launches quietly every time you sign in.

**What about the other files in this repo?**
- `src/`, `Cargo.toml`, `Cargo.lock`, `build.bat`, `.github/`, and `docs/` are **only for developers** who want to inspect or compile the code from source. Regular users do **not** need to download them.
- Tagged releases are automatically built on GitHub's Windows runners via [`.github/workflows/release.yml`](.github/workflows/release.yml) so the executable matches the public source code.

**For full functionality:**
- **Spotify / Media:** Works out of the box with Windows media apps (browsers, YouTube, VLC, Apple Music, etc.) and Spotify desktop. For native seek-bar timestamps in Spotify, turn on *Show desktop overlay when using media keys* in Spotify's **Settings → Display**.
- **Internet:** Optional — only used to fetch live lyrics (`lrclib.net`) and missing album cover art (`Deezer` / `iTunes`). Everything else works 100% offline.

---

## Screenshots

<p align="center">
  <strong>Compact pill with live synced lyrics, marquee scrolling &amp; Album Accent glow</strong><br>
  <img src="docs/preview-compact.png" alt="NotchBar compact pill with live lyrics" width="680">
</p>

<p align="center">
  <strong>Clipboard tab (Frosted Glass micro-grain + Cyan glow) with copy feedback &amp; delete buttons</strong><br>
  <img src="docs/preview-clipboard.png" alt="NotchBar Clipboard history tab" width="760">
</p>

<p align="center">
  <strong>Drag-and-drop File Shelf tab (Deep Space + Emerald glow)</strong><br>
  <img src="docs/preview-shelf.png" alt="NotchBar File Shelf tab" width="760">
</p>

<p align="center">
  <strong>Glass &amp; metal themes paired with Glow Edge presets</strong><br>
  <img src="docs/preview-themes.png" alt="NotchBar themes and glow edge showcase" width="760">
</p>

---

## Features

- **Fluid macOS-style animations** — 2-substep spring physics (`120 FPS` while animating via high-resolution timers) with `smoothstep` content crossfades.
- **Animated glowing edge** — Smoothly rotating gradient aura around the notch silhouette with **9 Glow Edge presets** (`Aurora`, `Album Accent`, `Cyan Blue`, `Sunset Pink`, `Emerald`, `Gold`, `Ice White`, `Custom (config.toml)`, and `Off`). The outer glow halo never intercepts clicks.
- **5 Glass & Metal themes** — Diagonal gradient surfaces with top specular sheen: `Obsidian`, `Frosted Glass` (with subtle frosted micro-grain texture), `Neon Rain`, `Pink Sunset`, and `Deep Space`. Changing a theme or glow preset pops open a live preview if tucked.
- **Subtle click-through tuck over apps** — When a window (like a browser tab bar) overlaps the top-center edge, NotchBar tucks into a delicate `96 × 3 px` click-through hint (`28%` opacity, zero inner bar) so your tabs remain fully visible and clickable. Hover the top-center edge to expand it back down.
- **3-Tab expanded hub (`Media` / `Clipboard` / `Shelf`) with vector icons**
  - **Media:** album art, title, artist, current lyric line, **marquee scrolling** for overflowing titles/lyrics, clickable accent-colored seek bar with timestamps, and Prev / Play-Pause / Next controls. When idle: large clock, date, mute toggle, volume slider, and **Lock Screen** button.
  - **Clipboard:** automatic clipboard text history (`AddClipboardFormatListener`, up to 6 entries, top 4 displayed). Click any entry to copy it back (`Copied!` feedback) or click the `×` button to delete individual entries.
  - **Shelf:** drag and drop files directly onto the notch (it auto-opens to **Shelf** when dragging near the top edge). Click any parked file to copy it as `CF_HDROP` for instant `Ctrl+V` paste/upload into Discord, browsers, or Explorer, or click `×` to remove it.
- **Smart media & Spotify support**
  - Scores all active Windows media sessions (`GlobalSystemMediaTransportControls`) so actively playing apps always win over paused browser tabs.
  - Falls back to Spotify's desktop window title when SMTC is disabled, sending `WM_APPCOMMAND` directly to Spotify's window handle so play/pause never hijacks another app.
  - Keeps Spotify sticky when paused and tracks elapsed playback time for lyrics.
- **High-resolution cover art** — Uses Lanczos3 pre-filtered mipmaps (`192×192` expanded, `48×48` compact) and automatically fetches missing artwork from the **Deezer Search API** (with **iTunes Search API** fallback).
- **Live synced lyrics** — Pulls timed `.lrc` lyrics from [lrclib.net](https://lrclib.net) on a background thread (cached per track), with an evenly paced plain-lyrics fallback when synced timestamps aren't available.
- **Global hotkeys** — Press `Alt + N` to toggle the notch open/closed from anywhere, or `Alt + Shift + V` to jump straight to **Clipboard** history.
- **Laptop battery indicator** — Automatically shows live battery `%` and charging status in the top-left of the expanded view on laptops (hidden on desktops).
- **Mouse-wheel volume HUD** — Scroll over the notch to adjust system volume via Windows Core Audio with a fading inline HUD toast.
- **Customizable `config.toml`** — Auto-created at `%APPDATA%\NotchBar\config.toml`. Right-click NotchBar → **Open Config (config.toml)** to tune hover/leave delays, spring stiffness/damping, sizes, and custom hex glow colors, then click **Reload Config**.
- **Fullscreen games & videos** — Hides automatically in fullscreen by default, or uncheck **Hide in fullscreen games/videos** to keep it visible as a click-through overlay over borderless fullscreen games.
- **Multi-monitor & tray integration** — Choose which display hosts the notch, toggle **Start with Windows**, and run quietly in the background with no taskbar icon (single-instance).

---

## Controls & Shortcuts

| Action | Behavior |
| :--- | :--- |
| **Hover top-center edge** | Expands the notch smoothly down |
| **Move mouse away** | Glides smoothly back to compact/tucked state |
| **`Alt + N`** | Toggle notch open / closed from anywhere |
| **`Alt + Shift + V`** | Open notch directly to **Clipboard** history |
| **Drag file to top edge** | Auto-opens **Shelf** so you can drop files onto it |
| **Click `Media` / `Clipboard` / `Shelf`** | Switches between expanded tabs |
| **Click seek bar / playback buttons** | Seeks, skips tracks, or toggles play/pause |
| **Click clipboard row / `×`** | Re-copies text or deletes that item |
| **Click shelf row / `×`** | Copies file (`CF_HDROP`) for `Ctrl+V` or removes it |
| **Click padlock (idle view)** | Locks Windows immediately (`LockWorkStation`) |
| **Scroll mouse wheel on notch** | Adjusts Windows master volume with inline HUD |
| **Right-click notch or tray icon** | Settings menu (tuck, lyrics, fullscreen, theme, glow, monitor, config, autostart, quit) |

---

## Configuration (`%APPDATA%\NotchBar\config.toml`)

```toml
# Hover / collapse timing (milliseconds)
hover_delay_ms = 40
leave_delay_ms = 120

# Fluid spring animation tuning
spring_stiffness = 220.0
spring_damping = 22.0

# Logical sizes (96-DPI pixels)
tucked_height = 3.0
expanded_width = 440.0
expanded_height = 176.0

# Custom animated Glow Edge colors (3 comma-separated hex values)
# Select Glow Edge -> "Custom (config.toml)" in the menu to use these.
custom_glow = "#ff55c8,#9b5fff,#37d7ff"
```

---

## Themes & Glow Edge Presets

| Themes | Glow Edge Presets |
| :--- | :--- |
| **Obsidian** — pure black → deep charcoal | **Aurora** — magenta / violet / cyan *(default)* |
| **Frosted Glass** — translucent slate + micro-grain | **Album Accent** — matches current cover art |
| **Neon Rain** — cyber-indigo → electric teal | **Cyan Blue** |
| **Pink Sunset** — twilight plum → sunset rose | **Sunset Pink** |
| **Deep Space** — brushed midnight steel | **Emerald** |
| | **Gold** |
| | **Ice White** |
| | **Custom (config.toml)** — your own 3 hex colors |
| | **Off** — subtle theme rim only |

---

## Building from Source

### Prerequisites
- **Windows 10 or 11** (x64)
- **Visual Studio Build Tools** with the *Desktop development with C++* workload
- **Rust** (`rustup` with the `x86_64-pc-windows-msvc` toolchain)

### Build
```cmd
build.bat
```
Or from a Developer Command Prompt:
```cmd
cargo build --release
```

The optimized binary is written to `target\release\notchbar.exe` (~1.8 MB).

---

## Project Structure

```text
notchbar/
├── .github/workflows/release.yml  # Automated GitHub Actions Windows release build
├── LICENSE                        # MIT License
├── build.bat                      # Local release build helper (loads MSVC env + runs cargo)
├── Cargo.toml                     # Dependencies & release profile (LTO, strip, panic=abort)
└── src/
    ├── main.rs                    # Win32 layered window, tray menu, hotkeys, drop handler, springs
    ├── render.rs                  # tiny-skia renderer, themes, glow edge, marquee, tabs & icons
    ├── media.rs                   # Multi-session SMTC reader + sticky Spotify WM_APPCOMMAND fallback
    ├── artwork.rs                 # Lanczos3 mipmap generator + Deezer / iTunes cover art lookup
    ├── lyrics.rs                  # lrclib.net client (synced LRC + plain-lyrics fallback)
    ├── audio.rs                   # Windows Core Audio master volume & mute control
    ├── clipboard.rs               # Win32 clipboard text listener/read/write helper
    ├── shelf.rs                   # File Shelf items & CF_HDROP clipboard copy helper
    └── config.rs                  # Zero-dependency %APPDATA%\NotchBar\config.toml loader
```

## License

Released under the [MIT License](LICENSE).
