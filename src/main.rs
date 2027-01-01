#![windows_subsystem = "windows"]
//! NotchBar — a macOS Dynamic-Island style top notch for Windows.
//! Proudly built in Rust (Win32 + tiny-skia, no Electron/WebView).
//! Includes media controls & live lyrics, Deezer/iTunes cover art, Clipboard history,
//! drag-and-drop File Shelf, Marquee scrolling, Global hotkeys, config.toml customization,
//! battery & lock screen quick actions, 5 glass/metal themes, animated glowing edge,
//! multi-monitor support, and fullscreen hide/click-through.

mod artwork;
mod audio;
mod clipboard;
mod config;
mod lyrics;
mod media;
mod render;
mod shelf;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tiny_skia::{Mask, Pixmap};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_NOREPEAT, MOD_SHIFT,
    VK_LBUTTON,
};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
use winreg::RegKey;

use config::Config;
use media::{MediaCmd, MediaInfo};
use render::{Btn, Fonts, Glow, Hit, Scene, Tab, Theme, GLOW_PAD};
use shelf::ShelfItem;

// Default compact sizes in logical (96-DPI) pixels.
const TUCKED_W: f32 = 96.0;
const COMPACT_IDLE: (f32, f32) = (132.0, 30.0);
const COMPACT_MEDIA: (f32, f32) = (284.0, 32.0);
const COMPACT_LYRIC: (f32, f32) = (340.0, 32.0);
const EAR: f32 = 8.0;

const TIMER_ID: usize = 1;
const WM_TRAY: u32 = WM_APP + 1;
const WM_CLIPBOARDUPDATE_MSG: u32 = 0x031D;

const HOTKEY_TOGGLE: i32 = 1; // Alt + N
const HOTKEY_CLIPS: i32 = 2; // Alt + Shift + V

const ID_AUTOSTART: usize = 100;
const ID_HIDEFS: usize = 101;
const ID_TUCK: usize = 102;
const ID_LYRICS: usize = 103;
const ID_OPEN_CFG: usize = 104;
const ID_RELOAD_CFG: usize = 105;
const ID_QUIT: usize = 106;
const ID_MON_BASE: usize = 200;
const ID_THEME_BASE: usize = 300;
const ID_GLOW_BASE: usize = 400;

const APP_NAME: &str = "NotchBar";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP_KEY: &str = r"Software\NotchBar";

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static TRAY_ICON: Cell<HICON> = Cell::new(HICON::default());
}

// ---------------------------------------------------------------- GDI surface

struct Surface {
    memdc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

fn bitmap_info(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// tiny-skia is premultiplied RGBA, GDI wants premultiplied BGRA.
fn copy_rgba_to_bgra(src: &[u8], dst: &mut [u8]) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let px = u32::from_ne_bytes([s[0], s[1], s[2], s[3]]);
        let swizzled = (px & 0xFF00_FF00) | ((px & 0x00FF_0000) >> 16) | ((px & 0x0000_00FF) << 16);
        d.copy_from_slice(&swizzled.to_ne_bytes());
    }
}

impl Surface {
    unsafe fn new(w: i32, h: i32) -> Option<Self> {
        let screen = GetDC(None);
        let memdc = CreateCompatibleDC(screen);
        ReleaseDC(None, screen);
        let bmi = bitmap_info(w, h);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(memdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let old = SelectObject(memdc, bmp);
        Some(Self {
            memdc,
            bmp,
            old,
            bits: bits as *mut u8,
            w,
            h,
        })
    }

    unsafe fn present(&self, hwnd: HWND, pm: &Pixmap, x: i32, y: i32, active_h: i32) {
        let ah = active_h.clamp(1, self.h);
        let bytes = (self.w * ah * 4) as usize;
        let src = &pm.data()[..bytes];
        let dst = std::slice::from_raw_parts_mut(self.bits, bytes);
        copy_rgba_to_bgra(src, dst);
        let pt_dst = POINT { x, y };
        let size = SIZE { cx: self.w, cy: ah };
        let pt_src = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            None,
            Some(&pt_dst as *const POINT),
            Some(&size as *const SIZE),
            self.memdc,
            Some(&pt_src as *const POINT),
            COLORREF(0),
            Some(&blend as *const BLENDFUNCTION),
            ULW_ALPHA,
        );
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.memdc, self.old);
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.memdc);
        }
    }
}

// ---------------------------------------------------------------- monitors & power

#[derive(Clone)]
struct MonInfo {
    handle: HMONITOR,
    rect: RECT,
    primary: bool,
}

unsafe extern "system" fn enum_mon_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _lprc: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<MonInfo>);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        list.push(MonInfo {
            handle: hmon,
            rect: mi.rcMonitor,
            primary: (mi.dwFlags & MONITORINFOF_PRIMARY) != 0,
        });
    }
    TRUE
}

fn list_monitors() -> Vec<MonInfo> {
    let mut list: Vec<MonInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_mon_proc),
            LPARAM(&mut list as *mut _ as isize),
        );
    }
    list.sort_by_key(|m| (m.rect.left, m.rect.top));
    list
}

fn read_battery() -> Option<(u8, bool)> {
    unsafe {
        let mut st = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut st).is_err() {
            return None;
        }
        // 128 = no system battery (desktop), 255 = unknown
        if st.BatteryFlag == 128 || st.BatteryLifePercent == 255 {
            return None;
        }
        let charging = st.ACLineStatus == 1 || (st.BatteryFlag & 8) != 0;
        Some((st.BatteryLifePercent.min(100), charging))
    }
}

// ---------------------------------------------------------------- app state

