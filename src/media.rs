//! Background thread that talks to Windows' "Now Playing" API
//! (GlobalSystemMediaTransportControls) — works with Spotify, browsers,
//! YouTube, Apple Music, VLC, etc.
//! Picks the best active session across all media apps, falls back to Spotify's
//! window title when its SMTC session is disabled (sending WM_APPCOMMAND directly
//! to Spotify's HWND so it never hijacks a browser tab, keeping Spotify sticky when
//! paused, and tracking elapsed time for live lyrics), and fetches cover art online
//! via Deezer/iTunes when a player doesn't provide a thumbnail.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::PWSTR;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Props,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{Buffer, DataReader, InputStreamOptions};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, WPARAM};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, PostMessageW,
};

use crate::artwork::{self, MediaArt};
use crate::lyrics::{self, Lyrics};

const WM_APPCOMMAND: u32 = 0x0319;
const APPCOMMAND_MEDIA_NEXTTRACK: isize = 11;
const APPCOMMAND_MEDIA_PREVIOUSTRACK: isize = 12;
const APPCOMMAND_MEDIA_PLAY_PAUSE: isize = 14;

#[derive(Clone, Default)]
pub struct MediaInfo {
    pub has_session: bool,
    pub key: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub art: Option<Arc<MediaArt>>,
    pub accent: Option<(u8, u8, u8)>,
    /// seconds
    pub duration: f64,
    /// seconds, measured at `pos_at`
    pub position: f64,
    pub pos_at: Option<Instant>,
    pub lyrics: Option<Arc<Lyrics>>,
    pub version: u64,
}

impl MediaInfo {
    pub fn position_now(&self) -> f64 {
        let mut p = self.position;
        if self.playing {
            if let Some(at) = self.pos_at {
                p += at.elapsed().as_secs_f64();
            }
        }
        if self.duration > 0.0 {
            p = p.min(self.duration);
        }
        p.max(0.0)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum MediaCmd {
    PlayPause,
    Next,
    Prev,
    /// seek to seconds
    Seek(f64),
}

enum LyricState {
    Pending,
    Missing,
    Found(Arc<Lyrics>),
}

enum ArtState {
    Pending,
    Missing,
    Found(Arc<MediaArt>),
}

fn filetime_now() -> i64 {
    let ft = unsafe { GetSystemTimeAsFileTime() };
    ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64
}

fn is_music_app(id_lower: &str) -> bool {
    const APPS: &[&str] = &[
        "spotify",
        "applemusic",
        "tidal",
        "foobar",
        "musicbee",
        "vlc",
        "aimp",
        "itunes",
    ];
    APPS.iter().any(|a| id_lower.contains(a))
}

fn pick_session(manager: &Manager) -> Result<Option<(Session, bool)>, ()> {
    let sessions = manager.GetSessions().map_err(|_| ())?;
    let current_id = manager
        .GetCurrentSession()
        .ok()
        .and_then(|s| s.SourceAppUserModelId().ok())
        .map(|h| h.to_string().to_lowercase());

    let mut best: Option<(i32, Session, bool)> = None;
    for s in &sessions {
        let is_playing = s
            .GetPlaybackInfo()
            .and_then(|i| i.PlaybackStatus())
            .map(|st| st == Status::Playing)
            .unwrap_or(false);
        let id = s
            .SourceAppUserModelId()
            .map(|h| h.to_string().to_lowercase())
            .unwrap_or_default();

        let mut score = 0i32;
        if is_playing {
            score += 100;
        }
        if is_music_app(&id) {
            score += 25;
        }
        if current_id.as_deref() == Some(id.as_str()) {
            score += 10;
        }

        if best.as_ref().is_none_or(|(bs, _, _)| score > *bs) {
            best = Some((score, s, is_playing));
        }
    }
    Ok(best.map(|(_, s, playing)| (s, playing)))
}

struct SpotifySearch {
    playing: Option<(HWND, (String, String))>,
    paused_hwnd: Option<HWND>,
}

unsafe fn is_spotify_hwnd(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return false;
    }
    let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return false;
    };
    let mut path_buf = [0u16; 512];
    let mut len = path_buf.len() as u32;
    let ok = QueryFullProcessImageNameW(
        proc_h,
        PROCESS_NAME_WIN32,
        PWSTR(path_buf.as_mut_ptr()),
        &mut len,
    )
    .is_ok();
    let _ = CloseHandle(proc_h);
    if !ok || len == 0 {
        return false;
    }
    let path = String::from_utf16_lossy(&path_buf[..len as usize]).to_lowercase();
    path.ends_with("\\spotify.exe")
}

