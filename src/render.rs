//! CPU rendering of the notch (tiny-skia for shapes, fontdue for text).
//! HiDPI-crisp with animated glowing edge, marquee scrolling, frosted micro-grain,
//! smoothstep crossfades, gamma-corrected text, and Lanczos3 mipmapped album art.

use std::cell::OnceCell;
use std::collections::HashMap;

use fontdue::{Font, FontSettings, Metrics};
use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LineCap, LinearGradient, Mask, Paint, Path,
    PathBuilder, Pattern, Pixmap, Point, SpreadMode, Stroke, Transform,
};

use crate::artwork::MediaArt;
use crate::media::MediaInfo;
use crate::shelf::ShelfItem;

const K: f32 = 0.552_284_8; // cubic-bezier circle constant
pub const GLOW_PAD: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Theme {
    #[default]
    Obsidian,
    Frosted,
    NeonRain,
    PinkSunset,
    DeepSpace,
}

impl Theme {
    pub const ALL: [Theme; 5] = [
        Theme::Obsidian,
        Theme::Frosted,
        Theme::NeonRain,
        Theme::PinkSunset,
        Theme::DeepSpace,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Theme::Obsidian => "Obsidian",
            Theme::Frosted => "Frosted Glass",
            Theme::NeonRain => "Neon Rain",
            Theme::PinkSunset => "Pink Sunset",
            Theme::DeepSpace => "Deep Space",
        }
    }

    pub fn id(self) -> u32 {
        match self {
            Theme::Obsidian => 0,
            Theme::Frosted => 1,
            Theme::NeonRain => 2,
            Theme::PinkSunset => 3,
            Theme::DeepSpace => 4,
        }
    }

    pub fn from_id(id: u32) -> Self {
        Self::ALL.get(id as usize).copied().unwrap_or(Theme::Obsidian)
    }

    /// Background diagonal gradient RGBA (non-premultiplied start -> end).
    pub fn bg_gradient(self) -> ((u8, u8, u8, u8), (u8, u8, u8, u8)) {
        match self {
            Theme::Obsidian => ((0, 0, 0, 255), (10, 10, 14, 255)),
            Theme::Frosted => ((48, 56, 74, 168), (22, 26, 38, 190)),
            Theme::NeonRain => ((36, 18, 86, 228), (12, 56, 92, 236)),
            Theme::PinkSunset => ((102, 26, 74, 228), (154, 52, 84, 232)),
            Theme::DeepSpace => ((42, 52, 74, 236), (18, 24, 38, 244)),
        }
    }

    /// Subtle glossy top specular sheen opacity.
    pub fn sheen(self) -> f32 {
        match self {
            Theme::Obsidian => 0.0,
            Theme::Frosted => 0.17,
            Theme::NeonRain => 0.08,
            Theme::PinkSunset => 0.08,
            Theme::DeepSpace => 0.12,
        }
    }

    /// Rim stroke RGB and alpha (used when Glow Edge is Off).
    pub fn rim(self) -> ((u8, u8, u8), f32) {
        match self {
            Theme::Obsidian => ((255, 255, 255), 0.14),
            Theme::Frosted => ((225, 235, 255), 0.25),
            Theme::NeonRain => ((110, 210, 255), 0.26),
            Theme::PinkSunset => ((255, 165, 195), 0.25),
            Theme::DeepSpace => ((195, 210, 235), 0.22),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Glow {
    #[default]
    Aurora,
    AlbumAccent,
    Cyan,
    SunsetPink,
    Emerald,
    Gold,
    IceWhite,
    Off,
    Custom,
}

impl Glow {
    pub const ALL: [Glow; 9] = [
        Glow::Aurora,
        Glow::AlbumAccent,
        Glow::Cyan,
        Glow::SunsetPink,
        Glow::Emerald,
        Glow::Gold,
        Glow::IceWhite,
        Glow::Custom,
        Glow::Off,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Glow::Aurora => "Aurora",
            Glow::AlbumAccent => "Album Accent",
            Glow::Cyan => "Cyan Blue",
            Glow::SunsetPink => "Sunset Pink",
            Glow::Emerald => "Emerald",
            Glow::Gold => "Gold",
            Glow::IceWhite => "Ice White",
            Glow::Off => "Off",
            Glow::Custom => "Custom (config.toml)",
        }
    }

    pub fn id(self) -> u32 {
        match self {
            Glow::Aurora => 0,
            Glow::AlbumAccent => 1,
            Glow::Cyan => 2,
            Glow::SunsetPink => 3,
            Glow::Emerald => 4,
            Glow::Gold => 5,
            Glow::IceWhite => 6,
            Glow::Off => 7,
            Glow::Custom => 8,
        }
    }

    pub fn from_id(id: u32) -> Self {
        Self::ALL
            .iter()
            .copied()
            .find(|g| g.id() == id)
            .unwrap_or(Glow::Aurora)
    }

    pub fn colors(
        self,
        accent: Option<(u8, u8, u8)>,
        custom: [(u8, u8, u8); 3],
    ) -> Option<[(u8, u8, u8); 3]> {
        match self {
            Glow::Aurora => Some([(255, 85, 200), (155, 95, 255), (55, 215, 255)]),
            Glow::AlbumAccent => match accent {
                Some((r, g, b)) => {
                    let c1 = (r, g, b);
                    let c2 = (
                        ((r as u16 * 3 + b as u16 * 2) / 5).min(255) as u8,
                        ((g as u16 * 2 + r as u16) / 3).min(255) as u8,
                        ((b as u16 * 3 + g as u16 * 2) / 5).min(255) as u8,
                    );
                    let c3 = (
                        (r as u16 / 2 + 127).min(255) as u8,
                        (g as u16 / 2 + 127).min(255) as u8,
                        (b as u16 / 2 + 127).min(255) as u8,
                    );
                    Some([c1, c2, c3])
                }
                None => Some([(155, 95, 255), (55, 215, 255), (195, 165, 255)]),
            },
            Glow::Cyan => Some([(40, 230, 255), (70, 130, 255), (140, 240, 255)]),
            Glow::SunsetPink => Some([(255, 95, 165), (255, 160, 105), (215, 85, 255)]),
            Glow::Emerald => Some([(55, 240, 155), (30, 195, 210), (130, 255, 180)]),
            Glow::Gold => Some([(255, 200, 75), (255, 135, 65), (255, 230, 140)]),
            Glow::IceWhite => Some([(255, 255, 255), (175, 205, 255), (235, 240, 255)]),
            Glow::Custom => Some(custom),
            Glow::Off => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    Media,
    Clips,
    Shelf,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Btn {
    Prev,
    PlayPause,
    Next,
    Seek,
    Mute,
    VolBar,
    Lock,
    TabMedia,
    TabClips,
    TabShelf,
    Clip(usize),
    ClipDel(usize),
    Shelf(usize),
    ShelfDel(usize),
}

/// Hit rectangle in window pixels: (left, top, right, bottom)
pub type Hit = (Btn, [f32; 4]);

// ---------------------------------------------------------------- fonts

pub struct Fonts {
    regular: Font,
    bold: Font,
    symbol: OnceCell<Option<Font>>,
    cache: HashMap<(bool, char, u32), (Metrics, Vec<u8>)>,
}

fn try_load_font(files: &[&str]) -> Option<Font> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    for f in files {
        if let Ok(bytes) = std::fs::read(format!("{dir}\\Fonts\\{f}")) {
            if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                return Some(font);
            }
        }
    }
    None
}

impl Fonts {
    pub fn load() -> Self {
        Self {
            regular: try_load_font(&["segoeui.ttf", "arial.ttf"]).expect("no regular font found"),
            bold: try_load_font(&["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"])
                .expect("no bold font found"),
            symbol: OnceCell::new(),
            cache: HashMap::new(),
        }
    }

    fn font_for(&self, bold: bool, c: char) -> &Font {
        let primary = if bold { &self.bold } else { &self.regular };
        if primary.lookup_glyph_index(c) != 0 {
            primary
        } else if let Some(sym) = self.symbol.get_or_init(|| try_load_font(&["seguisym.ttf"])) {
            if sym.lookup_glyph_index(c) != 0 {
                sym
            } else {
                primary
            }
        } else {
            primary
        }
    }

    pub fn measure(&self, bold: bool, text: &str, px: f32) -> f32 {
        text.chars()
            .map(|c| self.font_for(bold, c).metrics(c, px).advance_width)
            .sum()
    }

    fn fit(&self, bold: bool, text: &str, px: f32, max_w: f32) -> String {
        if self.measure(bold, text, px) <= max_w {
            return text.to_string();
        }
        let ell = self.font_for(bold, '…').metrics('…', px).advance_width;
        let mut out = String::new();
        let mut w = 0.0;
        for c in text.chars() {
            let a = self.font_for(bold, c).metrics(c, px).advance_width;
            if w + a + ell > max_w {
                break;
            }
            w += a;
            out.push(c);
        }
        format!("{}…", out.trim_end())
    }

    /// Draws text clipped horizontally to `[clip_l .. clip_r]` with soft edge fades.
    #[allow(clippy::too_many_arguments)]
    fn draw_text_clipped(
        &mut self,
        pm: &mut Pixmap,
        mask: Option<&Mask>,
        bold: bool,
        text: &str,
        px: f32,
        x: f32,
        baseline: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
        clip_l: f32,
        clip_r: f32,
        fade_w: f32,
        max_h: i32,
    ) -> f32 {
        if alpha <= 0.0 || clip_r <= clip_l {
            return 0.0;
        }
        if self.cache.len() > 4000 {
            self.cache.clear();
        }
        let pw = pm.width() as i32;
        let ph = max_h.min(pm.height() as i32);
        let key_px = (px * 4.0) as u32;
        let mdata = mask.map(|m| m.data());
        let cl = clip_l.floor() as i32;
        let cr = clip_r.ceil() as i32;
        let mut pen = x;
        for c in text.chars() {
            let key = (bold, c, key_px);
            if !self.cache.contains_key(&key) {
                let font = self.font_for(bold, c);
                let val = font.rasterize(c, px);
                self.cache.insert(key, val);
            }
            let (m, bmp) = &self.cache[&key];
            if pen + m.xmin as f32 > clip_r {
                pen += m.advance_width;
                break;
            }
            if pen + m.xmin as f32 + m.width as f32 >= clip_l {
                let gx0 = (pen + m.xmin as f32).round() as i32;
                let gy0 = (baseline - m.height as f32 - m.ymin as f32).round() as i32;
                let data = pm.data_mut();
                for row in 0..m.height {
                    let y = gy0 + row as i32;
                    if y < 0 || y >= ph {
                        continue;
                    }
                    let row_off = row * m.width;
                    for col in 0..m.width {
                        let xx = gx0 + col as i32;
                        if xx < 0 || xx >= pw || xx < cl || xx >= cr {
                            continue;
                        }
                        let raw = bmp[row_off + col] as f32 / 255.0;
                        if raw <= 0.0 {
                            continue;
                        }
                        let p_idx = (y * pw + xx) as usize;
                        let m_cov = match mdata {
                            Some(md) => {
                                let b = md[p_idx];
                                if b == 0 {
                                    continue;
                                }
                                b as f32 / 255.0
                            }
                            None => 1.0,
                        };
                        let edge_cov = if fade_w > 0.0 {
                            let xf = xx as f32;
                            let lf = ((xf - clip_l) / fade_w).clamp(0.0, 1.0);
                            let rf = ((clip_r - xf) / fade_w).clamp(0.0, 1.0);
                            lf.min(rf)
                        } else {
                            1.0
                        };
                        let cov = raw.powf(0.75) * alpha * m_cov * edge_cov;
                        let i = p_idx * 4;
                        let inv = 1.0 - cov;
                        data[i] = (rgb.0 as f32 * cov + data[i] as f32 * inv) as u8;
                        data[i + 1] = (rgb.1 as f32 * cov + data[i + 1] as f32 * inv) as u8;
                        data[i + 2] = (rgb.2 as f32 * cov + data[i + 2] as f32 * inv) as u8;
                        data[i + 3] = (255.0 * cov + data[i + 3] as f32 * inv) as u8;
                    }
                }
            }
            pen += m.advance_width;
        }
        pen - x
    }

    /// Draws text with its baseline at `baseline`, truncating with `…` if wider than `max_w`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        pm: &mut Pixmap,
        mask: Option<&Mask>,
        bold: bool,
        text: &str,
        px: f32,
        x: f32,
        baseline: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
        max_w: f32,
        max_h: i32,
    ) -> f32 {
        let fitted = self.fit(bold, text, px, max_w);
        self.draw_text_clipped(
            pm,
            mask,
            bold,
            &fitted,
            px,
            x,
            baseline,
            rgb,
            alpha,
            0.0,
            pm.width() as f32,
            0.0,
            max_h,
        )
    }

    /// Smooth horizontal marquee for overflowing text. Returns `true` if overflowing.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_marquee(
        &mut self,
        pm: &mut Pixmap,
        mask: Option<&Mask>,
        bold: bool,
        text: &str,
        px: f32,
        x: f32,
        baseline: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
        max_w: f32,
        max_h: i32,
        time_s: f32,
        scale: f32,
    ) -> bool {
        if alpha <= 0.0 || max_w <= 0.0 {
            return false;
        }
        let full_w = self.measure(bold, text, px);
        if full_w <= max_w {
            self.draw_text_clipped(
                pm,
                mask,
                bold,
                text,
                px,
                x,
                baseline,
                rgb,
                alpha,
                x,
                x + max_w,
                0.0,
                max_h,
            );
            return false;
        }

        let overflow = full_w - max_w;
        let speed = 28.0 * scale;
        let pause = 1.5;
        let travel = overflow / speed;
        let cycle = pause + travel + pause + travel;
        let t = time_s.rem_euclid(cycle);
        let offset = if t < pause {
            0.0
        } else if t < pause + travel {
            (t - pause) * speed
        } else if t < pause + travel + pause {
            overflow
        } else {
            overflow - (t - (pause + travel + pause)) * speed
        };

        let fade_w = 10.0 * scale;
        self.draw_text_clipped(
            pm,
            mask,
            bold,
            text,
            px,
            x - offset,
            baseline,
            rgb,
            alpha,
            x,
            x + max_w,
            fade_w,
            max_h,
        );
        true
    }
}