struct App {
    hwnd: HWND,
    cfg: Config,
    scale: f32,
    win_x: i32,
    win_y: i32,
    monitor: RECT,
    monitor_idx: Option<usize>,
    pm: Pixmap,
    mask: Mask,
    surface: Option<Surface>,
    fonts: Fonts,

    theme: Theme,
    glow: Glow,
    tab: Tab,

    cur_w: f32,
    cur_h: f32,
    vel_w: f32,
    vel_h: f32,
    hi_res: bool,
    expanded: bool,
    pinned_open: bool,
    click_through: bool,
    hover_since: Option<Instant>,
    leave_since: Option<Instant>,
    hover_btn: Option<Btn>,
    hits: Vec<Hit>,
    needs_marquee: bool,
    marquee_start: Instant,

    hidden: bool,
    fs_now: bool,
    hide_fullscreen: bool,
    tuck_over_apps: bool,
    app_near_top: bool,
    peek_until: Option<Instant>,
    next_env_check: Instant,
    next_topmost: Instant,

    lyrics_on: Arc<AtomicBool>,
    show_lyrics: bool,
    last_lyric: Option<String>,
    last_pos_sec: u64,

    volume: Option<(f32, bool)>,
    vol_hud_until: Option<Instant>,
    next_vol_check: Instant,

    battery: Option<(u8, bool)>,
    next_bat_check: Instant,

    clips: Vec<String>,
    copied_idx: Option<(usize, Instant)>,

    shelf: Vec<ShelfItem>,
    shelf_copied: Option<(usize, Instant)>,

    media_shared: Arc<Mutex<MediaInfo>>,
    media_tx: Sender<MediaCmd>,
    media: MediaInfo,
    media_ver: u64,

    time: String,
    date: String,
    dirty: bool,
    interval: u32,
    last_tick: Instant,
    start: Instant,
}

impl App {
    fn new(
        hwnd: HWND,
        media_shared: Arc<Mutex<MediaInfo>>,
        media_tx: Sender<MediaCmd>,
        lyrics_on: Arc<AtomicBool>,
    ) -> Self {
        let now = Instant::now();
        let cfg = Config::load();
        let show_lyrics = load_bool("ShowLyrics", true);
        lyrics_on.store(show_lyrics, Ordering::Relaxed);
        Self {
            hwnd,
            cfg,
            scale: 1.0,
            win_x: 0,
            win_y: 0,
            monitor: RECT::default(),
            monitor_idx: load_u32("MonitorIndex").map(|v| v as usize),
            pm: Pixmap::new(1, 1).unwrap(),
            mask: Mask::new(1, 1).unwrap(),
            surface: None,
            fonts: Fonts::load(),
            theme: Theme::from_id(load_u32("Theme").unwrap_or(0)),
            glow: Glow::from_id(load_u32("Glow").unwrap_or(0)),
            tab: Tab::Media,
            cur_w: COMPACT_IDLE.0,
            cur_h: COMPACT_IDLE.1,
            vel_w: 0.0,
            vel_h: 0.0,
            hi_res: false,
            expanded: false,
            pinned_open: false,
            click_through: false,
            hover_since: None,
            leave_since: None,
            hover_btn: None,
            hits: Vec::new(),
            needs_marquee: false,
            marquee_start: now,
            hidden: false,
            fs_now: false,
            hide_fullscreen: load_bool("HideFullscreen", true),
            tuck_over_apps: load_bool("TuckOverApps", true),
            app_near_top: false,
            peek_until: None,
            next_env_check: now,
            next_topmost: now,
            lyrics_on,
            show_lyrics,
            last_lyric: None,
            last_pos_sec: u64::MAX,
            volume: audio::get(),
            vol_hud_until: None,
            next_vol_check: now + Duration::from_secs(2),
            battery: read_battery(),
            next_bat_check: now + Duration::from_secs(15),
            clips: Vec::new(),
            copied_idx: None,
            shelf: Vec::new(),
            shelf_copied: None,
            media_shared,
            media_tx,
            media: MediaInfo::default(),
            media_ver: u64::MAX,
            time: String::new(),
            date: String::new(),
            dirty: true,
            interval: 0,
            last_tick: now,
            start: now,
        }
    }

    fn reload_config(&mut self) {
        self.cfg = Config::load();
        self.relayout();
        self.peek_until = Some(Instant::now() + Duration::from_millis(2000));
        self.dirty = true;
    }

    fn selected_monitor_index(&self, monitors: &[MonInfo]) -> usize {
        if monitors.is_empty() {
            return 0;
        }
        match self.monitor_idx {
            Some(i) if i < monitors.len() => i,
            _ => monitors.iter().position(|m| m.primary).unwrap_or(0),
        }
    }