unsafe extern "system" fn enum_spotify_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut SpotifySearch);
    let mut title_buf = [0u16; 512];
    let n = GetWindowTextW(hwnd, &mut title_buf);
    if n <= 0 {
        return BOOL(1);
    }
    let text = String::from_utf16_lossy(&title_buf[..n as usize]);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return BOOL(1);
    }
    let is_idle_title = trimmed.eq_ignore_ascii_case("Spotify")
        || trimmed.eq_ignore_ascii_case("Spotify Free")
        || trimmed.eq_ignore_ascii_case("Spotify Premium");

    if is_idle_title {
        if ctx.paused_hwnd.is_none() && is_spotify_hwnd(hwnd) {
            ctx.paused_hwnd = Some(hwnd);
        }
        return BOOL(1);
    }
    if trimmed.contains(" - ") && is_spotify_hwnd(hwnd) {
        if let Some((artist, title)) = trimmed.split_once(" - ") {
            let artist = artist.trim();
            let title = title.trim();
            if !artist.is_empty() && !title.is_empty() {
                ctx.playing = Some((hwnd, (artist.to_string(), title.to_string())));
                return BOOL(0);
            }
        }
    }
    BOOL(1)
}

/// Returns `Some((hwnd, Some((artist, title))))` if Spotify is playing,
/// `Some((hwnd, None))` if Spotify is open & paused, or `None` if closed.
fn spotify_window_state() -> Option<(HWND, Option<(String, String)>)> {
    let mut ctx = SpotifySearch {
        playing: None,
        paused_hwnd: None,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_spotify_proc), LPARAM(&mut ctx as *mut _ as isize));
    }
    if let Some((hwnd, track)) = ctx.playing {
        Some((hwnd, Some(track)))
    } else {
        ctx.paused_hwnd.map(|hwnd| (hwnd, None))
    }
}

/// Send Play/Pause/Next/Prev directly to Spotify's window so Windows never routes it to a browser tab.
fn send_spotify_cmd(hwnd: HWND, cmd: MediaCmd) {
    let appcmd = match cmd {
        MediaCmd::PlayPause => APPCOMMAND_MEDIA_PLAY_PAUSE,
        MediaCmd::Next => APPCOMMAND_MEDIA_NEXTTRACK,
        MediaCmd::Prev => APPCOMMAND_MEDIA_PREVIOUSTRACK,
        MediaCmd::Seek(_) => return,
    };
    unsafe {
        let _ = PostMessageW(hwnd, WM_APPCOMMAND, WPARAM(0), LPARAM(appcmd << 16));
    }
}

fn maybe_fetch_lyrics(
    lyrics_on: &AtomicBool,
    store: &Arc<Mutex<HashMap<String, LyricState>>>,
    next: &mut MediaInfo,
    key_polls: u32,
) {
    if !lyrics_on.load(Ordering::Relaxed) || next.title.is_empty() {
        return;
    }
    let mut st = store.lock().unwrap();
    match st.get(&next.key) {
        Some(LyricState::Found(l)) => next.lyrics = Some(l.clone()),
        Some(_) => {}
        None if next.duration > 0.0 || key_polls >= 3 => {
            st.insert(next.key.clone(), LyricState::Pending);
            let (key, title, artist, dur) = (
                next.key.clone(),
                next.title.clone(),
                next.artist.clone(),
                next.duration,
            );
            let store = store.clone();
            let _ = std::thread::Builder::new().name("lyrics".into()).spawn(move || {
                let res = lyrics::fetch(&title, &artist, dur);
                let state = match res {
                    Some(l) => LyricState::Found(Arc::new(l)),
                    None => LyricState::Missing,
                };
                store.lock().unwrap().insert(key, state);
            });
        }
        None => {}
    }
}