// ---------------------------------------------------------------- shapes

pub fn paint(r: u8, g: u8, b: u8, a: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(r, g, b, (a.clamp(0.0, 1.0) * 255.0) as u8));
    p.anti_alias = true;
    p
}

fn glow_paint(
    cx: f32,
    cy: f32,
    radius: f32,
    angle: f32,
    colors: [(u8, u8, u8); 3],
    alpha: f32,
) -> Option<Paint<'static>> {
    let (sn, cs) = angle.sin_cos();
    let dx = cs * radius;
    let dy = sn * radius;
    let a = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
    let stops = vec![
        GradientStop::new(0.0, Color::from_rgba8(colors[0].0, colors[0].1, colors[0].2, a)),
        GradientStop::new(0.5, Color::from_rgba8(colors[1].0, colors[1].1, colors[1].2, a)),
        GradientStop::new(1.0, Color::from_rgba8(colors[2].0, colors[2].1, colors[2].2, a)),
    ];
    let shader = LinearGradient::new(
        Point::from_xy(cx - dx, cy - dy),
        Point::from_xy(cx + dx, cy + dy),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    )?;
    let mut p = Paint::default();
    p.anti_alias = true;
    p.shader = shader;
    Some(p)
}

pub fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let c = r * (1.0 - K);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - c, y, x + w, y + c, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - c, x + w - c, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + c, y + h, x, y + h - c, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + c, x + c, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Notch flush with the top edge: square top, round bottom, small concave "ears".
fn notch_path(cx: f32, w: f32, h: f32, r: f32, e: f32) -> Option<Path> {
    let x0 = cx - w / 2.0;
    let x1 = cx + w / 2.0;
    let r = r.min(h / 2.0).min(w / 2.0).max(0.0);
    let e = e.min((h - r).max(0.0)).max(0.0);
    let c = r * (1.0 - K);
    let mut pb = PathBuilder::new();
    pb.move_to(x0 - e, 0.0);
    if e > 0.05 {
        pb.quad_to(x0, 0.0, x0, e);
    }
    pb.line_to(x0, h - r);
    pb.cubic_to(x0, h - c, x0 + c, h, x0 + r, h);
    pb.line_to(x1 - r, h);
    pb.cubic_to(x1 - c, h, x1, h - c, x1, h - r);
    pb.line_to(x1, e);
    if e > 0.05 {
        pb.quad_to(x1, 0.0, x1 + e, 0.0);
    }
    pb.close();
    pb.finish()
}

/// Open path tracing only the left, bottom, and right outer edge (no top-edge line).
fn notch_outline_path(cx: f32, w: f32, h: f32, r: f32, e: f32) -> Option<Path> {
    let x0 = cx - w / 2.0;
    let x1 = cx + w / 2.0;
    let r = r.min(h / 2.0).min(w / 2.0).max(0.0);
    let e = e.min((h - r).max(0.0)).max(0.0);
    let c = r * (1.0 - K);
    let mut pb = PathBuilder::new();
    pb.move_to(x0 - e, 0.0);
    if e > 0.05 {
        pb.quad_to(x0, 0.0, x0, e);
    }
    pb.line_to(x0, h - r);
    pb.cubic_to(x0, h - c, x0 + c, h, x0 + r, h);
    pb.line_to(x1 - r, h);
    pb.cubic_to(x1 - c, h, x1, h - c, x1, h - r);
    pb.line_to(x1, e);
    if e > 0.05 {
        pb.quad_to(x1, 0.0, x1 + e, 0.0);
    }
    pb.finish()
}

fn fill(pm: &mut Pixmap, mask: Option<&Mask>, path: Option<Path>, p: &Paint) {
    if let Some(path) = path {
        pm.fill_path(&path, p, FillRule::Winding, Transform::identity(), mask);
    }
}

fn stroke_path(pm: &mut Pixmap, mask: Option<&Mask>, path: Option<Path>, p: &Paint, width: f32) {
    if let Some(path) = path {
        let st = Stroke {
            width,
            line_cap: LineCap::Round,
            ..Default::default()
        };
        pm.stroke_path(&path, p, &st, Transform::identity(), mask);
    }
}

fn tri(pm: &mut Pixmap, mask: Option<&Mask>, pts: [(f32, f32); 3], p: &Paint) {
    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    pb.line_to(pts[1].0, pts[1].1);
    pb.line_to(pts[2].0, pts[2].1);
    pb.close();
    fill(pm, mask, pb.finish(), p);
}