    /// Place the window at the top-center of the chosen monitor with space for outer glow.
    fn relayout(&mut self) {
        let monitors = list_monitors();
        unsafe {
            let (mon, rc) = if !monitors.is_empty() {
                let idx = self.selected_monitor_index(&monitors);
                (monitors[idx].handle, monitors[idx].rect)
            } else {
                let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let _ = GetMonitorInfoW(mon, &mut mi);
                (mon, mi.rcMonitor)
            };
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            self.scale = dx.max(96) as f32 / 96.0;

            let max_w = self.cfg.expanded_width.max(COMPACT_LYRIC.0);
            let max_h = self.cfg.expanded_height;
            let w = ((max_w + (EAR + GLOW_PAD) * 2.0) * self.scale).ceil() as i32;
            let h = ((max_h + GLOW_PAD + 4.0) * self.scale).ceil() as i32;
            self.monitor = rc;
            self.win_x = rc.left + (rc.right - rc.left - w) / 2;
            self.win_y = rc.top;
            self.pm = Pixmap::new(w as u32, h as u32).unwrap();
            self.mask = Mask::new(w as u32, h as u32).unwrap();
            self.surface = Surface::new(w, h);
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                self.win_x,
                self.win_y,
                w,
                h,
                SWP_NOACTIVATE,
            );
        }
        self.next_env_check = Instant::now();
        self.dirty = true;
    }

    fn set_click_through(&mut self, on: bool) {
        if on == self.click_through {
            return;
        }
        self.click_through = on;
        unsafe {
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            let next = if on {
                ex | WS_EX_TRANSPARENT.0
            } else {
                ex & !WS_EX_TRANSPARENT.0
            };
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, next as i32);
        }
    }

    fn set_hi_res(&mut self, on: bool) {
        if on != self.hi_res {
            self.hi_res = on;
            unsafe {
                if on {
                    timeBeginPeriod(1);
                } else {
                    timeEndPeriod(1);
                }
            }
        }
    }

    fn set_interval(&mut self, ms: u32) {
        if ms != self.interval {
            self.interval = ms;
            unsafe {
                SetTimer(self.hwnd, TIMER_ID, ms, None);
            }
        }
    }

    fn has_media(&self) -> bool {
        self.media.has_session && !self.media.title.is_empty()
    }

    fn active_lyric(&self) -> Option<&str> {
        if !self.show_lyrics || !self.has_media() {
            return None;
        }
        let l = self.media.lyrics.as_deref()?;
        lyrics::current_line(l, self.media.position_now())
    }

    fn compact_target(&self) -> (f32, f32) {
        if self.has_media() {
            if self.show_lyrics && self.media.playing && self.active_lyric().is_some() {
                COMPACT_LYRIC
            } else {
                COMPACT_MEDIA
            }
        } else {
            COMPACT_IDLE
        }
    }

    fn vol_hud_alpha(&self, now: Instant) -> f32 {
        match self.vol_hud_until {
            Some(until) if now < until => {
                let rem = until.duration_since(now).as_secs_f32();
                (rem / 0.35).clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }

    /// Strict pill-only hit test so the outer glow halo never blocks clicks.
    fn hit_test_window(&self, sx: i32, sy: i32) -> bool {
        let s = self.scale;
        let cx = self.win_x as f32 + (self.pm.width() as f32 / 2.0).round();
        let half_w = (self.cur_w / 2.0 + EAR) * s;
        let h = self.cur_h * s;
        let px = sx as f32;
        let py = sy as f32;
        px >= cx - half_w && px <= cx + half_w && py >= self.win_y as f32 && py <= self.win_y as f32 + h
    }

    fn on_clipboard(&mut self) {
        let Some(text) = clipboard::read_text() else {
            return;
        };
        if self.clips.first().is_some_and(|top| top == &text) {
            return;
        }
        self.clips.retain(|c| c != &text);
        self.clips.insert(0, text);
        self.clips.truncate(6);
        if self.expanded && self.tab == Tab::Clips {
            self.dirty = true;
        }
    }

    fn on_drop_files(&mut self, hdrop: HDROP) {
        unsafe {
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; (len + 1) as usize];
                let got = DragQueryFileW(hdrop, i, Some(&mut buf));
                if got > 0 {
                    let path = String::from_utf16_lossy(&buf[..got as usize]);
                    self.shelf.retain(|it| it.path != path);
                    self.shelf.insert(0, ShelfItem::from_path(path));
                }
            }
            DragFinish(hdrop);
        }
        self.shelf.truncate(6);
        self.tab = Tab::Shelf;
        self.expanded = true;
        self.pinned_open = true;
        self.set_click_through(false);
        self.dirty = true;
    }

    fn on_hotkey(&mut self, id: i32) {
        if self.hidden {
            return;
        }
        match id {
            HOTKEY_TOGGLE => {
                if self.expanded {
                    self.expanded = false;
                    self.pinned_open = false;
                } else {
                    self.expanded = true;
                    self.pinned_open = true;
                    if !self.has_media() {
                        self.volume = audio::get();
                    }
                    self.set_click_through(false);
                }
                self.dirty = true;
            }
            HOTKEY_CLIPS => {
                self.tab = Tab::Clips;
                self.expanded = true;
                self.pinned_open = true;
                self.set_click_through(false);
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.025);
        self.last_tick = now;

        let in_motion = self.vel_w.abs() > 0.1 || self.vel_h.abs() > 0.1;

        // ---- fullscreen & app-near-top detection (skip mid-animation)
        if !in_motion && now >= self.next_env_check {
            self.next_env_check = now + Duration::from_millis(400);
            let fs_active = unsafe { fullscreen_active(self.hwnd, &self.monitor) };
            self.fs_now = fs_active;
            let want_hide = self.hide_fullscreen && fs_active;
            if want_hide != self.hidden {
                self.hidden = want_hide;
                unsafe {
                    let _ = ShowWindow(
                        self.hwnd,
                        if want_hide {
                            SW_HIDE
                        } else {
                            SW_SHOWNOACTIVATE
                        },
                    );
                }
                if !want_hide {
                    self.expanded = false;
                    self.pinned_open = false;
                    self.dirty = true;
                }
            }
            if !self.hidden {
                let prev_near = self.app_near_top;
                self.app_near_top = self.tuck_over_apps
                    && !fs_active
                    && unsafe { app_near_top(self.hwnd, &self.monitor, self.scale) };
                if prev_near != self.app_near_top {
                    self.dirty = true;
                }
                if now >= self.next_topmost {
                    self.next_topmost = now + Duration::from_secs(2);
                    unsafe {
                        let _ = SetWindowPos(
                            self.hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
            }
        }
        if self.hidden {
            self.set_hi_res(false);
            self.set_interval(500);
            return;
        }

        // ---- media
        if let Ok(m) = self.media_shared.lock() {
            if m.version != self.media_ver {
                let prev_ver = self.media_ver;
                let prev_key = self.media.key.clone();
                self.media_ver = m.version;
                self.media = m.clone();
                if self.media.key != prev_key {
                    self.marquee_start = now;
                }
                if prev_ver != u64::MAX
                    && self.media.key != prev_key
                    && !self.media.title.is_empty()
                    && self.media.playing
                {
                    self.peek_until = Some(now + Duration::from_millis(3500));
                }
                self.dirty = true;
            }
        }

        // clear expired peek / volume HUD / copied badges
        if let Some(until) = self.peek_until {
            if now >= until {
                self.peek_until = None;
                self.dirty = true;
            }
        }
        let vol_hud = self.vol_hud_alpha(now);
        if let Some(until) = self.vol_hud_until {
            if now >= until {
                self.vol_hud_until = None;
                self.dirty = true;
            } else if vol_hud < 0.999 {
                self.dirty = true;
            }
        }
        if let Some((_, until)) = self.copied_idx {
            if now >= until {
                self.copied_idx = None;
                self.dirty = true;
            }
        }
        if let Some((_, until)) = self.shelf_copied {
            if now >= until {
                self.shelf_copied = None;
                self.dirty = true;
            }
        }
        let peeking = self.peek_until.is_some() || vol_hud > 0.0;

        // ---- clock
        let t = chrono::Local::now();
        let time = t.format("%H:%M").to_string();
        if time != self.time {
            self.time = time;
            self.date = t.format("%A %-d %B").to_string();
            self.dirty = true;
        }

        // ---- battery poll (every 15s)
        if now >= self.next_bat_check {
            self.next_bat_check = now + Duration::from_secs(15);
            let b = read_battery();
            if b != self.battery {
                self.battery = b;
                self.dirty = true;
            }
        }

        // ---- lyrics & progress second updates
        let cur_lyric = self.active_lyric().map(|s| s.to_string());
        if cur_lyric != self.last_lyric {
            self.last_lyric = cur_lyric;
            self.marquee_start = now;
            if self.show_lyrics && self.has_media() {
                self.dirty = true;
            }
        }
        if self.expanded && self.tab == Tab::Media && self.has_media() && self.media.playing {
            let psec = self.media.position_now() as u64;
            if psec != self.last_pos_sec {
                self.last_pos_sec = psec;
                self.dirty = true;
            }
        }

        // refresh system volume periodically only while expanded idle
        if self.expanded && self.tab == Tab::Media && !self.has_media() && now >= self.next_vol_check
        {
            self.next_vol_check = now + Duration::from_millis(1200);
            let v = audio::get();
            if v != self.volume {
                self.volume = v;
                self.dirty = true;
            }
        }

        // ---- hover & drag-over auto-open to File Shelf
        let fs_keep_playing = self.fs_now && !self.hide_fullscreen;
        let mut pt = POINT::default();
        let dragging = unsafe {
            let _ = GetCursorPos(&mut pt);
            (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0
        };
        let s = self.scale;
        let cx = self.win_x as f32 + (self.pm.width() as f32 / 2.0).round();
        let (px, py) = (pt.x as f32, pt.y as f32);
        let top = self.win_y as f32;
        let tucked_h = self.cfg.tucked_height;
        let is_tucked =
            !fs_keep_playing && self.tuck_over_apps && self.app_near_top && !self.expanded && !peeking;

        // If user drags a file toward the top-center edge, pop open straight to Shelf
        if dragging && !fs_keep_playing {
            let half = (self.cfg.expanded_width * 0.45) * s;
            if px >= cx - half && px <= cx + half && py >= top && py <= top + (22.0 * s).ceil() {
                if !self.expanded || self.tab != Tab::Shelf {
                    self.tab = Tab::Shelf;
                    self.expanded = true;
                    self.set_click_through(false);
                    self.dirty = true;
                }
            }
        }

        let over = if fs_keep_playing {
            false
        } else if is_tucked && self.cur_h <= tucked_h + 1.5 {
            let half = (TUCKED_W / 2.0 + 24.0) * s;
            let hot_h = (10.0 * s).ceil();
            px >= cx - half && px <= cx + half && py >= top && py <= top + hot_h
        } else {
            let (pw, ph) = (self.cur_w * s, self.cur_h * s);
            px >= cx - pw / 2.0 - EAR * s
                && px <= cx + pw / 2.0 + EAR * s
                && py >= top
                && py <= top + ph.max(4.0)
        };

        if over {
            self.leave_since = None;
            // Once the mouse actually enters a hotkey-opened notch, normal leave-to-close resumes.
            self.pinned_open = false;
            if !self.expanded {
                let since = *self.hover_since.get_or_insert(now);
                if now.duration_since(since) >= Duration::from_millis(self.cfg.hover_delay_ms) {
                    self.expanded = true;
                    if !self.has_media() {
                        self.volume = audio::get();
                    }
                    self.dirty = true;
                }
            }
        } else {
            self.hover_since = None;
            if self.expanded && !self.pinned_open {
                let since = *self.leave_since.get_or_insert(now);
                if now.duration_since(since) >= Duration::from_millis(self.cfg.leave_delay_ms) {
                    self.expanded = false;
                    self.leave_since = None;
                    self.dirty = true;
                }
            }
        }

        // click-through while tucked OR during fullscreen "Keep playing" mode
        let want_ct = fs_keep_playing
            || (!self.expanded
                && !peeking
                && self.tuck_over_apps
                && self.app_near_top
                && self.cur_h <= tucked_h + 1.5);
        self.set_click_through(want_ct);

        let (lx, ly) = (px - self.win_x as f32, py - self.win_y as f32);
        let hb = if over && self.expanded {
            hit_test(&self.hits, lx, ly).map(|(b, _)| b)
        } else {
            None
        };
        if hb != self.hover_btn {
            self.hover_btn = hb;
            self.dirty = true;
        }

        // ---- macOS Dynamic-Island fluid spring (2 substeps, tunable via config.toml)
        let target = if self.expanded {
            (self.cfg.expanded_width, self.cfg.expanded_height)
        } else if !fs_keep_playing && self.tuck_over_apps && self.app_near_top && !peeking {
            (TUCKED_W, tucked_h)
        } else {
            self.compact_target()
        };
        let (stiffness, damping) = if self.expanded {
            (self.cfg.spring_stiffness, self.cfg.spring_damping)
        } else {
            (self.cfg.spring_stiffness * 1.18, self.cfg.spring_damping * 1.27)
        };
        let settled = (target.0 - self.cur_w).abs() < 0.2
            && (target.1 - self.cur_h).abs() < 0.2
            && self.vel_w.abs() < 1.0
            && self.vel_h.abs() < 1.0;
        let animating = !settled;
        if animating {
            let sub_dt = dt * 0.5;
            for _ in 0..2 {
                let aw = (target.0 - self.cur_w) * stiffness - self.vel_w * damping;
                let ah = (target.1 - self.cur_h) * stiffness - self.vel_h * damping;
                self.vel_w += aw * sub_dt;
                self.cur_w = (self.cur_w + self.vel_w * sub_dt).max(TUCKED_W * 0.8);
                self.vel_h += ah * sub_dt;
                self.cur_h = (self.cur_h + self.vel_h * sub_dt).max(0.0);
            }
            self.dirty = true;
        } else if self.cur_w != target.0
            || self.cur_h != target.1
            || self.vel_w != 0.0
            || self.vel_h != 0.0
        {
            self.cur_w = target.0;
            self.cur_h = target.1;
            self.vel_w = 0.0;
            self.vel_h = 0.0;
            self.dirty = true;
        }

        let fully_tucked = !fs_keep_playing
            && self.tuck_over_apps
            && self.app_near_top
            && !self.expanded
            && !peeking
            && self.cur_h <= tucked_h + 1.5;
        let bars_animating = !fully_tucked && self.media.playing && self.has_media();
        let glow_animating = self.glow != Glow::Off && !fully_tucked;
        let marquee_animating = !fully_tucked && self.needs_marquee;
        if bars_animating || glow_animating || marquee_animating {
            self.dirty = true;
        }
        if self.dirty {
            self.render(now);
        }

        let hud_fading = vol_hud > 0.0 && vol_hud < 0.999;
        let fast = animating || hud_fading;
        self.set_hi_res(fast);
        let ms = if fast {
            8
        } else if glow_animating || marquee_animating {
            33
        } else if bars_animating {
            50
        } else {
            30
        };
        self.set_interval(ms);
    }

    fn render(&mut self, now: Instant) {
        self.dirty = false;
        let compact = self.compact_target();
        let tucked_h = self.cfg.tucked_height;
        let exp_h = self.cfg.expanded_height;
        let t = ((self.cur_h - compact.1) / (exp_h - compact.1).max(1.0)).clamp(0.0, 1.0);
        let tuck = ((compact.1 - self.cur_h) / (compact.1 - tucked_h).max(1.0)).clamp(0.0, 1.0);
        let elapsed = self.start.elapsed().as_secs_f32();
        let scene = Scene {
            s: self.scale,
            w: self.cur_w,
            h: self.cur_h,
            t,
            tuck,
            ear: EAR,
            theme: self.theme,
            glow: self.glow,
            custom_glow: self.cfg.custom_glow,
            glow_phase: elapsed * 1.1,
            marquee_s: self.marquee_start.elapsed().as_secs_f32(),
            tab: self.tab,
            time: &self.time,
            date: &self.date,
            media: &self.media,
            show_lyrics: self.show_lyrics,
            lyric_line: self.last_lyric.as_deref(),
            pos: self.media.position_now(),
            dur: self.media.duration,
            phase: elapsed * 3.2,
            hover: self.hover_btn,
            volume: self.volume,
            vol_hud: self.vol_hud_alpha(now),
            battery: self.battery,
            clips: &self.clips,
            copied_idx: self.copied_idx.map(|(i, _)| i),
            shelf: &self.shelf,
            shelf_copied: self.shelf_copied.map(|(i, _)| i),
        };
        let (hits, active_h, needs_marquee) =
            render::draw(&mut self.pm, &mut self.mask, &mut self.fonts, &scene);
        self.hits = hits;
        self.needs_marquee = needs_marquee;
        if let Some(surf) = &self.surface {
            unsafe { surf.present(self.hwnd, &self.pm, self.win_x, self.win_y, active_h) };
        }
    }

    fn click(&mut self, x: f32, y: f32) {
        if !self.expanded {
            self.expanded = true;
            if !self.has_media() {
                self.volume = audio::get();
            }
            self.dirty = true;
            return;
        }
        if let Some((b, rect)) = hit_test(&self.hits, x, y) {
            match b {
                Btn::TabMedia => self.tab = Tab::Media,
                Btn::TabClips => self.tab = Tab::Clips,
                Btn::TabShelf => self.tab = Tab::Shelf,
                Btn::Prev => {
                    let _ = self.media_tx.send(MediaCmd::Prev);
                }
                Btn::PlayPause => {
                    self.media.playing = !self.media.playing; // optimistic
                    let _ = self.media_tx.send(MediaCmd::PlayPause);
                }
                Btn::Next => {
                    let _ = self.media_tx.send(MediaCmd::Next);
                }
                Btn::Seek => {
                    if self.media.duration > 1.0 && rect[2] > rect[0] {
                        let frac = ((x - rect[0]) / (rect[2] - rect[0])).clamp(0.0, 1.0) as f64;
                        let target = frac * self.media.duration;
                        self.media.position = target;
                        self.media.pos_at = Some(Instant::now());
                        let _ = self.media_tx.send(MediaCmd::Seek(target));
                    }
                }
                Btn::Mute => {
                    if let Some(v) = audio::toggle_mute() {
                        self.volume = Some(v);
                        self.vol_hud_until = Some(Instant::now() + Duration::from_millis(1000));
                    }
                }
                Btn::VolBar => {
                    if rect[2] > rect[0] {
                        let frac = ((x - rect[0]) / (rect[2] - rect[0])).clamp(0.0, 1.0);
                        if let Some(v) = audio::set(frac) {
                            self.volume = Some(v);
                        }
                    }
                }
                Btn::Lock => unsafe {
                    let _ = LockWorkStation();
                },
                Btn::Clip(idx) => {
                    if let Some(text) = self.clips.get(idx).cloned() {
                        if clipboard::write_text(&text) {
                            self.copied_idx =
                                Some((idx, Instant::now() + Duration::from_millis(1200)));
                        }
                    }
                }
                Btn::ClipDel(idx) => {
                    if idx < self.clips.len() {
                        self.clips.remove(idx);
                        if let Some((c, _)) = self.copied_idx {
                            if c >= idx {
                                self.copied_idx = None;
                            }
                        }
                    }
                }
                Btn::Shelf(idx) => {
                    if let Some(item) = self.shelf.get(idx).cloned() {
                        if shelf::copy_file_to_clipboard(&item.path) {
                            self.shelf_copied =
                                Some((idx, Instant::now() + Duration::from_millis(1400)));
                        }
                    }
                }
                Btn::ShelfDel(idx) => {
                    if idx < self.shelf.len() {
                        self.shelf.remove(idx);
                        if let Some((c, _)) = self.shelf_copied {
                            if c >= idx {
                                self.shelf_copied = None;
                            }
                        }
                    }
                }
            }
            self.dirty = true;
        }
    }

    fn wheel(&mut self, delta: i16) {
        let step = if delta > 0 { 0.04 } else { -0.04 };
        if let Some(v) = audio::adjust(step) {
            self.volume = Some(v);
            self.vol_hud_until = Some(Instant::now() + Duration::from_millis(1400));
            self.dirty = true;
        }
    }
}

fn hit_test(hits: &[Hit], x: f32, y: f32) -> Option<Hit> {
    hits.iter()
        .find(|(_, r)| x >= r[0] && x <= r[2] && y >= r[1] && y <= r[3])
        .copied()
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

// ---------------------------------------------------------------- fullscreen & tuck detection

fn is_shell_class(class: &str) -> bool {
    matches!(
        class,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "#32768"
    )
}

unsafe fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut c_void,
        std::mem::size_of::<u32>() as u32,
    );
    hr.is_ok() && cloaked != 0
}

unsafe fn fullscreen_active(own: HWND, mon: &RECT) -> bool {
    if let Ok(state) = SHQueryUserNotificationState() {
        if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE {
            return true;
        }
    }
    let fg = GetForegroundWindow();
    if fg.is_invalid() || fg == own {
        return false;
    }
    let mut buf = [0u16; 64];
    let n = GetClassNameW(fg, &mut buf).max(0) as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    if is_shell_class(&class) {
        return false;
    }
    let mut rc = RECT::default();
    if GetWindowRect(fg, &mut rc).is_err() {
        return false;
    }
    let covers = rc.left <= mon.left
        && rc.top <= mon.top
        && rc.right >= mon.right
        && rc.bottom >= mon.bottom;
    if !covers {
        return false;
    }
    let style = GetWindowLongW(fg, GWL_STYLE) as u32;
    let has_caption = style & WS_CAPTION.0 == WS_CAPTION.0;
    !(IsZoomed(fg).as_bool() && has_caption)
}

struct TopCheck {
    own: HWND,
    zone_top: i32,
    zone_bottom: i32,
    zone_left: i32,
    zone_right: i32,
    found: bool,
}

unsafe extern "system" fn enum_top_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut TopCheck);
    if hwnd == ctx.own || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return TRUE;
    }
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex & WS_EX_TOOLWINDOW.0) != 0 {
        return TRUE;
    }
    if is_cloaked(hwnd) {
        return TRUE;
    }
    let mut buf = [0u16; 64];
    let n = GetClassNameW(hwnd, &mut buf).max(0) as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    if is_shell_class(&class) {
        return TRUE;
    }
    let mut rc = RECT::default();
    if GetWindowRect(hwnd, &mut rc).is_err() {
        return TRUE;
    }
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w < 200 || h < 100 {
        return TRUE;
    }
    let overlaps = rc.top <= ctx.zone_top
        && rc.bottom > ctx.zone_bottom
        && rc.left < ctx.zone_right
        && rc.right > ctx.zone_left;
    if overlaps {
        ctx.found = true;
        return FALSE;
    }
    TRUE
}

