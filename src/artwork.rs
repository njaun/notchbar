//! High-resolution album art mipmaps and online cover-art fallback
//! (Deezer Search API primary, iTunes Search API fallback — no API keys required).

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use image::imageops::FilterType;
use image::RgbaImage;
use serde_json::Value;
use tiny_skia::{Pixmap, PremultipliedColorU8};

use crate::lyrics;

pub struct MediaArt {
    /// 192x192 premultiplied pixmap for expanded view (crisp up to 200% DPI).
    pub lg: Pixmap,
    /// 48x48 pre-filtered premultiplied pixmap for compact pill.
    pub sm: Pixmap,
    pub accent: (u8, u8, u8),
}

fn rgba_to_pixmap(img: &RgbaImage) -> Option<Pixmap> {
    let (w, h) = img.dimensions();
    let mut pm = Pixmap::new(w, h)?;
    for (dst, px) in pm.pixels_mut().iter_mut().zip(img.pixels()) {
        let [r, g, b, a] = px.0;
        let pm_ = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
        if let Some(c) = PremultipliedColorU8::from_rgba(pm_(r), pm_(g), pm_(b), a) {
            *dst = c;
        }
    }
    Some(pm)
}

/// Vibrant-ish average color of the artwork.
fn accent_of(img: &RgbaImage) -> (u8, u8, u8) {
    let (mut r, mut g, mut b, mut wsum) = (0f32, 0f32, 0f32, 0f32);
    for p in img.pixels() {
        let [pr, pg, pb, pa] = p.0;
        if pa < 128 {
            continue;
        }
        let (fr, fg, fb) = (pr as f32, pg as f32, pb as f32);
        let mx = fr.max(fg).max(fb);
        let mn = fr.min(fg).min(fb);
        let sat = if mx > 0.0 { (mx - mn) / mx } else { 0.0 };
        let w = sat * sat * (mx / 255.0) + 0.02;
        r += fr * w;
        g += fg * w;
        b += fb * w;
        wsum += w;
    }
    if wsum <= 0.0 {
        return (235, 235, 240);
    }
    let (r, g, b) = (r / wsum, g / wsum, b / wsum);
    let k = 235.0 / r.max(g).max(b).max(1.0);
    let mean = (r + g + b) * k / 3.0;
    let boost = |c: f32| (mean + (c * k - mean) * 1.25).clamp(70.0, 255.0) as u8;
    (boost(r), boost(g), boost(b))
}

pub fn from_bytes(bytes: &[u8]) -> Option<MediaArt> {
    let decoded = image::load_from_memory(bytes).ok()?;
    let (w, h) = (decoded.width(), decoded.height());
    let side = w.min(h);
    if side == 0 {
        return None;
    }
    let sq = decoded.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let lg_img = sq.resize_exact(192, 192, FilterType::Lanczos3).to_rgba8();
    let sm_img = sq.resize_exact(48, 48, FilterType::Lanczos3).to_rgba8();
    let accent = accent_of(&sm_img);
    Some(MediaArt {
        lg: rgba_to_pixmap(&lg_img)?,
        sm: rgba_to_pixmap(&sm_img)?,
        accent,
    })
}

fn download_art(agent: &ureq::Agent, url: &str) -> Option<MediaArt> {
    let mut bytes = Vec::with_capacity(32 * 1024);
    agent
        .get(url)
        .call()
        .ok()?
        .into_reader()
        .take(2 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    from_bytes(&bytes)
}

fn fetch_deezer(agent: &ureq::Agent, term: &str) -> Option<MediaArt> {
    let body = agent
        .get("https://api.deezer.com/search")
        .query("q", term)
        .query("limit", "3")
        .call()
        .ok()?
        .into_string()
        .ok()?;
    let v: Value = serde_json::from_str(&body).ok()?;
    let album = v.get("data")?.as_array()?.first()?.get("album")?;
    let url = album
        .get("cover_medium")
        .or_else(|| album.get("cover_big"))
        .or_else(|| album.get("cover"))?
        .as_str()?;
    download_art(agent, url)
}

fn fetch_itunes(agent: &ureq::Agent, term: &str) -> Option<MediaArt> {
    let body = agent
        .get("https://itunes.apple.com/search")
        .query("term", term)
        .query("media", "music")
        .query("limit", "3")
        .call()
        .ok()?
        .into_string()
        .ok()?;
    let v: Value = serde_json::from_str(&body).ok()?;
    let url100 = v
        .get("results")?
        .as_array()?
        .first()?
        .get("artworkUrl100")?
        .as_str()?;
    let url300 = url100.replace("100x100bb", "300x300bb");
    download_art(agent, &url300)
}

/// Shared HTTPS agent configured with native-tls (ureq 2.x disables default TLS without `rustls`).
pub fn https_agent(timeout_secs: u64) -> Option<ureq::Agent> {
    let tls = Arc::new(native_tls::TlsConnector::new().ok()?);
    Some(
        ureq::AgentBuilder::new()
            .tls_connector(tls)
            .timeout(Duration::from_secs(timeout_secs))
            .user_agent("NotchBar/0.4 (desktop notch)")
            .build(),
    )
}

/// Look up album cover art via Deezer first, falling back to iTunes Search API.
pub fn fetch_online(title: &str, artist: &str) -> Option<MediaArt> {
    let (t, a) = lyrics::clean(title, artist);
    if t.is_empty() {
        return None;
    }
    let term = if a.is_empty() {
        t
    } else {
        format!("{a} {t}")
    };
    let agent = https_agent(6)?;

    fetch_deezer(&agent, &term).or_else(|| fetch_itunes(&agent, &term))
}
