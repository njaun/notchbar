//! Synced (with plain-lyrics fallback) lyrics from lrclib.net (free, no API key).

use serde_json::Value;

/// (start time in seconds, line)
pub type Lyrics = Vec<(f64, String)>;

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Strip "(Official Video)", "[Lyrics]", "feat. X" etc. and split "Artist - Title".
pub fn clean(title: &str, artist: &str) -> (String, String) {
    let mut t = String::new();
    let mut depth = 0i32;
    for c in title.chars() {
        match c {
            '(' | '[' | '【' => depth += 1,
            ')' | ']' | '】' => depth = (depth - 1).max(0),
            _ if depth == 0 => t.push(c),
            _ => {}
        }
    }
    let mut a = artist
        .trim_end_matches(" - Topic")
        .trim_end_matches("VEVO")
        .trim()
        .to_string();
    if let Some((left, right)) = t.split_once(" - ") {
        a = left.trim().to_string();
        t = right.to_string();
    }
    for sep in [" ft.", " feat.", " ft ", " feat ", " | "] {
        if let Some(i) = t.to_lowercase().find(sep) {
            t.truncate(i);
        }
    }
    (t.trim().to_string(), a)
}

fn parse_lrc(text: &str) -> Lyrics {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim();
        let mut stamps = Vec::new();
        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(end) = stripped.find(']') else { break };
            let tag = &stripped[..end];
            if let Some((m, s)) = tag.split_once(':') {
                if let (Ok(m), Ok(s)) = (m.trim().parse::<f64>(), s.trim().parse::<f64>()) {
                    stamps.push(m * 60.0 + s);
                }
            }
            rest = stripped[end + 1..].trim_start();
        }
        for t in stamps {
            out.push((t, rest.trim().to_string()));
        }
    }
    out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    out
}

fn parse_plain(text: &str, duration: f64) -> Lyrics {
    let lines: Vec<String> = text
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(|l| l.to_string())
        .collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let dur = if duration > 15.0 { duration } else { 180.0 };
    let start = 4.0;
    let end = (dur - 6.0).max(start + 1.0);
    let step = (end - start) / lines.len() as f64;
    lines
        .into_iter()
        .enumerate()
        .map(|(i, l)| (start + i as f64 * step, l))
        .collect()
}

fn accept(v: &Value, duration: f64, title: &str, allow_plain: bool) -> Option<Lyrics> {
    let d = v.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0);
    if duration > 0.0 && d > 0.0 && (d - duration).abs() > 6.0 {
        return None;
    }
    let name = norm(v.get("trackName")?.as_str()?);
    let t = norm(title);
    if name.is_empty() || t.is_empty() || !(t.contains(&name) || name.contains(&t)) {
        return None;
    }
    if let Some(synced) = v.get("syncedLyrics").and_then(|s| s.as_str()) {
        let lines = parse_lrc(synced);
        if !lines.is_empty() {
            return Some(lines);
        }
    }
    if allow_plain {
        if let Some(plain) = v.get("plainLyrics").and_then(|s| s.as_str()) {
            let eff_dur = if d > 15.0 { d } else { duration };
            let lines = parse_plain(plain, eff_dur);
            if !lines.is_empty() {
                return Some(lines);
            }
        }
    }
    None
}

pub fn fetch(title: &str, artist: &str, duration: f64) -> Option<Lyrics> {
    let (t, a) = clean(title, artist);
    if t.is_empty() {
        return None;
    }
    let agent = crate::artwork::https_agent(8)?;

    if duration > 0.0 && !a.is_empty() {
        let resp = agent
            .get("https://lrclib.net/api/get")
            .query("track_name", &t)
            .query("artist_name", &a)
            .query("duration", &format!("{}", duration.round() as i64))
            .call();
        if let Ok(body) = resp.and_then(|r| r.into_string().map_err(Into::into)) {
            if let Ok(v) = serde_json::from_str::<Value>(&body) {
                if let Some(l) = accept(&v, duration, &t, false) {
                    return Some(l);
                }
            }
        }
    }

    let q = format!("{a} {t}");
    let body = agent
        .get("https://lrclib.net/api/search")
        .query("q", q.trim())
        .call()
        .ok()?
        .into_string()
        .ok()?;
    let arr: Vec<Value> = serde_json::from_str(&body).ok()?;
    // Prefer real synced lyrics if any match has them; otherwise fall back to evenly paced plain lyrics.
    arr.iter()
        .take(10)
        .find_map(|v| accept(v, duration, &t, false))
        .or_else(|| arr.iter().take(10).find_map(|v| accept(v, duration, &t, true)))
}

/// Current line for playback position `pos` (seconds).
pub fn current_line(l: &Lyrics, pos: f64) -> Option<&str> {
    let idx = l.partition_point(|(t, _)| *t <= pos + 0.25);
    if idx == 0 {
        return None;
    }
    let s = l[idx - 1].1.as_str();
    Some(if s.is_empty() { "♪" } else { s })
}
