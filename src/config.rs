//! Zero-dependency TOML config loader for `%APPDATA%\NotchBar\config.toml`.

use std::path::PathBuf;

use windows::core::{w, HSTRING};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

#[derive(Clone, Debug)]
pub struct Config {
    pub hover_delay_ms: u64,
    pub leave_delay_ms: u64,
    pub spring_stiffness: f32,
    pub spring_damping: f32,
    pub tucked_height: f32,
    pub expanded_width: f32,
    pub expanded_height: f32,
    pub custom_glow: [(u8, u8, u8); 3],
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hover_delay_ms: 40,
            leave_delay_ms: 120,
            spring_stiffness: 220.0,
            spring_damping: 22.0,
            tucked_height: 3.0,
            expanded_width: 440.0,
            expanded_height: 176.0,
            custom_glow: [(255, 85, 200), (155, 95, 255), (55, 215, 255)],
        }
    }
}

const DEFAULT_TOML: &str = r##"# NotchBar configuration
# Right-click NotchBar -> "Reload Config" after saving changes.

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
"##;

pub fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("NotchBar").join("config.toml")
}

fn parse_hex_color(s: &str) -> Option<(u8, u8, u8)> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

fn parse_glow_triple(s: &str) -> Option<[(u8, u8, u8); 3]> {
    let parts: Vec<&str> = s.trim().trim_matches('"').split(',').collect();
    if parts.len() != 3 {
        return None;
    }
    Some([
        parse_hex_color(parts[0])?,
        parse_hex_color(parts[1])?,
        parse_hex_color(parts[2])?,
    ])
}

impl Config {
    pub fn load() -> Self {
        let path = config_path();
        if !path.exists() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&path, DEFAULT_TOML);
            return Self::default();
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut cfg = Self::default();
        for raw in text.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            // Allow quoted hex values like custom_glow = "#ff55c8,#9b5fff,#37d7ff"
            let full = raw.trim();
            if full.starts_with("custom_glow") {
                if let Some((_, val)) = full.split_once('=') {
                    if let Some(triple) = parse_glow_triple(val) {
                        cfg.custom_glow = triple;
                    }
                }
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "hover_delay_ms" => {
                    if let Ok(n) = val.parse::<u64>() {
                        cfg.hover_delay_ms = n.clamp(0, 1000);
                    }
                }
                "leave_delay_ms" => {
                    if let Ok(n) = val.parse::<u64>() {
                        cfg.leave_delay_ms = n.clamp(0, 2000);
                    }
                }
                "spring_stiffness" => {
                    if let Ok(n) = val.parse::<f32>() {
                        cfg.spring_stiffness = n.clamp(60.0, 900.0);
                    }
                }
                "spring_damping" => {
                    if let Ok(n) = val.parse::<f32>() {
                        cfg.spring_damping = n.clamp(8.0, 120.0);
                    }
                }
                "tucked_height" => {
                    if let Ok(n) = val.parse::<f32>() {
                        cfg.tucked_height = n.clamp(0.0, 16.0);
                    }
                }
                "expanded_width" => {
                    if let Ok(n) = val.parse::<f32>() {
                        cfg.expanded_width = n.clamp(360.0, 720.0);
                    }
                }
                "expanded_height" => {
                    if let Ok(n) = val.parse::<f32>() {
                        cfg.expanded_height = n.clamp(150.0, 300.0);
                    }
                }
                _ => {}
            }
        }
        cfg
    }
}

pub fn open_in_editor() {
    let path = config_path();
    if !path.exists() {
        let _ = Config::load();
    }
    let wide = HSTRING::from(path.to_string_lossy().as_ref());
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), w!("notepad.exe"), &wide, None, SW_SHOWNORMAL);
    }
}