/// Deterministic subtle frosted glass micro-grain (clipped strictly to `mask`).
fn apply_frosted_grain(pm: &mut Pixmap, mask: &Mask, rows: usize) {
    let w = pm.width() as usize;
    let rows = rows.min(pm.height() as usize).min(mask.height() as usize);
    let mdata = mask.data();
    let pdata = pm.data_mut();
    for y in 0..rows {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let m = mdata[idx];
            if m == 0 {
                continue;
            }
            let mut h = (x as u32).wrapping_mul(374761393).wrapping_add((y as u32).wrapping_mul(668265263));
            h = (h ^ (h >> 13)).wrapping_mul(1274126177);
            let n = ((h >> 24) & 0xFF) as i32 - 128; // -128..127
            let delta = (n * 5) / 128; // subtle ±5 brightness grain
            if delta == 0 {
                continue;
            }
            let pi = idx * 4;
            let a_lim = pdata[pi + 3] as i32;
            pdata[pi] = (pdata[pi] as i32 + delta).clamp(0, a_lim) as u8;
            pdata[pi + 1] = (pdata[pi + 1] as i32 + delta).clamp(0, a_lim) as u8;
            pdata[pi + 2] = (pdata[pi + 2] as i32 + delta).clamp(0, a_lim) as u8;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_art(
    pm: &mut Pixmap,
    mask: &Mask,
    art: Option<&MediaArt>,
    compact: bool,
    x: f32,
    y: f32,
    sz: f32,
    r: f32,
    alpha: f32,
) {
    let path = rrect(x, y, sz, sz, r);
    match art {
        Some(a) => {
            let img = if compact { &a.sm } else { &a.lg };
            let scale = sz / (img.width().min(img.height()) as f32);
            let tx = x - (img.width() as f32 * scale - sz) / 2.0;
            let ty = y - (img.height() as f32 * scale - sz) / 2.0;
            let mut p = Paint::default();
            p.anti_alias = true;
            p.shader = Pattern::new(
                img.as_ref(),
                SpreadMode::Pad,
                FilterQuality::Bilinear,
                alpha,
                Transform::from_row(scale, 0.0, 0.0, scale, tx, ty),
            );
            fill(pm, Some(mask), path, &p);
        }
        None => {
            fill(pm, Some(mask), path, &paint(40, 42, 50, alpha));
            let p = paint(160, 165, 175, alpha);
            let u = sz / 20.0;
            let cx = x + sz * 0.45;
            let cy = y + sz * 0.66;
            fill(pm, Some(mask), PathBuilder::from_circle(cx, cy, 2.6 * u), &p);
            fill(
                pm,
                Some(mask),
                rrect(cx + 1.4 * u, y + sz * 0.22, 1.4 * u, sz * 0.45, 0.5 * u),
                &p,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_bars(
    pm: &mut Pixmap,
    mask: &Mask,
    right_x: f32,
    cy: f32,
    s: f32,
    phase: f32,
    playing: bool,
    c: (u8, u8, u8),
    alpha: f32,
) {
    let bw = 3.0 * s;
    let gap = 2.5 * s;
    let freqs = [1.7f32, 2.3, 1.3, 2.9];
    let (p, h_scale) = if playing {
        (paint(c.0, c.1, c.2, 0.95 * alpha), 1.0)
    } else {
        (paint(155, 155, 165, 0.65 * alpha), 0.0)
    };
    for (i, f) in freqs.iter().enumerate() {
        let v = if playing {
            (phase * f + i as f32 * 1.1).sin() * 0.5 + 0.5
        } else {
            0.0
        };
        let hh = (3.0 + 11.0 * v * h_scale) * s;
        let x = right_x - (freqs.len() - i) as f32 * (bw + gap);
        fill(pm, Some(mask), rrect(x, cy - hh / 2.0, bw, hh, bw / 2.0), &p);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_speaker(
    pm: &mut Pixmap,
    mask: &Mask,
    cx: f32,
    cy: f32,
    s: f32,
    level: f32,
    muted: bool,
    rgb: (u8, u8, u8),
    alpha: f32,
) {
    let p = paint(rgb.0, rgb.1, rgb.2, alpha);
    fill(
        pm,
        Some(mask),
        rrect(cx - 6.0 * s, cy - 2.6 * s, 3.6 * s, 5.2 * s, 0.7 * s),
        &p,
    );
    tri(
        pm,
        Some(mask),
        [
            (cx - 3.6 * s, cy - 2.4 * s),
            (cx - 3.6 * s, cy + 2.4 * s),
            (cx + 0.6 * s, cy + 5.2 * s),
        ],
        &p,
    );
    tri(
        pm,
        Some(mask),
        [
            (cx - 3.6 * s, cy - 2.4 * s),
            (cx + 0.6 * s, cy - 5.2 * s),
            (cx + 0.6 * s, cy + 5.2 * s),
        ],
        &p,
    );
    if muted || level <= 0.01 {
        let xp = paint(255, 95, 105, alpha);
        let mut pb1 = PathBuilder::new();
        pb1.move_to(cx + 2.6 * s, cy - 2.5 * s);
        pb1.line_to(cx + 6.8 * s, cy + 2.5 * s);
        stroke_path(pm, Some(mask), pb1.finish(), &xp, 1.5 * s);
        let mut pb2 = PathBuilder::new();
        pb2.move_to(cx + 6.8 * s, cy - 2.5 * s);
        pb2.line_to(cx + 2.6 * s, cy + 2.5 * s);
        stroke_path(pm, Some(mask), pb2.finish(), &xp, 1.5 * s);
    } else {
        let mut pb1 = PathBuilder::new();
        pb1.move_to(cx + 2.6 * s, cy - 2.6 * s);
        pb1.quad_to(cx + 4.8 * s, cy, cx + 2.6 * s, cy + 2.6 * s);
        stroke_path(pm, Some(mask), pb1.finish(), &p, 1.35 * s);
        if level > 0.45 {
            let mut pb2 = PathBuilder::new();
            pb2.move_to(cx + 4.8 * s, cy - 4.6 * s);
            pb2.quad_to(cx + 8.0 * s, cy, cx + 4.8 * s, cy + 4.6 * s);
            stroke_path(pm, Some(mask), pb2.finish(), &p, 1.35 * s);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_battery(
    pm: &mut Pixmap,
    mask: &Mask,
    x: f32,
    cy: f32,
    s: f32,
    pct: u8,
    charging: bool,
    alpha: f32,
) {
    let bw = 15.0 * s;
    let bh = 8.5 * s;
    let by = cy - bh / 2.0;
    stroke_path(
        pm,
        Some(mask),
        rrect(x, by, bw, bh, 2.0 * s),
        &paint(205, 210, 222, 0.8 * alpha),
        1.1 * s,
    );
    fill(
        pm,
        Some(mask),
        rrect(x + bw + 0.8 * s, cy - 2.0 * s, 1.8 * s, 4.0 * s, 0.8 * s),
        &paint(205, 210, 222, 0.7 * alpha),
    );
    let fill_rgb = if charging {
        (74, 222, 128)
    } else if pct <= 20 {
        (255, 95, 105)
    } else {
        (235, 238, 248)
    };
    let inner_w = ((bw - 3.6 * s) * (pct.min(100) as f32 / 100.0)).max(1.5 * s);
    fill(
        pm,
        Some(mask),
        rrect(x + 1.8 * s, by + 1.8 * s, inner_w, bh - 3.6 * s, 1.0 * s),
        &paint(fill_rgb.0, fill_rgb.1, fill_rgb.2, alpha),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_lock_icon(
    pm: &mut Pixmap,
    mask: &Mask,
    cx: f32,
    cy: f32,
    s: f32,
    hover: bool,
    alpha: f32,
) {
    if hover {
        fill(
            pm,
            Some(mask),
            PathBuilder::from_circle(cx, cy, 13.0 * s),
            &paint(255, 255, 255, 0.16 * alpha),
        );
    }
    let p = paint(if hover { 255 } else { 200 }, if hover { 255 } else { 205 }, if hover { 255 } else { 218 }, alpha);
    // Shackle arch
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 3.0 * s, cy - 0.5 * s);
    pb.line_to(cx - 3.0 * s, cy - 3.2 * s);
    pb.cubic_to(
        cx - 3.0 * s,
        cy - 5.8 * s,
        cx + 3.0 * s,
        cy - 5.8 * s,
        cx + 3.0 * s,
        cy - 3.2 * s,
    );
    pb.line_to(cx + 3.0 * s, cy - 0.5 * s);
    stroke_path(pm, Some(mask), pb.finish(), &p, 1.4 * s);
    // Lock body
    fill(pm, Some(mask), rrect(cx - 4.8 * s, cy - 1.0 * s, 9.6 * s, 7.0 * s, 1.8 * s), &p);
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_media_icon(
    pm: &mut Pixmap,
    mask: &Mask,
    cx: f32,
    cy: f32,
    s: f32,
    rgb: (u8, u8, u8),
    alpha: f32,
) {
    let p = paint(rgb.0, rgb.1, rgb.2, alpha);
    fill(pm, Some(mask), PathBuilder::from_circle(cx - 1.2 * s, cy + 2.2 * s, 2.0 * s), &p);
    fill(pm, Some(mask), rrect(cx + 0.1 * s, cy - 4.0 * s, 1.3 * s, 6.4 * s, 0.5 * s), &p);
    let mut pb = PathBuilder::new();
    pb.move_to(cx + 0.7 * s, cy - 3.6 * s);
    pb.line_to(cx + 3.8 * s, cy - 2.4 * s);
    stroke_path(pm, Some(mask), pb.finish(), &p, 1.4 * s);
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_clipboard_icon(
    pm: &mut Pixmap,
    mask: &Mask,
    cx: f32,
    cy: f32,
    s: f32,
    rgb: (u8, u8, u8),
    alpha: f32,
) {
    let p = paint(rgb.0, rgb.1, rgb.2, alpha);
    stroke_path(
        pm,
        Some(mask),
        rrect(cx - 3.6 * s, cy - 3.6 * s, 7.2 * s, 8.2 * s, 1.4 * s),
        &p,
        1.2 * s,
    );
    fill(pm, Some(mask), rrect(cx - 2.0 * s, cy - 4.8 * s, 4.0 * s, 2.2 * s, 0.8 * s), &p);
    fill(pm, Some(mask), rrect(cx - 1.8 * s, cy - 0.6 * s, 3.6 * s, 1.0 * s, 0.5 * s), &p);
    fill(pm, Some(mask), rrect(cx - 1.8 * s, cy + 1.6 * s, 2.5 * s, 1.0 * s, 0.5 * s), &p);
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_shelf_icon(
    pm: &mut Pixmap,
    mask: &Mask,
    cx: f32,
    cy: f32,
    s: f32,
    rgb: (u8, u8, u8),
    alpha: f32,
) {
    let p = paint(rgb.0, rgb.1, rgb.2, alpha);
    // Folder tab + body outline
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 4.5 * s, cy - 3.4 * s);
    pb.line_to(cx - 1.2 * s, cy - 3.4 * s);
    pb.line_to(cx, cy - 2.0 * s);
    pb.line_to(cx + 4.5 * s, cy - 2.0 * s);
    pb.line_to(cx + 4.5 * s, cy + 3.6 * s);
    pb.line_to(cx - 4.5 * s, cy + 3.6 * s);
    pb.close();
    stroke_path(pm, Some(mask), pb.finish(), &p, 1.2 * s);
}

#[allow(clippy::too_many_arguments)]
fn draw_file_icon(
    pm: &mut Pixmap,
    mask: &Mask,
    cx: f32,
    cy: f32,
    s: f32,
    rgb: (u8, u8, u8),
    alpha: f32,
) {
    let p = paint(rgb.0, rgb.1, rgb.2, alpha);
    stroke_path(
        pm,
        Some(mask),
        rrect(cx - 4.2 * s, cy - 5.2 * s, 8.4 * s, 10.4 * s, 1.4 * s),
        &p,
        1.2 * s,
    );
    fill(pm, Some(mask), rrect(cx - 2.2 * s, cy - 1.6 * s, 4.4 * s, 1.0 * s, 0.5 * s), &p);
    fill(pm, Some(mask), rrect(cx - 2.2 * s, cy + 1.0 * s, 3.0 * s, 1.0 * s, 0.5 * s), &p);
}

#[allow(clippy::too_many_arguments)]
fn draw_del_x(
    pm: &mut Pixmap,
    mask: &Mask,
    del_cx: f32,
    del_cy: f32,
    s: f32,
    del_hover: bool,
    ea: f32,
) {
    if del_hover {
        fill(
            pm,
            Some(mask),
            PathBuilder::from_circle(del_cx, del_cy, 9.5 * s),
            &paint(255, 95, 105, 0.25 * ea),
        );
    }
    let x_rgb = if del_hover {
        (255, 120, 130)
    } else {
        (150, 154, 166)
    };
    let xp = paint(x_rgb.0, x_rgb.1, x_rgb.2, ea);
    let x_half = 3.2 * s;
    let mut pb1 = PathBuilder::new();
    pb1.move_to(del_cx - x_half, del_cy - x_half);
    pb1.line_to(del_cx + x_half, del_cy + x_half);
    stroke_path(pm, Some(mask), pb1.finish(), &xp, 1.4 * s);
    let mut pb2 = PathBuilder::new();
    pb2.move_to(del_cx + x_half, del_cy - x_half);
    pb2.line_to(del_cx - x_half, del_cy + x_half);
    stroke_path(pm, Some(mask), pb2.finish(), &xp, 1.4 * s);
}

#[allow(clippy::too_many_arguments)]
fn draw_button(
    pm: &mut Pixmap,
    mask: &Mask,
    b: Btn,
    cx: f32,
    cy: f32,
    s: f32,
    playing: bool,
    hover: bool,
    alpha: f32,
) {
    if hover {
        fill(
            pm,
            Some(mask),
            PathBuilder::from_circle(cx, cy, 15.0 * s),
            &paint(255, 255, 255, 0.14 * alpha),
        );
    }
    let p = paint(255, 255, 255, alpha);
    match b {
        Btn::PlayPause => {
            if playing {
                fill(
                    pm,
                    Some(mask),
                    rrect(cx - 5.5 * s, cy - 7.0 * s, 3.8 * s, 14.0 * s, 1.2 * s),
                    &p,
                );
                fill(
                    pm,
                    Some(mask),
                    rrect(cx + 1.7 * s, cy - 7.0 * s, 3.8 * s, 14.0 * s, 1.2 * s),
                    &p,
                );
            } else {
                tri(
                    pm,
                    Some(mask),
                    [
                        (cx - 4.5 * s, cy - 7.5 * s),
                        (cx - 4.5 * s, cy + 7.5 * s),
                        (cx + 8.0 * s, cy),
                    ],
                    &p,
                );
            }
        }
        Btn::Next => {
            tri(
                pm,
                Some(mask),
                [
                    (cx - 6.0 * s, cy - 6.0 * s),
                    (cx - 6.0 * s, cy + 6.0 * s),
                    (cx + 3.2 * s, cy),
                ],
                &p,
            );
            fill(
                pm,
                Some(mask),
                rrect(cx + 3.2 * s, cy - 6.0 * s, 2.4 * s, 12.0 * s, 1.0 * s),
                &p,
            );
        }
        Btn::Prev => {
            tri(
                pm,
                Some(mask),
                [
                    (cx + 6.0 * s, cy - 6.0 * s),
                    (cx + 6.0 * s, cy + 6.0 * s),
                    (cx - 3.2 * s, cy),
                ],
                &p,
            );
            fill(
                pm,
                Some(mask),
                rrect(cx - 5.6 * s, cy - 6.0 * s, 2.4 * s, 12.0 * s, 1.0 * s),
                &p,
            );
        }
        _ => {}
    }
}

fn fmt_time(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    (
        lerp(a.0 as f32, b.0 as f32, t) as u8,
        lerp(a.1 as f32, b.1 as f32, t) as u8,
        lerp(a.2 as f32, b.2 as f32, t) as u8,
    )
}

fn single_line_preview(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(120));
    let mut prev_ws = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(c);
            prev_ws = false;
        }
        if out.chars().count() >= 120 {
            break;
        }
    }
    out.trim().to_string()
}

// ---------------------------------------------------------------- scene

pub struct Scene<'a> {
    pub s: f32,
    pub w: f32,
    pub h: f32,
    /// expansion progress 0 (compact) .. 1 (expanded)
    pub t: f32,
    /// tuck progress 0 (normal/expanded) .. 1 (subtle hint)
    pub tuck: f32,
    pub ear: f32,
    pub theme: Theme,
    pub glow: Glow,
    pub custom_glow: [(u8, u8, u8); 3],
    pub glow_phase: f32,
    pub marquee_s: f32,
    pub tab: Tab,
    pub time: &'a str,
    pub date: &'a str,
    pub media: &'a MediaInfo,
    pub show_lyrics: bool,
    pub lyric_line: Option<&'a str>,
    pub pos: f64,
    pub dur: f64,
    pub phase: f32,
    pub hover: Option<Btn>,
    pub volume: Option<(f32, bool)>,
    pub vol_hud: f32,
    pub battery: Option<(u8, bool)>,
    pub clips: &'a [String],
    pub copied_idx: Option<usize>,
    pub shelf: &'a [ShelfItem],
    pub shelf_copied: Option<usize>,
}

/// Returns `(hit_targets, active_height_px, needs_marquee)`.
pub fn draw(pm: &mut Pixmap, mask: &mut Mask, fonts: &mut Fonts, sc: &Scene) -> (Vec<Hit>, i32, bool) {
    let s = sc.s;
    let pw = pm.width() as usize;
    let ph = pm.height() as i32;
    if sc.h <= 0.5 {
        pm.data_mut()[..pw * 4].fill(0);
        return (Vec::new(), 1, false);
    }
    let pad_y = if sc.glow != Glow::Off { GLOW_PAD } else { 2.0 };
    let active_h = ((sc.h + pad_y) * s).ceil().max(1.0) as i32;
    let active_h = active_h.min(ph);
    let active_px = pw * active_h as usize;

    pm.data_mut()[..active_px * 4].fill(0);
    mask.data_mut()[..active_px].fill(0);

    let cx = (pm.width() as f32 / 2.0).round();
    let (w, h) = (sc.w * s, sc.h * s);
    let ear = sc.ear * (1.0 - sc.tuck) * s;
    let r = if sc.tuck > 0.0 {
        h / 2.0
    } else {
        lerp(h / 2.0, 26.0 * s, sc.t)
    };
    let shape = notch_path(cx, w, h, r, ear);
    let outline = notch_outline_path(cx, w, h - 0.5 * s, r, ear);

    let m = sc.media;
    let has_media = m.has_session && !m.title.is_empty();
    let media_accent = m.accent.unwrap_or((255, 255, 255));
    let focus_green = (74, 222, 128);
    let accent = m.accent.unwrap_or((110, 210, 255));
    let white = (255, 255, 255);
    let gray = (172, 174, 184);
    let mut needs_marquee = false;

    let glow_cols = sc.glow.colors(m.accent, sc.custom_glow);
    let glow_rad = (w.max(h) * 0.62).max(40.0 * s);
    let vis = lerp(1.0, 0.28, smoothstep(0.55, 1.0, sc.tuck));

    // Outer soft bloom strokes drawn behind the notch silhouette
    if vis > 0.005 {
        if let (Some(cols), Some(ref out_path)) = (glow_cols, &outline) {
            let cy = h * 0.5;
            let outer_w = lerp(11.0, 7.0, sc.tuck) * s;
            let outer_a = lerp(0.15, 0.22, sc.tuck) * vis;
            if let Some(p) = glow_paint(cx, cy, glow_rad, sc.glow_phase, cols, outer_a) {
                stroke_path(pm, None, Some(out_path.clone()), &p, outer_w);
            }
            let mid_w = lerp(5.5, 3.8, sc.tuck) * s;
            let mid_a = lerp(0.32, 0.42, sc.tuck) * vis;
            if let Some(p) = glow_paint(cx, cy, glow_rad, sc.glow_phase, cols, mid_a) {
                stroke_path(pm, None, Some(out_path.clone()), &p, mid_w);
            }
        }
    }

    let x0 = cx - w / 2.0;
    let x1 = cx + w / 2.0;

    // Build interior clip mask and fill notch body with diagonal gradient + sheen
    let (c0, c1) = sc.theme.bg_gradient();
    let mut bg_paint = Paint::default();
    bg_paint.anti_alias = true;
    if let Some(shader) = LinearGradient::new(
        Point::from_xy(x0, 0.0),
        Point::from_xy(x1, h),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(c0.0, c0.1, c0.2, c0.3)),
            GradientStop::new(1.0, Color::from_rgba8(c1.0, c1.1, c1.2, c1.3)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        bg_paint.shader = shader;
    } else {
        bg_paint.set_color(Color::from_rgba8(c0.0, c0.1, c0.2, c0.3));
    }
    if let Some(ref sh) = shape {
        mask.fill_path(sh, FillRule::Winding, true, Transform::identity());
        pm.fill_path(sh, &bg_paint, FillRule::Winding, Transform::identity(), None);
        if sc.theme == Theme::Frosted && sc.tuck < 0.7 {
            apply_frosted_grain(pm, mask, active_h as usize);
        }
        let sheen = sc.theme.sheen();
        if sheen > 0.0 && sc.tuck < 0.7 {
            let sa = (sheen * (1.0 - sc.tuck).clamp(0.0, 1.0) * 255.0) as u8;
            if let Some(shader) = LinearGradient::new(
                Point::from_xy(cx, 0.0),
                Point::from_xy(cx, h * 0.55),
                vec![
                    GradientStop::new(0.0, Color::from_rgba8(255, 255, 255, sa)),
                    GradientStop::new(1.0, Color::from_rgba8(255, 255, 255, 0)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let mut sp = Paint::default();
                sp.anti_alias = true;
                sp.shader = shader;
                pm.fill_path(sh, &sp, FillRule::Winding, Transform::identity(), Some(mask));
            }
        }
    }

    let mut hits = Vec::new();

    // ---------- compact content (smoothstep crossfade + marquee)
    let ca = (1.0 - smoothstep(0.02, 0.36, sc.t)) * (1.0 - smoothstep(0.05, 0.55, sc.tuck));
    if ca > 0.005 {
        let mid = h / 2.0;
        if sc.vol_hud > 0.05 {
            if let Some((lvl, muted)) = sc.volume {
                let va = ca * sc.vol_hud;
                let sp_x = x0 + 18.0 * s;
                draw_speaker(pm, mask, sp_x, mid, s * 0.88, lvl, muted, white, va);
                let pct = if muted {
                    "Mute".to_string()
                } else {
                    format!("{}%", (lvl * 100.0).round() as u32)
                };
                let p_px = 11.5 * s;
                let pw_txt = fonts.measure(true, &pct, p_px);
                let right = x1 - 12.0 * s;
                fonts.draw_text(
                    pm,
                    Some(mask),
                    true,
                    &pct,
                    p_px,
                    right - pw_txt,
                    mid + 4.0 * s,
                    if muted { (255, 110, 120) } else { white },
                    va,
                    pw_txt + 2.0,
                    active_h,
                );
                let bar_x0 = sp_x + 14.0 * s;
                let bar_x1 = right - pw_txt - 10.0 * s;
                let bar_w = (bar_x1 - bar_x0).max(0.0);
                let bar_h = 4.0 * s;
                fill(
                    pm,
                    Some(mask),
                    rrect(bar_x0, mid - bar_h / 2.0, bar_w, bar_h, bar_h / 2.0),
                    &paint(255, 255, 255, 0.2 * va),
                );
                let fill_rgb = if muted { (255, 95, 105) } else { media_accent };
                let fw = if muted { 0.0 } else { bar_w * lvl.clamp(0.0, 1.0) };
                fill(
                    pm,
                    Some(mask),
                    rrect(bar_x0, mid - bar_h / 2.0, fw, bar_h, bar_h / 2.0),
                    &paint(fill_rgb.0, fill_rgb.1, fill_rgb.2, va),
                );
            }
        } else if has_media {
            let sz = 20.0 * s;
            let ax = x0 + 8.0 * s;
            draw_art(pm, mask, m.art.as_deref(), true, ax, mid - sz / 2.0, sz, 5.0 * s, ca);
            let tx = ax + sz + 9.0 * s;
            let bars_right = x1 - 12.0 * s;
            let max_w = bars_right - 4.0 * (5.5 * s) - 10.0 * s - tx;
            let (label, rgb) = match (sc.show_lyrics && m.playing, sc.lyric_line) {
                (true, Some(line)) => (line, (252, 252, 255)),
                _ => (m.title.as_str(), (240, 240, 245)),
            };
            if fonts.draw_marquee(
                pm,
                Some(mask),
                false,
                label,
                12.5 * s,
                tx,
                mid + 4.3 * s,
                rgb,
                ca,
                max_w,
                active_h,
                sc.marquee_s,
                s,
            ) {
                needs_marquee = true;
            }
            draw_bars(pm, mask, bars_right, mid, s, sc.phase, m.playing, media_accent, ca);
        } else {
            let px = 13.5 * s;
            let tw = fonts.measure(true, sc.time, px);
            fonts.draw_text(
                pm,
                Some(mask),
                true,
                sc.time,
                px,
                cx - tw / 2.0,
                mid + 4.8 * s,
                white,
                ca,
                w,
                active_h,
            );
        }
    }

    // ---------- expanded content (3 tabs with vector icons: Media, Clipboard, Shelf)
    let ea = smoothstep(0.45, 0.98, sc.t) * (1.0 - smoothstep(0.0, 0.35, sc.tuck));
    if ea > 0.005 {
        let pad = 18.0 * s;
        let right = x1 - pad;

        // Top-left battery % indicator (laptops)
        if let Some((pct, chg)) = sc.battery {
            let bx = x0 + pad;
            let by = 21.0 * s;
            draw_battery(pm, mask, bx, by, s, pct, chg, ea);
            let btxt = format!("{pct}%");
            fonts.draw_text(
                pm,
                Some(mask),
                true,
                &btxt,
                10.5 * s,
                bx + 20.5 * s,
                by + 3.6 * s,
                if chg { focus_green } else { gray },
                ea,
                38.0 * s,
                active_h,
            );
        }

        let tab_y = 10.0 * s;
        let tab_h = 22.0 * s;
        let media_w = 68.0 * s;
        let clip_w = 88.0 * s;
        let shelf_w = 66.0 * s;
        let tab_gap = 6.0 * s;
        let tx0 = cx - (media_w + clip_w + shelf_w + tab_gap * 2.0) / 2.0;

        // Media tab
        let m_active = sc.tab == Tab::Media;
        let m_hover = sc.hover == Some(Btn::TabMedia);
        let m_bg_a = if m_active { 0.18 } else if m_hover { 0.10 } else { 0.03 };
        let m_fg = if m_active { white } else { gray };
        fill(
            pm,
            Some(mask),
            rrect(tx0, tab_y, media_w, tab_h, tab_h / 2.0),
            &paint(255, 255, 255, m_bg_a * ea),
        );
        let m_lbl = "Media";
        let m_tw = fonts.measure(m_active, m_lbl, 10.8 * s);
        let m_sx = tx0 + (media_w - (14.0 * s + m_tw)) / 2.0;
        draw_tab_media_icon(pm, mask, m_sx + 4.5 * s, tab_y + tab_h / 2.0, s, m_fg, ea);
        fonts.draw_text(
            pm,
            Some(mask),
            m_active,
            m_lbl,
            10.8 * s,
            m_sx + 13.5 * s,
            tab_y + tab_h / 2.0 + 3.7 * s,
            m_fg,
            ea,
            m_tw + 2.0,
            active_h,
        );

        // Clipboard tab
        let cx0 = tx0 + media_w + tab_gap;
        let c_active = sc.tab == Tab::Clips;
        let c_hover = sc.hover == Some(Btn::TabClips);
        let c_bg_a = if c_active { 0.18 } else if c_hover { 0.10 } else { 0.03 };
        let c_fg = if c_active { white } else { gray };
        fill(
            pm,
            Some(mask),
            rrect(cx0, tab_y, clip_w, tab_h, tab_h / 2.0),
            &paint(255, 255, 255, c_bg_a * ea),
        );
        let c_lbl = "Clipboard";
        let c_tw = fonts.measure(c_active, c_lbl, 10.8 * s);
        let c_sx = cx0 + (clip_w - (15.0 * s + c_tw)) / 2.0;
        draw_tab_clipboard_icon(pm, mask, c_sx + 4.5 * s, tab_y + tab_h / 2.0, s, c_fg, ea);
        fonts.draw_text(
            pm,
            Some(mask),
            c_active,
            c_lbl,
            10.8 * s,
            c_sx + 14.5 * s,
            tab_y + tab_h / 2.0 + 3.7 * s,
            c_fg,
            ea,
            c_tw + 2.0,
            active_h,
        );

        // Shelf tab
        let sx0 = cx0 + clip_w + tab_gap;
        let s_active = sc.tab == Tab::Shelf;
        let s_hover = sc.hover == Some(Btn::TabShelf);
        let s_bg_a = if s_active { 0.18 } else if s_hover { 0.10 } else { 0.03 };
        let s_fg = if s_active { white } else { gray };
        fill(
            pm,
            Some(mask),
            rrect(sx0, tab_y, shelf_w, tab_h, tab_h / 2.0),
            &paint(255, 255, 255, s_bg_a * ea),
        );
        let s_lbl = "Shelf";
        let s_tw = fonts.measure(s_active, s_lbl, 10.8 * s);
        let s_sx = sx0 + (shelf_w - (15.0 * s + s_tw)) / 2.0;
        draw_tab_shelf_icon(pm, mask, s_sx + 4.5 * s, tab_y + tab_h / 2.0, s, s_fg, ea);
        fonts.draw_text(
            pm,
            Some(mask),
            s_active,
            s_lbl,
            10.8 * s,
            s_sx + 14.5 * s,
            tab_y + tab_h / 2.0 + 3.7 * s,
            s_fg,
            ea,
            s_tw + 2.0,
            active_h,
        );

        if ea > 0.5 {
            hits.push((Btn::TabMedia, [tx0, tab_y, tx0 + media_w, tab_y + tab_h]));
            hits.push((Btn::TabClips, [cx0, tab_y, cx0 + clip_w, tab_y + tab_h]));
            hits.push((Btn::TabShelf, [sx0, tab_y, sx0 + shelf_w, tab_y + tab_h]));
        }

        // Top-right clock (or volume % when scrolling)
        let tr_px = 11.5 * s;
        let (tr_text, tr_rgb) = if sc.vol_hud > 0.05 {
            match sc.volume {
                Some((_, true)) => ("Mute".to_string(), (255, 110, 120)),
                Some((lvl, false)) => (format!("{}%", (lvl * 100.0).round() as u32), media_accent),
                None => (sc.time.to_string(), gray),
            }
        } else {
            (sc.time.to_string(), gray)
        };
        let tr_w = fonts.measure(true, &tr_text, tr_px);
        fonts.draw_text(
            pm,
            Some(mask),
            true,
            &tr_text,
            tr_px,
            right - tr_w,
            tab_y + tab_h / 2.0 + 4.0 * s,
            tr_rgb,
            ea,
            tr_w + 2.0,
            active_h,
        );

        match sc.tab {
            Tab::Media => {
                if has_media {
                    let sz = 76.0 * s;
                    let ax = x0 + pad;
                    let ay = 42.0 * s;
                    draw_art(pm, mask, m.art.as_deref(), false, ax, ay, sz, 12.0 * s, ea);
                    stroke_path(
                        pm,
                        Some(mask),
                        rrect(ax, ay, sz, sz, 12.0 * s),
                        &paint(255, 255, 255, 0.16 * ea),
                        1.0 * s,
                    );

                    let tx = ax + sz + 16.0 * s;
                    let text_max = right - tx;
                    if fonts.draw_marquee(
                        pm,
                        Some(mask),
                        true,
                        &m.title,
                        15.5 * s,
                        tx,
                        60.0 * s,
                        white,
                        ea,
                        text_max,
                        active_h,
                        sc.marquee_s,
                        s,
                    ) {
                        needs_marquee = true;
                    }
                    let artist = if m.artist.is_empty() {
                        "Unknown artist"
                    } else {
                        &m.artist
                    };
                    fonts.draw_text(
                        pm,
                        Some(mask),
                        false,
                        artist,
                        13.0 * s,
                        tx,
                        80.0 * s,
                        gray,
                        ea,
                        text_max,
                        active_h,
                    );
                    if sc.show_lyrics {
                        if let Some(line) = sc.lyric_line {
                            let lc = lerp_rgb(media_accent, white, 0.45);
                            if fonts.draw_marquee(
                                pm,
                                Some(mask),
                                false,
                                line,
                                12.0 * s,
                                tx,
                                102.0 * s,
                                lc,
                                ea * 0.94,
                                text_max,
                                active_h,
                                sc.marquee_s,
                                s,
                            ) {
                                needs_marquee = true;
                            }
                        }
                    }

                    // Progress / seek bar row
                    let bar_y = 130.0 * s;
                    if sc.dur > 1.0 {
                        let t_px = 11.0 * s;
                        let left_s = fmt_time(sc.pos);
                        let right_s = fmt_time(sc.dur);
                        let lw = fonts.measure(false, &left_s, t_px);
                        let rw = fonts.measure(false, &right_s, t_px);
                        fonts.draw_text(
                            pm,
                            Some(mask),
                            false,
                            &left_s,
                            t_px,
                            x0 + pad,
                            bar_y + 3.8 * s,
                            gray,
                            ea,
                            lw + 2.0,
                            active_h,
                        );
                        fonts.draw_text(
                            pm,
                            Some(mask),
                            false,
                            &right_s,
                            t_px,
                            right - rw,
                            bar_y + 3.8 * s,
                            gray,
                            ea,
                            rw + 2.0,
                            active_h,
                        );

                        let bx0 = x0 + pad + lw.max(28.0 * s) + 10.0 * s;
                        let bx1 = right - rw.max(28.0 * s) - 10.0 * s;
                        let bw = (bx1 - bx0).max(0.0);
                        let hovering_seek = sc.hover == Some(Btn::Seek);
                        let bh = if hovering_seek { 6.5 * s } else { 4.5 * s };
                        fill(
                            pm,
                            Some(mask),
                            rrect(bx0, bar_y - bh / 2.0, bw, bh, bh / 2.0),
                            &paint(255, 255, 255, 0.16 * ea),
                        );
                        let frac = (sc.pos / sc.dur).clamp(0.0, 1.0) as f32;
                        let fw = bw * frac;
                        fill(
                            pm,
                            Some(mask),
                            rrect(bx0, bar_y - bh / 2.0, fw, bh, bh / 2.0),
                            &paint(media_accent.0, media_accent.1, media_accent.2, 0.95 * ea),
                        );
                        if hovering_seek {
                            fill(
                                pm,
                                Some(mask),
                                PathBuilder::from_circle(bx0 + fw, bar_y, 5.5 * s),
                                &paint(255, 255, 255, ea),
                            );
                        }
                        if ea > 0.5 && bw > 10.0 {
                            hits.push((Btn::Seek, [bx0, bar_y - 8.0 * s, bx1, bar_y + 12.0 * s]));
                        }
                    }

                    // Controls row
                    let by = 155.0 * s;
                    let buttons = [
                        (Btn::Prev, -52.0),
                        (Btn::PlayPause, 0.0),
                        (Btn::Next, 52.0),
                    ];
                    for (b, off) in buttons {
                        let bx = cx + off * s;
                        draw_button(pm, mask, b, bx, by, s, m.playing, sc.hover == Some(b), ea);
                        if ea > 0.5 {
                            let hr = 17.0 * s;
                            hits.push((b, [bx - hr, by - hr, bx + hr, by + hr]));
                        }
                    }
                    draw_bars(pm, mask, right, by, s, sc.phase, m.playing, media_accent, ea);
                } else {
                    // Big clock + date + volume bar + lock screen button
                    let px = 38.0 * s;
                    let tw = fonts.measure(true, sc.time, px);
                    fonts.draw_text(
                        pm,
                        Some(mask),
                        true,
                        sc.time,
                        px,
                        cx - tw / 2.0,
                        84.0 * s,
                        white,
                        ea,
                        w,
                        active_h,
                    );
                    let dpx = 14.0 * s;
                    let dw = fonts.measure(false, sc.date, dpx);
                    fonts.draw_text(
                        pm,
                        Some(mask),
                        false,
                        sc.date,
                        dpx,
                        cx - dw / 2.0,
                        108.0 * s,
                        gray,
                        ea,
                        w - 2.0 * pad,
                        active_h,
                    );

                    let vy = 146.0 * s;
                    if let Some((lvl, muted)) = sc.volume {
                        let vx_btn = x0 + 36.0 * s;
                        if sc.hover == Some(Btn::Mute) {
                            fill(
                                pm,
                                Some(mask),
                                PathBuilder::from_circle(vx_btn, vy, 13.0 * s),
                                &paint(255, 255, 255, 0.14 * ea),
                            );
                        }
                        draw_speaker(pm, mask, vx_btn, vy, s * 0.95, lvl, muted, white, ea);
                        if ea > 0.5 {
                            let hr = 14.0 * s;
                            hits.push((Btn::Mute, [vx_btn - hr, vy - hr, vx_btn + hr, vy + hr]));
                        }

                        let bx0 = x0 + 60.0 * s;
                        let bx1 = x1 - 104.0 * s;
                        let bw = (bx1 - bx0).max(0.0);
                        let hovering_vol = sc.hover == Some(Btn::VolBar);
                        let bh = if hovering_vol { 6.0 * s } else { 4.5 * s };
                        fill(
                            pm,
                            Some(mask),
                            rrect(bx0, vy - bh / 2.0, bw, bh, bh / 2.0),
                            &paint(255, 255, 255, 0.18 * ea),
                        );
                        let fill_rgb = if muted { (255, 95, 105) } else { accent };
                        let fw = if muted { 0.0 } else { bw * lvl.clamp(0.0, 1.0) };
                        fill(
                            pm,
                            Some(mask),
                            rrect(bx0, vy - bh / 2.0, fw, bh, bh / 2.0),
                            &paint(fill_rgb.0, fill_rgb.1, fill_rgb.2, 0.92 * ea),
                        );
                        if hovering_vol && !muted {
                            fill(
                                pm,
                                Some(mask),
                                PathBuilder::from_circle(bx0 + fw, vy, 5.0 * s),
                                &paint(255, 255, 255, ea),
                            );
                        }
                        if ea > 0.5 && bw > 10.0 {
                            hits.push((Btn::VolBar, [bx0, vy - 10.0 * s, bx1, vy + 10.0 * s]));
                        }

                        let pct = if muted {
                            "Mute".to_string()
                        } else {
                            format!("{}%", (lvl * 100.0).round() as u32)
                        };
                        let p_px = 12.0 * s;
                        let pw_txt = fonts.measure(false, &pct, p_px);
                        fonts.draw_text(
                            pm,
                            Some(mask),
                            false,
                            &pct,
                            p_px,
                            x1 - 56.0 * s - pw_txt,
                            vy + 4.0 * s,
                            if muted { (255, 110, 120) } else { gray },
                            ea,
                            pw_txt + 2.0,
                            active_h,
                        );
                    }

                    // Lock screen button (bottom-right)
                    let lx = x1 - 30.0 * s;
                    draw_lock_icon(pm, mask, lx, vy, s, sc.hover == Some(Btn::Lock), ea);
                    if ea > 0.5 {
                        let hr = 14.0 * s;
                        hits.push((Btn::Lock, [lx - hr, vy - hr, lx + hr, vy + hr]));
                    }
                }
            }
            Tab::Clips => {
                if sc.clips.is_empty() {
                    let msg = "Copy text to save it here";
                    let px = 13.0 * s;
                    let tw = fonts.measure(false, msg, px);
                    fonts.draw_text(
                        pm,
                        Some(mask),
                        false,
                        msg,
                        px,
                        cx - tw / 2.0,
                        108.0 * s,
                        gray,
                        ea * 0.85,
                        w - 2.0 * pad,
                        active_h,
                    );
                } else {
                    let row_h = 26.0 * s;
                    let row_gap = 6.0 * s;
                    let ry0 = 42.0 * s;
                    let rw = w - 2.0 * pad;
                    for (i, clip) in sc.clips.iter().take(4).enumerate() {
                        let ry = ry0 + i as f32 * (row_h + row_gap);
                        let hover = sc.hover == Some(Btn::Clip(i));
                        let del_hover = sc.hover == Some(Btn::ClipDel(i));
                        let is_copied = sc.copied_idx == Some(i);
                        let bg_a = if is_copied {
                            0.24
                        } else if hover {
                            0.15
                        } else {
                            0.07
                        };
                        let bg_rgb = if is_copied { focus_green } else { white };
                        fill(
                            pm,
                            Some(mask),
                            rrect(x0 + pad, ry, rw, row_h, 8.0 * s),
                            &paint(bg_rgb.0, bg_rgb.1, bg_rgb.2, bg_a * ea),
                        );

                        let del_cx = x0 + pad + rw - 13.0 * s;
                        let del_cy = ry + row_h / 2.0;
                        draw_del_x(pm, mask, del_cx, del_cy, s, del_hover, ea);

                        let preview = single_line_preview(clip);
                        let badge_w = if is_copied { 52.0 * s } else { 0.0 };
                        fonts.draw_text(
                            pm,
                            Some(mask),
                            false,
                            &preview,
                            12.0 * s,
                            x0 + pad + 10.0 * s,
                            ry + row_h / 2.0 + 4.0 * s,
                            if hover || is_copied { white } else { (222, 224, 232) },
                            ea,
                            rw - 20.0 * s - 28.0 * s - badge_w,
                            active_h,
                        );
                        if is_copied {
                            let ctxt = "Copied!";
                            let cw = fonts.measure(true, ctxt, 11.0 * s);
                            fonts.draw_text(
                                pm,
                                Some(mask),
                                true,
                                ctxt,
                                11.0 * s,
                                del_cx - 14.0 * s - cw,
                                ry + row_h / 2.0 + 3.8 * s,
                                focus_green,
                                ea,
                                cw + 2.0,
                                active_h,
                            );
                        }
                        if ea > 0.5 {
                            hits.push((
                                Btn::Clip(i),
                                [x0 + pad, ry, del_cx - 10.0 * s, ry + row_h],
                            ));
                            hits.push((
                                Btn::ClipDel(i),
                                [del_cx - 10.0 * s, ry, x0 + pad + rw, ry + row_h],
                            ));
                        }
                    }
                }
            }
            Tab::Shelf => {
                if sc.shelf.is_empty() {
                    // Subtle dashed-feel drop zone
                    stroke_path(
                        pm,
                        Some(mask),
                        rrect(x0 + pad, 46.0 * s, w - 2.0 * pad, 114.0 * s, 14.0 * s),
                        &paint(255, 255, 255, 0.14 * ea),
                        1.2 * s,
                    );
                    draw_file_icon(pm, mask, cx, 88.0 * s, s * 1.4, gray, ea * 0.75);
                    let msg = "Drag & drop files onto the notch";
                    let px = 12.5 * s;
                    let tw = fonts.measure(false, msg, px);
                    fonts.draw_text(
                        pm,
                        Some(mask),
                        false,
                        msg,
                        px,
                        cx - tw / 2.0,
                        116.0 * s,
                        gray,
                        ea * 0.9,
                        w - 2.0 * pad - 16.0 * s,
                        active_h,
                    );
                    let sub = "Click any parked file to copy it for Ctrl+V";
                    let spx = 10.5 * s;
                    let stw = fonts.measure(false, sub, spx);
                    fonts.draw_text(
                        pm,
                        Some(mask),
                        false,
                        sub,
                        spx,
                        cx - stw / 2.0,
                        136.0 * s,
                        (140, 144, 158),
                        ea * 0.85,
                        w - 2.0 * pad - 16.0 * s,
                        active_h,
                    );
                } else {
                    let row_h = 26.0 * s;
                    let row_gap = 6.0 * s;
                    let ry0 = 42.0 * s;
                    let rw = w - 2.0 * pad;
                    for (i, item) in sc.shelf.iter().take(4).enumerate() {
                        let ry = ry0 + i as f32 * (row_h + row_gap);
                        let hover = sc.hover == Some(Btn::Shelf(i));
                        let del_hover = sc.hover == Some(Btn::ShelfDel(i));
                        let is_copied = sc.shelf_copied == Some(i);
                        let bg_a = if is_copied {
                            0.24
                        } else if hover {
                            0.15
                        } else {
                            0.07
                        };
                        let bg_rgb = if is_copied { focus_green } else { white };
                        fill(
                            pm,
                            Some(mask),
                            rrect(x0 + pad, ry, rw, row_h, 8.0 * s),
                            &paint(bg_rgb.0, bg_rgb.1, bg_rgb.2, bg_a * ea),
                        );

                        draw_file_icon(
                            pm,
                            mask,
                            x0 + pad + 14.0 * s,
                            ry + row_h / 2.0,
                            s * 0.9,
                            if is_copied { focus_green } else { accent },
                            ea,
                        );
                        let del_cx = x0 + pad + rw - 13.0 * s;
                        let del_cy = ry + row_h / 2.0;
                        draw_del_x(pm, mask, del_cx, del_cy, s, del_hover, ea);

                        let right_lbl = if is_copied {
                            "Ready to paste!"
                        } else {
                            &item.size_label
                        };
                        let r_px = 10.5 * s;
                        let r_w = fonts.measure(is_copied, right_lbl, r_px);
                        fonts.draw_text(
                            pm,
                            Some(mask),
                            is_copied,
                            right_lbl,
                            r_px,
                            del_cx - 14.0 * s - r_w,
                            ry + row_h / 2.0 + 3.6 * s,
                            if is_copied { focus_green } else { gray },
                            ea,
                            r_w + 2.0,
                            active_h,
                        );

                        fonts.draw_text(
                            pm,
                            Some(mask),
                            false,
                            &item.name,
                            12.0 * s,
                            x0 + pad + 26.0 * s,
                            ry + row_h / 2.0 + 4.0 * s,
                            if hover || is_copied { white } else { (225, 228, 236) },
                            ea,
                            rw - 56.0 * s - r_w,
                            active_h,
                        );

                        if ea > 0.5 {
                            hits.push((
                                Btn::Shelf(i),
                                [x0 + pad, ry, del_cx - 10.0 * s, ry + row_h],
                            ));
                            hits.push((
                                Btn::ShelfDel(i),
                                [del_cx - 10.0 * s, ry, x0 + pad + rw, ry + row_h],
                            ));
                        }
                    }
                }
            }
        }
    }

    // Crisp rim stroke (animated gradient when Glow is ON, subtle theme rim when Off)
    if vis > 0.005 {
        if let Some(ref out_path) = outline {
            match glow_cols {
                Some(cols) => {
                    let rim_a = lerp(0.92, 0.85, sc.tuck) * vis;
                    if let Some(p) = glow_paint(cx, h * 0.5, glow_rad, sc.glow_phase, cols, rim_a) {
                        stroke_path(pm, None, Some(out_path.clone()), &p, 1.6 * s);
                    }
                }
                None => {
                    let (rim_rgb, rim_a) = sc.theme.rim();
                    let border_alpha = lerp(rim_a, rim_a * 0.65, sc.tuck) * vis;
                    stroke_path(
                        pm,
                        None,
                        Some(out_path.clone()),
                        &paint(rim_rgb.0, rim_rgb.1, rim_rgb.2, border_alpha),
                        1.0 * s,
                    );
                }
            }
        }
    }

    (hits, active_h, needs_marquee)
}

/// 32x32 tray icon: a little notch.
pub fn draw_icon(pm: &mut Pixmap) {
    pm.fill(Color::TRANSPARENT);
    fill(pm, None, rrect(1.0, 8.0, 30.0, 16.0, 8.0), &paint(255, 255, 255, 1.0));
    fill(pm, None, rrect(3.5, 10.5, 25.0, 11.0, 5.5), &paint(18, 18, 20, 1.0));
    fill(pm, None, PathBuilder::from_circle(23.0, 16.0, 2.5), &paint(74, 222, 128, 1.0));
}

#[cfg(test)]
mod shots {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn make_cover(size: u32) -> Pixmap {
        let mut pm = Pixmap::new(size, size).unwrap();
        let sf = size as f32;
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(sf, sf),
            vec![
                GradientStop::new(0.0, Color::from_rgba8(24, 14, 62, 255)),
                GradientStop::new(0.48, Color::from_rgba8(148, 38, 122, 255)),
                GradientStop::new(1.0, Color::from_rgba8(255, 130, 86, 255)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut p = Paint::default();
            p.shader = shader;
            pm.fill_rect(
                tiny_skia::Rect::from_xywh(0.0, 0.0, sf, sf).unwrap(),
                &p,
                Transform::identity(),
                None,
            );
        }
        let sun_y = sf * 0.56;
        let sun_r = sf * 0.27;
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(sf * 0.5, sun_y - sun_r),
            Point::from_xy(sf * 0.5, sun_y + sun_r),
            vec![
                GradientStop::new(0.0, Color::from_rgba8(255, 232, 148, 255)),
                GradientStop::new(1.0, Color::from_rgba8(255, 72, 145, 255)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.shader = shader;
            fill(&mut pm, None, PathBuilder::from_circle(sf * 0.5, sun_y, sun_r), &p);
        }
        let mut pb = PathBuilder::new();
        pb.move_to(0.0, sf);
        pb.line_to(0.0, sf * 0.72);
        pb.line_to(sf * 0.26, sf * 0.58);
        pb.line_to(sf * 0.48, sf * 0.71);
        pb.line_to(sf * 0.76, sf * 0.54);
        pb.line_to(sf, sf * 0.69);
        pb.line_to(sf, sf);
        pb.close();
        fill(&mut pm, None, pb.finish(), &paint(16, 10, 34, 0.94));
        for (sx, sy, sr) in [
            (0.18, 0.19, 0.015),
            (0.32, 0.12, 0.011),
            (0.72, 0.18, 0.016),
            (0.84, 0.30, 0.012),
            (0.14, 0.38, 0.010),
        ] {
            fill(
                &mut pm,
                None,
                PathBuilder::from_circle(sf * sx, sf * sy, sf * sr),
                &paint(255, 245, 255, 0.85),
            );
        }
        pm
    }

    fn make_backdrop(w: u32, h: u32, top: (u8, u8, u8), bot: (u8, u8, u8)) -> Pixmap {
        let mut bg = Pixmap::new(w, h).unwrap();
        let (wf, hf) = (w as f32, h as f32);
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(wf, hf),
            vec![
                GradientStop::new(0.0, Color::from_rgba8(top.0, top.1, top.2, 255)),
                GradientStop::new(1.0, Color::from_rgba8(bot.0, bot.1, bot.2, 255)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut p = Paint::default();
            p.shader = shader;
            bg.fill_rect(
                tiny_skia::Rect::from_xywh(0.0, 0.0, wf, hf).unwrap(),
                &p,
                Transform::identity(),
                None,
            );
        }
        let blobs = [
            (wf * 0.18, hf * 0.25, hf * 0.65, (110, 90, 255), 0.22),
            (wf * 0.80, hf * 0.35, hf * 0.72, (255, 105, 175), 0.18),
            (wf * 0.50, hf * 0.90, hf * 0.85, (56, 200, 255), 0.16),
        ];
        for (bx, by, br, rgb, a) in blobs {
            if let Some(shader) = tiny_skia::RadialGradient::new(
                Point::from_xy(bx, by),
                Point::from_xy(bx, by),
                br,
                vec![
                    GradientStop::new(0.0, Color::from_rgba8(rgb.0, rgb.1, rgb.2, (a * 255.0) as u8)),
                    GradientStop::new(1.0, Color::from_rgba8(rgb.0, rgb.1, rgb.2, 0)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let mut p = Paint::default();
                p.shader = shader;
                bg.fill_rect(
                    tiny_skia::Rect::from_xywh(0.0, 0.0, wf, hf).unwrap(),
                    &p,
                    Transform::identity(),
                    None,
                );
            }
        }
        bg
    }

    fn blit_pm(dst: &mut Pixmap, src: &Pixmap, dx: i32, dy: i32, src_h: i32) {
        let (dw, dh) = (dst.width() as i32, dst.height() as i32);
        let sw = src.width() as i32;
        let sh = src_h.min(src.height() as i32);
        let sdata = src.data();
        let ddata = dst.data_mut();
        for y in 0..sh {
            let ty = dy + y;
            if ty < 0 || ty >= dh {
                continue;
            }
            for x in 0..sw {
                let tx = dx + x;
                if tx < 0 || tx >= dw {
                    continue;
                }
                let si = ((y * sw + x) * 4) as usize;
                let sa = sdata[si + 3] as f32 / 255.0;
                if sa <= 0.0 {
                    continue;
                }
                let di = ((ty * dw + tx) * 4) as usize;
                let inv = 1.0 - sa;
                ddata[di] = (sdata[si] as f32 + ddata[di] as f32 * inv).min(255.0) as u8;
                ddata[di + 1] = (sdata[si + 1] as f32 + ddata[di + 1] as f32 * inv).min(255.0) as u8;
                ddata[di + 2] = (sdata[si + 2] as f32 + ddata[di + 2] as f32 * inv).min(255.0) as u8;
                ddata[di + 3] = (sdata[si + 3] as f32 + ddata[di + 3] as f32 * inv).min(255.0) as u8;
            }
        }
    }

    fn render_card(
        fonts: &mut Fonts,
        scene: &Scene,
        out_w: u32,
        out_h: u32,
        top: (u8, u8, u8),
        bot: (u8, u8, u8),
    ) -> Pixmap {
        let s = scene.s;
        let buf_w = ((440.0 + (8.0 + GLOW_PAD) * 2.0) * s).ceil() as u32;
        let buf_h = ((176.0 + GLOW_PAD + 4.0) * s).ceil() as u32;
        let mut pm = Pixmap::new(buf_w, buf_h).unwrap();
        let mut mask = Mask::new(buf_w, buf_h).unwrap();
        let (_, ah, _) = draw(&mut pm, &mut mask, fonts, scene);
        let mut bg = make_backdrop(out_w, out_h, top, bot);
        let dx = (out_w as i32 - buf_w as i32) / 2;
        blit_pm(&mut bg, &pm, dx, 0, ah);
        bg
    }

    #[test]
    #[ignore]
    fn generate_readme_shots() {
        let docs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let mut fonts = Fonts::load();

        let art = Arc::new(MediaArt {
            lg: make_cover(192),
            sm: make_cover(48),
            accent: (255, 110, 175),
        });
        let media = MediaInfo {
            has_session: true,
            key: "demo".into(),
            title: "Midnight City".into(),
            artist: "M83".into(),
            playing: true,
            art: Some(art),
            accent: Some((255, 110, 175)),
            duration: 243.0,
            position: 102.0,
            pos_at: None,
            lyrics: None,
            version: 1,
        };
        let clips = vec![
            "https://github.com/njaun/notchbar".to_string(),
            "cargo build --release".to_string(),
            "Waiting in a car, waiting for a ride in the dark".to_string(),
            "Obsidian • Frosted Glass • Neon Rain • Pink Sunset".to_string(),
        ];
        let shelf = vec![
            ShelfItem {
                path: "C:\\demo\\presentation.pdf".into(),
                name: "presentation.pdf".into(),
                size_label: "4.2 MB".into(),
            },
            ShelfItem {
                path: "C:\\demo\\screenshot.png".into(),
                name: "screenshot.png".into(),
                size_label: "820 KB".into(),
            },
        ];
        let custom_glow = [(255, 85, 200), (155, 95, 255), (55, 215, 255)];

        // 1. Expanded Media tab (Obsidian + Aurora)
        let sc_media = Scene {
            s: 2.0,
            w: 440.0,
            h: 176.0,
            t: 1.0,
            tuck: 0.0,
            ear: 8.0,
            theme: Theme::Obsidian,
            glow: Glow::Aurora,
            custom_glow,
            glow_phase: 0.65,
            marquee_s: 0.0,
            tab: Tab::Media,
            time: "21:42",
            date: "Friday 1 January",
            media: &media,
            show_lyrics: true,
            lyric_line: Some("Waiting in a car, waiting for a ride in the dark"),
            pos: 102.0,
            dur: 243.0,
            phase: 2.2,
            hover: Some(Btn::Seek),
            volume: Some((0.72, false)),
            vol_hud: 0.0,
            battery: Some((86, true)),
            clips: &clips,
            copied_idx: None,
            shelf: &shelf,
            shelf_copied: None,
        };
        render_card(&mut fonts, &sc_media, 1080, 420, (18, 22, 42), (38, 24, 54))
            .save_png(docs.join("preview-media.png"))
            .unwrap();

        // 2. Compact pill with live lyric (Obsidian + Album Accent)
        let sc_compact = Scene {
            s: 2.0,
            w: 340.0,
            h: 32.0,
            t: 0.0,
            tuck: 0.0,
            ear: 8.0,
            theme: Theme::Obsidian,
            glow: Glow::AlbumAccent,
            custom_glow,
            glow_phase: 1.2,
            marquee_s: 0.0,
            tab: Tab::Media,
            time: "21:42",
            date: "Friday 1 January",
            media: &media,
            show_lyrics: true,
            lyric_line: Some("Waiting in a car, waiting for a ride"),
            pos: 102.0,
            dur: 243.0,
            phase: 3.1,
            hover: None,
            volume: Some((0.72, false)),
            vol_hud: 0.0,
            battery: Some((86, true)),
            clips: &clips,
            copied_idx: None,
            shelf: &shelf,
            shelf_copied: None,
        };
        render_card(&mut fonts, &sc_compact, 920, 128, (18, 22, 42), (36, 26, 62))
            .save_png(docs.join("preview-compact.png"))
            .unwrap();

        // 3. Expanded Clipboard tab (Frosted Glass + Cyan)
        let sc_clips = Scene {
            s: 2.0,
            w: 440.0,
            h: 176.0,
            t: 1.0,
            tuck: 0.0,
            ear: 8.0,
            theme: Theme::Frosted,
            glow: Glow::Cyan,
            custom_glow,
            glow_phase: 2.1,
            marquee_s: 0.0,
            tab: Tab::Clips,
            time: "21:42",
            date: "Friday 1 January",
            media: &media,
            show_lyrics: true,
            lyric_line: None,
            pos: 102.0,
            dur: 243.0,
            phase: 1.0,
            hover: Some(Btn::ClipDel(1)),
            volume: Some((0.72, false)),
            vol_hud: 0.0,
            battery: Some((86, true)),
            clips: &clips,
            copied_idx: Some(0),
            shelf: &shelf,
            shelf_copied: None,
        };
        render_card(&mut fonts, &sc_clips, 1080, 420, (22, 34, 62), (24, 52, 74))
            .save_png(docs.join("preview-clipboard.png"))
            .unwrap();

        // 4. 2x2 Themes & Glow Edge showcase
        let (cell_w, cell_h, gap) = (560u32, 130u32, 16u32);
        let mut grid = Pixmap::new(cell_w * 2 + gap, cell_h * 2 + gap).unwrap();
        grid.fill(Color::from_rgba8(10, 12, 20, 255));
        let combos = [
            (Theme::Frosted, Glow::Cyan, "Frosted Glass • Cyan Blue", 0, 0),
            (Theme::NeonRain, Glow::Aurora, "Neon Rain • Aurora", 1, 0),
            (Theme::PinkSunset, Glow::Gold, "Pink Sunset • Gold", 0, 1),
            (Theme::DeepSpace, Glow::Emerald, "Deep Space • Emerald", 1, 1),
        ];
        for (theme, glow, label, gx, gy) in combos {
            let sc = Scene {
                s: 1.6,
                w: 310.0,
                h: 32.0,
                t: 0.0,
                tuck: 0.0,
                ear: 8.0,
                theme,
                glow,
                custom_glow,
                glow_phase: 0.9 + (gx + gy * 2) as f32 * 1.1,
                marquee_s: 0.0,
                tab: Tab::Media,
                time: "21:42",
                date: "Friday 1 January",
                media: &media,
                show_lyrics: false,
                lyric_line: None,
                pos: 102.0,
                dur: 243.0,
                phase: 1.6 + gx as f32,
                hover: None,
                volume: Some((0.72, false)),
                vol_hud: 0.0,
                battery: None,
                clips: &clips,
                copied_idx: None,
                shelf: &shelf,
                shelf_copied: None,
            };
            let mut cell = render_card(&mut fonts, &sc, cell_w, cell_h, (18, 22, 42), (34, 24, 52));
            let lw = fonts.measure(true, label, 18.0);
            fonts.draw_text(
                &mut cell,
                None,
                true,
                label,
                18.0,
                (cell_w as f32 - lw) / 2.0,
                cell_h as f32 - 22.0,
                (235, 238, 248),
                0.92,
                cell_w as f32 - 24.0,
                cell_h as i32,
            );
            let ox = (gx * (cell_w + gap)) as i32;
            let oy = (gy * (cell_h + gap)) as i32;
            blit_pm(&mut grid, &cell, ox, oy, cell_h as i32);
        }
        grid.save_png(docs.join("preview-themes.png")).unwrap();

        // 5. Expanded File Shelf tab (Deep Space + Emerald)
        let sc_shelf = Scene {
            s: 2.0,
            w: 440.0,
            h: 176.0,
            t: 1.0,
            tuck: 0.0,
            ear: 8.0,
            theme: Theme::DeepSpace,
            glow: Glow::Emerald,
            custom_glow,
            glow_phase: 1.5,
            marquee_s: 0.0,
            tab: Tab::Shelf,
            time: "21:42",
            date: "Friday 1 January",
            media: &media,
            show_lyrics: true,
            lyric_line: None,
            pos: 102.0,
            dur: 243.0,
            phase: 1.0,
            hover: Some(Btn::Shelf(1)),
            volume: Some((0.72, false)),
            vol_hud: 0.0,
            battery: Some((86, true)),
            clips: &clips,
            copied_idx: None,
            shelf: &shelf,
            shelf_copied: Some(0),
        };
        render_card(&mut fonts, &sc_shelf, 1080, 420, (16, 26, 40), (14, 42, 48))
            .save_png(docs.join("preview-shelf.png"))
            .unwrap();
    }
}