unsafe fn app_near_top(own: HWND, mon: &RECT, scale: f32) -> bool {
    let center_x = (mon.left + mon.right) / 2;
    let half = ((COMPACT_LYRIC.0 / 2.0 + 40.0) * scale) as i32;
    let mut ctx = TopCheck {
        own,
        zone_top: mon.top + (40.0 * scale) as i32,
        zone_bottom: mon.top + 16,
        zone_left: center_x - half,
        zone_right: center_x + half,
        found: false,
    };
    let _ = EnumWindows(Some(enum_top_proc), LPARAM(&mut ctx as *mut _ as isize));
    ctx.found
}

// ---------------------------------------------------------------- settings

fn autostart_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(APP_NAME))
        .is_ok()
}

fn set_autostart(on: bool) {
    if let Ok(k) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE) {
        if on {
            if let Ok(exe) = std::env::current_exe() {
                let _ = k.set_value(APP_NAME, &format!("\"{}\"", exe.display()));
            }
        } else {
            let _ = k.delete_value(APP_NAME);
        }
    }
}

fn load_bool(name: &str, default: bool) -> bool {
    load_u32(name).map(|v| v != 0).unwrap_or(default)
}

fn save_bool(name: &str, v: bool) {
    save_u32(name, v as u32);
}

fn load_u32(name: &str) -> Option<u32> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(APP_KEY)
        .and_then(|k| k.get_value::<u32, _>(name))
        .ok()
}