fn maybe_fetch_online_art(
    art_store: &Arc<Mutex<HashMap<String, ArtState>>>,
    next: &mut MediaInfo,
) {
    if next.title.is_empty() || next.art.is_some() {
        return;
    }
    let mut st = art_store.lock().unwrap();
    match st.get(&next.key) {
        Some(ArtState::Found(a)) => {
            next.accent = Some(a.accent);
            next.art = Some(a.clone());
        }
        Some(_) => {}
        None => {
            st.insert(next.key.clone(), ArtState::Pending);
            let (key, title, artist) = (next.key.clone(), next.title.clone(), next.artist.clone());
            let art_store = art_store.clone();
            let _ = std::thread::Builder::new().name("artwork".into()).spawn(move || {
                let state = match artwork::fetch_online(&title, &artist) {
                    Some(a) => ArtState::Found(Arc::new(a)),
                    None => ArtState::Missing,
                };
                art_store.lock().unwrap().insert(key, state);
            });
        }
    }
}

pub fn spawn(shared: Arc<Mutex<MediaInfo>>, rx: Receiver<MediaCmd>, lyrics_on: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new().name("media".into()).spawn(move || {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let mut manager: Option<Manager> = None;
        let mut art_key = String::new();
        let mut art: Option<Arc<MediaArt>> = None;
        let mut version = 0u64;
        let mut key_polls = 0u32;

        // Sticky Spotify window-title fallback state
        let mut using_fallback = false;
        let mut spotify_hwnd: Option<HWND> = None;
        let mut last_spotify: Option<(String, String)> = None;
        let mut fb_key = String::new();
        let mut fb_pos = 0.0f64;
        let mut fb_pos_at: Option<Instant> = None;

        let store: Arc<Mutex<HashMap<String, LyricState>>> = Arc::new(Mutex::new(HashMap::new()));
        let art_store: Arc<Mutex<HashMap<String, ArtState>>> = Arc::new(Mutex::new(HashMap::new()));

        loop {
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(cmd) => {
                    let smtc = manager
                        .as_ref()
                        .and_then(|m| pick_session(m).ok().flatten());
                    if using_fallback {
                        if let Some(hwnd) = spotify_hwnd {
                            send_spotify_cmd(hwnd, cmd);
                        }
                    } else if let Some((s, _)) = smtc {
                        let _ = run(&s, cmd);
                    }
                    std::thread::sleep(Duration::from_millis(120));
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }

            if manager.is_none() {
                manager = Manager::RequestAsync().and_then(|op| op.get()).ok();
            }

            let picked = match manager.as_ref() {
                Some(m) => match pick_session(m) {
                    Ok(p) => p,
                    Err(()) => {
                        manager = None;
                        None
                    }
                },
                None => None,
            };

            let mut next = MediaInfo::default();
            let smtc_playing = matches!(&picked, Some((_, true)));

            if !smtc_playing {
                match spotify_window_state() {
                    Some((hwnd, Some((artist, title)))) => {
                        // Spotify is actively playing
                        spotify_hwnd = Some(hwnd);
                        last_spotify = Some((artist.clone(), title.clone()));
                        using_fallback = true;
                        next.has_session = true;
                        next.playing = true;
                        next.artist = artist;
                        next.title = title;
                        next.key = format!("spotify\u{1}{}\u{1}{}", next.title, next.artist);
                        if next.key != fb_key {
                            fb_key = next.key.clone();
                            fb_pos = 0.0;
                            fb_pos_at = Some(Instant::now());
                            key_polls = 0;
                        } else if fb_pos_at.is_none() {
                            fb_pos_at = Some(Instant::now());
                        }
                        next.position = fb_pos;
                        next.pos_at = fb_pos_at;
                        key_polls += 1;
                        maybe_fetch_online_art(&art_store, &mut next);
                        maybe_fetch_lyrics(&lyrics_on, &store, &mut next, key_polls);
                    }
                    Some((hwnd, None)) if last_spotify.is_some() => {
                        // Spotify is open & paused — keep it sticky so we never jump to a paused browser tab
                        spotify_hwnd = Some(hwnd);
                        using_fallback = true;
                        if let Some(at) = fb_pos_at.take() {
                            fb_pos += at.elapsed().as_secs_f64();
                        }
                        let (artist, title) = last_spotify.clone().unwrap();
                        next.has_session = true;
                        next.playing = false;
                        next.artist = artist;
                        next.title = title;
                        next.key = format!("spotify\u{1}{}\u{1}{}", next.title, next.artist);
                        next.position = fb_pos;
                        next.pos_at = None;
                        maybe_fetch_online_art(&art_store, &mut next);
                        maybe_fetch_lyrics(&lyrics_on, &store, &mut next, key_polls);
                    }
                    Some((hwnd, None)) => {
                        spotify_hwnd = Some(hwnd);
                        using_fallback = false;
                    }
                    None => {
                        spotify_hwnd = None;
                        last_spotify = None;
                        fb_pos = 0.0;
                        fb_pos_at = None;
                        fb_key.clear();
                        using_fallback = false;
                    }
                }
            } else {
                using_fallback = false;
            }

            if !using_fallback {
                if let Some((session, is_playing)) = picked {
                    next.has_session = true;
                    next.playing = is_playing;
                    if let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|op| op.get()) {
                        next.title = props.Title().map(|h| h.to_string()).unwrap_or_default();
                        next.artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
                        next.key = format!("{}\u{1}{}", next.title, next.artist);
                        if next.key != art_key || art.is_none() {
                            if next.key != art_key {
                                key_polls = 0;
                            }
                            art_key = next.key.clone();
                            art = load_art(&props).ok().map(Arc::new);
                        }
                        if let Some(a) = &art {
                            next.accent = Some(a.accent);
                            next.art = Some(a.clone());
                        }
                    }

                    if let Ok(tl) = session.GetTimelineProperties() {
                        let start = tl.StartTime().map(|d| d.Duration).unwrap_or(0);
                        let end = tl.EndTime().map(|d| d.Duration).unwrap_or(0);
                        let pos = tl.Position().map(|d| d.Duration).unwrap_or(0);
                        let upd = tl.LastUpdatedTime().map(|d| d.UniversalTime).unwrap_or(0);
                        next.duration = ((end - start) as f64 / 1e7).max(0.0);
                        let mut p = (pos - start) as f64 / 1e7;
                        if next.playing && upd > 0 {
                            let d = (filetime_now() - upd) as f64 / 1e7;
                            if d > 0.0 && d < 6.0 * 3600.0 {
                                p += d;
                            }
                        }
                        if next.duration > 0.0 {
                            p = p.min(next.duration);
                        }
                        next.position = p.max(0.0);
                        next.pos_at = Some(Instant::now());
                    }

                    key_polls += 1;
                    if next.art.is_none() && key_polls >= 2 {
                        maybe_fetch_online_art(&art_store, &mut next);
                    }
                    maybe_fetch_lyrics(&lyrics_on, &store, &mut next, key_polls);
                }
            }

            let mut cur = match shared.lock() {
                Ok(c) => c,
                Err(_) => break,
            };
            let seeked = !using_fallback && (cur.position_now() - next.position).abs() > 2.0;
            let changed = cur.has_session != next.has_session
                || cur.key != next.key
                || cur.playing != next.playing
                || (cur.duration - next.duration).abs() > 0.5
                || seeked
                || !same_ptr(&cur.art, &next.art)
                || !same_ptr(&cur.lyrics, &next.lyrics);
            if changed {
                version += 1;
                next.version = version;
                *cur = next;
            }
        }
    });
}

