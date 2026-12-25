use reqwest::Client;
use serde_json::Value;
use std::sync::OnceLock;
use std::time::Duration;

fn lyrics_http_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        Client::builder()
            .user_agent("Zither/0.2 (https://github.com/priyankparan/Zither)")
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_else(|_| Client::new())
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricLine {
    pub time_s: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LyricsData {
    Synced(Vec<LyricLine>),
    Plain(Vec<String>),
    NotFound,
}

pub fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for raw_line in lrc.lines() {
        let mut rest = raw_line.trim();
        let mut times = Vec::new();
        while rest.starts_with('[') {
            let Some(end) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..end];
            if let Some((min_s, sec_s)) = tag.split_once(':') {
                if let (Ok(m), Ok(s)) = (min_s.parse::<f64>(), sec_s.parse::<f64>()) {
                    if m.is_finite() && s.is_finite() {
                        times.push(m * 60.0 + s);
                    }
                }
            }
            rest = rest[end + 1..].trim_start();
        }
        if !times.is_empty() {
            let text = rest.trim().to_string();
            for t in times {
                out.push(LyricLine {
                    time_s: t,
                    text: text.clone(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
    out
}

pub fn active_lyric_index(lines: &[LyricLine], position_s: f64) -> Option<usize> {
    if lines.is_empty() || position_s < lines[0].time_s {
        return None;
    }
    let idx = lines.partition_point(|l| l.time_s <= position_s + 0.15);
    idx.checked_sub(1)
}

pub async fn fetch_lyrics(
    artist: &str,
    title: &str,
    duration_s: Option<u64>,
) -> Result<LyricsData, String> {
    let client = lyrics_http_client();

    let mut req = client
        .get("https://lrclib.net/api/get")
        .query(&[("artist_name", artist), ("track_name", title)]);
    if let Some(d) = duration_s.filter(|&d| d > 0) {
        req = req.query(&[("duration", d.to_string())]);
    }

    let resp = req.send().await.map_err(|e| format!("Lyrics fetch failed: {e}"))?;
    if resp.status().as_u16() == 404 {
        return Ok(LyricsData::NotFound);
    }
    if !resp.status().is_success() {
        return Err(format!("Lyrics HTTP {}", resp.status()));
    }

    let val: Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid lyrics JSON: {e}"))?;

    if let Some(synced) = val.get("syncedLyrics").and_then(Value::as_str) {
        let parsed = parse_lrc(synced);
        if !parsed.is_empty() {
            return Ok(LyricsData::Synced(parsed));
        }
    }
    if let Some(plain) = val.get("plainLyrics").and_then(Value::as_str) {
        let lines: Vec<String> = plain.lines().map(|l| l.trim_end().to_string()).collect();
        if !lines.is_empty() {
            return Ok(LyricsData::Plain(lines));
        }
    }
    Ok(LyricsData::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_and_finds_active_line() {
        let lrc = "[00:12.50] First line\n[00:25.00] Second line\n";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 2);
        assert_eq!(active_lyric_index(&lines, 5.0), None);
        assert_eq!(active_lyric_index(&lines, 12.6), Some(0));
        assert_eq!(active_lyric_index(&lines, 26.0), Some(1));
    }
}