fn save_u32(name: &str, v: u32) {
    if let Ok((k, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(APP_KEY) {
        let _ = k.set_value(name, &v);
    }
}

// ---------------------------------------------------------------- tray

unsafe fn make_icon() -> HICON {
    let n = 32i32;
    let fallback = || LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
    let Some(mut pm) = Pixmap::new(n as u32, n as u32) else {
        return fallback();
    };
    render::draw_icon(&mut pm);

    let screen = GetDC(None);
    let bmi = bitmap_info(n, n);
    let mut bits: *mut c_void = std::ptr::null_mut();
    let color = match CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
        Ok(b) => b,
        Err(_) => {
            ReleaseDC(None, screen);
            return fallback();
        }
    };
    copy_rgba_to_bgra(
        pm.data(),
        std::slice::from_raw_parts_mut(bits as *mut u8, (n * n * 4) as usize),
    );
    let mask_bits = vec![0u8; (n * n / 8) as usize];
    let mask = CreateBitmap(n, n, 1, 1, Some(mask_bits.as_ptr() as *const c_void));
    let info = ICONINFO {
        fIcon: TRUE,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: color,
    };
    let icon = CreateIconIndirect(&info).unwrap_or_else(|_| fallback());
    let _ = DeleteObject(color);
    let _ = DeleteObject(mask);
    ReleaseDC(None, screen);
    icon
}

unsafe fn tray(hwnd: HWND, op: NOTIFY_ICON_MESSAGE) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: TRAY_ICON.with(|c| c.get()),
        ..Default::default()
    };
    let tip: Vec<u16> = APP_NAME.encode_utf16().collect();
    nid.szTip[..tip.len()].copy_from_slice(&tip);
    let _ = Shell_NotifyIconW(op, &nid);
}