fn same_ptr<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

fn run(s: &Session, cmd: MediaCmd) -> windows::core::Result<bool> {
    match cmd {
        MediaCmd::PlayPause => s.TryTogglePlayPauseAsync()?.get(),
        MediaCmd::Next => s.TrySkipNextAsync()?.get(),
        MediaCmd::Prev => s.TrySkipPreviousAsync()?.get(),
        MediaCmd::Seek(secs) => {
            let start = s.GetTimelineProperties()?.StartTime()?.Duration;
            s.TryChangePlaybackPositionAsync(start + (secs * 1e7) as i64)?.get()
        }
    }
}

fn load_art(props: &Props) -> windows::core::Result<MediaArt> {
    let fail = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);

    let stream = props.Thumbnail()?.OpenReadAsync()?.get()?;
    let size = stream.Size()? as u32;
    if size == 0 {
        return Err(fail());
    }
    let buffer = Buffer::Create(size)?;
    let result = stream.ReadAsync(&buffer, size, InputStreamOptions::None)?.get()?;
    let len = result.Length()?;
    let reader = DataReader::FromBuffer(&result)?;
    let mut bytes = vec![0u8; len as usize];
    reader.ReadBytes(&mut bytes)?;

    artwork::from_bytes(&bytes).ok_or_else(fail)
}
