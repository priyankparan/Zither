use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::OnceLock;

pub const QUICK_MIXES: &[(&str, &str)] = &[
    ("Late Night R&B Mix", "late night r&b chill mix"),
    ("Lo-Fi Beats to Focus", "lofi hip hop beats radio"),
    ("Indie & Acoustic Chill", "indie acoustic chill playlist"),
    ("Hip-Hop & Rap Essentials", "hip hop rap hits"),
    ("Electronic & Ambient", "ambient electronic chill"),
];

pub fn mix_subtitle(label: &str) -> &str {
    match label {
        "Late Night R&B Mix" => "Smooth nocturnal grooves & slow jams",
        "Lo-Fi Beats to Focus" => "Warm chillhop & instrumental study beats",
        "Indie & Acoustic Chill" => "Mellow guitars & laid-back vocals",
        "Hip-Hop & Rap Essentials" => "Classic bars & modern heavy hitters",
        "Electronic & Ambient" => "Deep synthscapes & downtempo textures",
        _ => "",
    }
}

fn deserialize_optional_duration<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Option::<serde_json::Value>::deserialize(deserializer)?;
    match val {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(n)) => {
            if let Some(u) = n.as_u64() {
                Ok(Some(u))
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() && f >= 0.0 {
                    Ok(Some(f as u64))
                } else {
                    Ok(None)
                }
            } else {
                Ok(None)
            }
        }
        Some(serde_json::Value::String(s)) => Ok(parse_duration_text(&s)),
        _ => Ok(None),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub url: String,
    #[serde(default, deserialize_with = "deserialize_optional_duration")]
    pub duration: Option<u64>,
}

impl Track {
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        artist: impl Into<String>,
        url: impl Into<String>,
        duration: Option<u64>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            artist: artist.into(),
            url: url.into(),
            duration,
        }
    }

    pub fn duration_str(&self) -> String {
        match self.duration {
            Some(d) if d > 0 => format_seconds(d),
            _ => "--:--".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionKind {
    Artist,
    Album,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioQuality {
    Kbps96,
    Kbps160,
    #[default]
    Best,
}

impl AudioQuality {
    pub fn label(self) -> &'static str {
        match self {
            Self::Kbps96 => "96 kbps",
            Self::Kbps160 => "160 kbps",
            Self::Best => "best",
        }
    }

    pub fn from_setting(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "96" | "96 kbps" => Self::Kbps96,
            "160" | "160 kbps" => Self::Kbps160,
            _ => Self::Best,
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::Kbps96 => Self::Kbps160,
            Self::Kbps160 => Self::Best,
            Self::Best => Self::Kbps96,
        }
    }

    pub fn ytdlp_format(self) -> &'static str {
        match self {
            Self::Kbps96 => "bestaudio[abr<=96]/bestaudio/best",
            Self::Kbps160 => "bestaudio[abr<=160]/bestaudio/best",
            Self::Best => "bestaudio/best",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortColumn {
    #[default]
    Index,
    Title,
    Artist,
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub label: String,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionItem {
    pub kind: CollectionKind,
    pub name: String,
    pub subtitle: String,
    pub browse_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_id: Option<String>,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

pub fn format_seconds(total: u64) -> String {
    let mins = total / 60;
    let secs = total % 60;
    let hours = mins / 60;
    let mins = mins % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

pub fn format_time(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "00:00".to_string();
    }
    format_seconds(seconds as u64)
}

pub fn truncate(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let char_count = text.chars().count();
    if char_count <= width {
        return text.to_string();
    }
    if width == 1 {
        return text.chars().take(1).collect();
    }
    let mut out: String = text.chars().take(width - 1).collect();
    out.push('…');
    out
}

pub fn pad_right(text: &str, width: usize) -> String {
    let t = truncate(text, width);
    let len = t.chars().count();
    if len >= width {
        t
    } else {
        format!("{t}{}", " ".repeat(width - len))
    }
}

pub fn sanitize_text(text: &str) -> String {
    static ANSI_RE: OnceLock<Regex> = OnceLock::new();
    let re = ANSI_RE.get_or_init(|| {
        Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")
            .expect("valid ANSI regex")
    });
    let cleaned = re.replace_all(text, "");
    let mut out = String::with_capacity(cleaned.len());
    for ch in cleaned.chars() {
        let code = ch as u32;
        if ch == '\t' || ch == '\n' || ch == '\r' {
            out.push(' ');
        } else if code < 32 || (127..=159).contains(&code) {
            continue;
        } else {
            out.push(ch);
        }
    }
    out
}

pub fn parse_duration_text(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let mut total: u64 = 0;
    for part in parts {
        let n = part.parse::<u64>().ok()?;
        total = total.saturating_mul(60).saturating_add(n);
    }
    Some(total)
}

pub fn parse_artist_title(raw_title: &str, fallback_channel: &str) -> (String, String) {
    static NOISE_RE: OnceLock<Regex> = OnceLock::new();
    let re = NOISE_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\s*[\(\[]\s*(?:official\s*(?:music\s*)?video|official\s*audio|lyric\s*video|lyrics|audio|hd|4k|mv)\s*[\)\]]",
        )
        .expect("valid noise regex")
    });
    let cleaned = re.replace_all(raw_title, "").trim().to_string();
    if let Some((artist, title)) = cleaned.split_once(" - ") {
        let a = artist.trim();
        let t = title.trim();
        if !a.is_empty() && !t.is_empty() {
            return (a.to_string(), t.to_string());
        }
    }
    let channel_trimmed = fallback_channel.trim();
    let channel = channel_trimmed
        .strip_suffix(" - Topic")
        .unwrap_or(channel_trimmed)
        .trim();
    let artist = if channel.is_empty() {
        "Unknown".to_string()
    } else {
        channel.to_string()
    };
    let title = if cleaned.is_empty() {
        raw_title.to_string()
    } else {
        cleaned
    };
    (artist, title)
}