unsafe fn show_menu(hwnd: HWND) {
    let autostart = autostart_enabled();
    let (hide_fs, tuck, show_lyrics, cur_theme, cur_glow, sel_mon) = with_app(|a| {
        let mons = list_monitors();
        (
            a.hide_fullscreen,
            a.tuck_over_apps,
            a.show_lyrics,
            a.theme,
            a.glow,
            a.selected_monitor_index(&mons),
        )
    })
    .unwrap_or((true, true, true, Theme::Obsidian, Glow::Aurora, 0));

    let Ok(menu) = CreatePopupMenu() else { return };
    let check = |on: bool| {
        if on {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING | MF_UNCHECKED
        }
    };
    let _ = AppendMenuW(menu, check(tuck), ID_TUCK, w!("Tuck away over apps"));
    let _ = AppendMenuW(menu, check(show_lyrics), ID_LYRICS, w!("Show live lyrics"));
    let _ = AppendMenuW(
        menu,
        check(hide_fs),
        ID_HIDEFS,
        w!("Hide in fullscreen games/videos"),
    );

    if let Ok(tsub) = CreatePopupMenu() {
        for theme in Theme::ALL {
            let wide = HSTRING::from(theme.name());
            let _ = AppendMenuW(
                tsub,
                check(theme == cur_theme),
                ID_THEME_BASE + theme.id() as usize,
                &wide,
            );
        }
        let _ = AppendMenuW(menu, MF_POPUP, tsub.0 as usize, w!("Theme"));
    }

    if let Ok(gsub) = CreatePopupMenu() {
        for glow in Glow::ALL {
            let wide = HSTRING::from(glow.name());
            let _ = AppendMenuW(
                gsub,
                check(glow == cur_glow),
                ID_GLOW_BASE + glow.id() as usize,
                &wide,
            );
        }
        let _ = AppendMenuW(menu, MF_POPUP, gsub.0 as usize, w!("Glow Edge"));
    }

    let monitors = list_monitors();
    if monitors.len() > 1 {
        if let Ok(sub) = CreatePopupMenu() {
            for (i, m) in monitors.iter().enumerate() {
                let label = if m.primary {
                    format!("Monitor {} (Primary)", i + 1)
                } else {
                    format!("Monitor {}", i + 1)
                };
                let wide = HSTRING::from(label);
                let _ = AppendMenuW(sub, check(i == sel_mon), ID_MON_BASE + i, &wide);
            }
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Monitor"));
        }
    }

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, ID_OPEN_CFG, w!("Open Config (config.toml)"));
    let _ = AppendMenuW(menu, MF_STRING, ID_RELOAD_CFG, w!("Reload Config"));
    let _ = AppendMenuW(menu, check(autostart), ID_AUTOSTART, w!("Start with Windows"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, w!("Quit NotchBar"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    let _ = DestroyMenu(menu);
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));

    let id = cmd.0 as usize;
    match id {
        ID_AUTOSTART => set_autostart(!autostart),
        ID_OPEN_CFG => config::open_in_editor(),
        ID_RELOAD_CFG => {
            with_app(|a| a.reload_config());
        }
        ID_TUCK => {
            save_bool("TuckOverApps", !tuck);
            with_app(|a| {
                a.tuck_over_apps = !tuck;
                a.next_env_check = Instant::now();
                a.dirty = true;
            });
        }
        ID_LYRICS => {
            let next = !show_lyrics;
            save_bool("ShowLyrics", next);
            with_app(|a| {
                a.show_lyrics = next;
                a.lyrics_on.store(next, Ordering::Relaxed);
                a.last_lyric = None;
                a.dirty = true;
            });
        }
        ID_HIDEFS => {
            save_bool("HideFullscreen", !hide_fs);
            with_app(|a| {
                a.hide_fullscreen = !hide_fs;
                a.next_env_check = Instant::now();
            });
        }
        ID_QUIT => {
            let _ = DestroyWindow(hwnd);
        }
        i if i >= ID_THEME_BASE && i < ID_THEME_BASE + Theme::ALL.len() => {
            let tid = (i - ID_THEME_BASE) as u32;
            save_u32("Theme", tid);
            with_app(|a| {
                a.theme = Theme::from_id(tid);
                a.peek_until = Some(Instant::now() + Duration::from_millis(2500));
                a.dirty = true;
            });
        }
        i if i >= ID_GLOW_BASE && i < ID_GLOW_BASE + Glow::ALL.len() => {
            let gid = (i - ID_GLOW_BASE) as u32;
            save_u32("Glow", gid);
            with_app(|a| {
                a.glow = Glow::from_id(gid);
                a.peek_until = Some(Instant::now() + Duration::from_millis(2500));
                a.dirty = true;
            });
        }
        i if i >= ID_MON_BASE && i < ID_MON_BASE + monitors.len() => {
            let idx = i - ID_MON_BASE;
            save_u32("MonitorIndex", idx as u32);
            with_app(|a| {
                a.monitor_idx = Some(idx);
                a.relayout();
            });
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- window proc

fn lparam_xy(lp: LPARAM) -> (i16, i16) {
    let x = (lp.0 & 0xffff) as u16 as i16;
    let y = ((lp.0 >> 16) & 0xffff) as u16 as i16;
    (x, y)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TIMER => {
                with_app(|a| a.tick());
                LRESULT(0)
            }
            WM_CLIPBOARDUPDATE_MSG => {
                with_app(|a| a.on_clipboard());
                LRESULT(0)
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wp.0 as *mut c_void);
                with_app(|a| a.on_drop_files(hdrop));
                LRESULT(0)
            }
            WM_HOTKEY => {
                with_app(|a| a.on_hotkey(wp.0 as i32));
                LRESULT(0)
            }
            WM_NCHITTEST => {
                let (sx, sy) = lparam_xy(lp);
                let hit = with_app(|a| a.hit_test_window(sx as i32, sy as i32)).unwrap_or(false);
                if hit {
                    LRESULT(HTCLIENT as isize)
                } else {
                    LRESULT(HTTRANSPARENT as isize)
                }
            }
            WM_MOUSEACTIVATE => LRESULT(3), // MA_NOACTIVATE: never steal focus
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lp);
                with_app(|a| a.click(x as f32, y as f32));
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as u16) as i16;
                with_app(|a| a.wheel(delta));
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                show_menu(hwnd);
                LRESULT(0)
            }
            WM_TRAY => {
                let ev = (lp.0 as u32) & 0xffff;
                if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP || ev == WM_CONTEXTMENU {
                    show_menu(hwnd);
                }
                LRESULT(0)
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                with_app(|a| a.relayout());
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = UnregisterHotKey(hwnd, HOTKEY_TOGGLE);
                let _ = UnregisterHotKey(hwnd, HOTKEY_CLIPS);
                let _ = RemoveClipboardFormatListener(hwnd);
                with_app(|a| a.set_hi_res(false));
                tray(hwnd, NIM_DELETE);
                PostQuitMessage(0);
                LRESULT(0)
            }
            m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                tray(hwnd, NIM_ADD);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

// ---------------------------------------------------------------- main

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        audio::init();

        // single instance
        let _mutex = CreateMutexW(None, TRUE, w!("Local\\NotchBarSingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }

        let instance = GetModuleHandleW(None).expect("module handle");
        let class = w!("NotchBarWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("NotchBar"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            instance,
            None,
        )
        .expect("create window");

        let _ = AddClipboardFormatListener(hwnd);
        DragAcceptFiles(hwnd, true);
        let _ = RegisterHotKey(hwnd, HOTKEY_TOGGLE, MOD_ALT | MOD_NOREPEAT, b'N' as u32);
        let _ = RegisterHotKey(
            hwnd,
            HOTKEY_CLIPS,
            MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
            b'V' as u32,
        );

        TASKBAR_CREATED.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );

        let (tx, rx) = channel();
        let shared = Arc::new(Mutex::new(MediaInfo::default()));
        let lyrics_on = Arc::new(AtomicBool::new(load_bool("ShowLyrics", true)));
        media::spawn(shared.clone(), rx, lyrics_on.clone());

        let mut app = App::new(hwnd, shared, tx, lyrics_on);
        app.relayout();
        app.tick();
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        APP.with(|a| *a.borrow_mut() = Some(app));

        TRAY_ICON.with(|c| c.set(make_icon()));
        tray(hwnd, NIM_ADD);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
