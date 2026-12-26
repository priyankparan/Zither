use reqwest::Client;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const MAX_LYRICS_CACHE_ENTRIES: usize = 256;
const NOT_FOUND_TTL: Duration = Duration::from_secs(5 * 60);

struct CachedLyricsEntry {
    data: LyricsData,
    expires_at: Option<Instant>,
}

struct LyricsCache {
    order: VecDeque<String>,
    entries: HashMap<String, CachedLyricsEntry>,
}

impl LyricsCache {
    fn new() -> Self {
        Self {
            order: VecDeque::new(),
            entries: HashMap::new(),
        }
    }

    fn get(&mut self, track_id: &str) -> Option<LyricsData> {
        let now = Instant::now();
        let expired = self
            .entries
            .get(track_id)
            .and_then(|e| e.expires_at)
            .is_some_and(|exp| exp <= now);
        if expired {
            self.remove(track_id);
            return None;
        }
        let data = self.entries.get(track_id)?.data.clone();
        self.order.retain(|k| k != track_id);
        self.order.push_back(track_id.to_string());
        Some(data)
    }

    fn insert(&mut self, track_id: &str, data: LyricsData) {
        let now = Instant::now();
        if self.entries.len() >= MAX_LYRICS_CACHE_ENTRIES {
            self.entries
                .retain(|_, v| v.expires_at.is_none_or(|exp| exp > now));
            self.order.retain(|k| self.entries.contains_key(k));
        }

        let expires_at = match data {
            LyricsData::NotFound => Some(now + NOT_FOUND_TTL),
            LyricsData::Synced(_) | LyricsData::Plain(_) => None,
        };

        if self.entries.contains_key(track_id) {
            self.order.retain(|k| k != track_id);
        } else {
            while self.entries.len() >= MAX_LYRICS_CACHE_ENTRIES {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(track_id.to_string());
        self.entries
            .insert(track_id.to_string(), CachedLyricsEntry { data, expires_at });
    }

    fn remove(&mut self, track_id: &str) {
        self.entries.remove(track_id);
        self.order.retain(|k| k != track_id);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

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

fn lyrics_cache() -> &'static Mutex<LyricsCache> {
    static CACHE: OnceLock<Mutex<LyricsCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(LyricsCache::new()))
}

pub fn cached_lyrics(track_id: &str) -> Option<LyricsData> {
    if track_id.is_empty() {
        return None;
    }
    lyrics_cache().lock().ok()?.get(track_id)
}

pub fn cache_lyrics(track_id: &str, data: LyricsData) {
    if track_id.is_empty() {
        return;
    }
    if let Ok(mut guard) = lyrics_cache().lock() {
        guard.insert(track_id, data);
    }
}

pub fn clear_lyrics_cache() {
    if let Ok(mut guard) = lyrics_cache().lock() {
        guard.clear();
    }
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

fn parse_lyrics_value(val: &Value) -> Option<LyricsData> {
    if let Some(synced) = val.get("syncedLyrics").and_then(Value::as_str) {
        let parsed = parse_lrc(synced);
        if !parsed.is_empty() {
            return Some(LyricsData::Synced(parsed));
        }
    }
    if let Some(plain) = val.get("plainLyrics").and_then(Value::as_str) {
        let lines: Vec<String> = plain.lines().map(|l| l.trim_end().to_string()).collect();
        if lines.iter().any(|l| !l.trim().is_empty()) {
            return Some(LyricsData::Plain(lines));
        }
    }
    None
}

pub fn clean_lyrics_query(artist: &str, title: &str) -> String {
    let mut t = title.to_string();
    loop {
        let before = t.clone();
        t = strip_trailing_bracketed(&t);
        if let Some((base, suffix)) = t.rsplit_once(" - ") {
            let s = suffix.to_ascii_lowercase();
            if s.contains("remaster")
                || s.contains("official")
                || s.contains("audio")
                || s.contains("video")
                || s.contains("lyric")
                || s.contains("version")
                || s.contains("edit")
                || s.contains("mix")
                || s.contains("feat")
                || s.contains("ft.")
            {
                t = base.trim().to_string();
            }
        }
        if t == before {
            break;
        }
    }
    let a = artist.trim();
    let t = t.trim();
    if a.is_empty() {
        t.to_string()
    } else if t.is_empty() {
        a.to_string()
    } else {
        format!("{a} {t}")
    }
}

fn strip_trailing_bracketed(s: &str) -> String {
    let trimmed = s.trim_end();
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some(stripped) = trimmed.strip_suffix(close) {
            if let Some(idx) = stripped.rfind(open) {
                let inner = stripped[idx + 1..].to_ascii_lowercase();
                if inner.contains("feat")
                    || inner.contains("ft.")
                    || inner.contains("official")
                    || inner.contains("audio")
                    || inner.contains("video")
                    || inner.contains("lyric")
                    || inner.contains("remaster")
                    || inner.contains("hd")
                    || inner.contains("4k")
                    || inner.contains("mv")
                    || inner.contains("visualizer")
                    || inner.contains("bonus")
                    || inner.contains("deluxe")
                    || inner.contains("explicit")
                    || inner.contains("clean")
                {
                    return stripped[..idx].trim_end().to_string();
                }
            }
        }
    }
    trimmed.to_string()
}

pub fn pick_best_search_result(results: &[Value], duration_s: Option<u64>) -> LyricsData {
    let mut best: Option<(u8, u64, LyricsData)> = None;
    for item in results {
        let Some(data) = parse_lyrics_value(item) else {
            continue;
        };
        let sync_rank: u8 = match &data {
            LyricsData::Synced(_) => 0,
            LyricsData::Plain(_) => 1,
            LyricsData::NotFound => continue,
        };
        let dur_diff = match (duration_s.filter(|&d| d > 0), item.get("duration").and_then(Value::as_f64)) {
            (Some(want), Some(got)) if got.is_finite() && got >= 0.0 => {
                (got.round() as u64).abs_diff(want)
            }
            _ => 10_000,
        };
        let key = (sync_rank, dur_diff);
        let replace = match &best {
            None => true,
            Some((best_sync, best_diff, _)) => key < (*best_sync, *best_diff),
        };
        if replace {
            best = Some((sync_rank, dur_diff, data));
        }
    }
    best.map(|(_, _, d)| d).unwrap_or(LyricsData::NotFound)
}

async fn search_lyrics_fallback(
    client: &Client,
    artist: &str,
    title: &str,
    duration_s: Option<u64>,
) -> Result<LyricsData, String> {
    let query = clean_lyrics_query(artist, title);
    if query.is_empty() {
        return Ok(LyricsData::NotFound);
    }
    let resp = client
        .get("https://lrclib.net/api/search")
        .query(&[("q", query.as_str())])
        .send()
        .await
        .map_err(|e| format!("Lyrics search failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Lyrics search HTTP {}", resp.status()));
    }
    let val: Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid lyrics search JSON: {e}"))?;
    let Some(items) = val.as_array() else {
        return Ok(LyricsData::NotFound);
    };
    Ok(pick_best_search_result(items, duration_s))
}

pub async fn fetch_lyrics_for_track(
    track_id: &str,
    artist: &str,
    title: &str,
    duration_s: Option<u64>,
) -> Result<LyricsData, String> {
    if let Some(hit) = cached_lyrics(track_id) {
        return Ok(hit);
    }
    let data = fetch_lyrics(artist, title, duration_s).await?;
    cache_lyrics(track_id, data.clone());
    Ok(data)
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
        return search_lyrics_fallback(client, artist, title, duration_s).await;
    }
    if !resp.status().is_success() {
        return Err(format!("Lyrics HTTP {}", resp.status()));
    }

    let val: Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid lyrics JSON: {e}"))?;

    if let Some(data) = parse_lyrics_value(&val) {
        return Ok(data);
    }
    search_lyrics_fallback(client, artist, title, duration_s).await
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

    #[test]
    fn cleans_youtube_noise_from_lyrics_query() {
        assert_eq!(
            clean_lyrics_query("Linkin Park", "Numb (Official Video)"),
            "Linkin Park Numb"
        );
        assert_eq!(
            clean_lyrics_query("The Weeknd", "Blinding Lights (feat. Someone) - Remastered 2020"),
            "The Weeknd Blinding Lights"
        );
    }

    #[test]
    fn picks_synced_and_closest_duration_from_search_results() {
        let items = vec![
            serde_json::json!({
                "duration": 180.0,
                "plainLyrics": "plain line"
            }),
            serde_json::json!({
                "duration": 240.0,
                "syncedLyrics": "[00:01.00] far"
            }),
            serde_json::json!({
                "duration": 185.0,
                "syncedLyrics": "[00:01.00] close"
            }),
        ];
        match pick_best_search_result(&items, Some(186)) {
            LyricsData::Synced(lines) => assert_eq!(lines[0].text, "close"),
            other => panic!("expected synced, got {other:?}"),
        }
    }

    #[test]
    fn caches_lyrics_in_memory_by_track_id() {
        let id = "test-lyrics-cache-id-1";
        let data = LyricsData::Plain(vec!["hello".to_string()]);
        cache_lyrics(id, data.clone());
        assert_eq!(cached_lyrics(id), Some(data));
    }

    #[test]
    fn lyrics_cache_bounds_size_evicts_oldest_and_expires_not_found() {
        let mut cache = LyricsCache::new();
        for i in 0..(MAX_LYRICS_CACHE_ENTRIES + 5) {
            cache.insert(&format!("t-{i}"), LyricsData::Plain(vec![format!("line-{i}")]));
        }
        assert_eq!(cache.entries.len(), MAX_LYRICS_CACHE_ENTRIES);
        assert_eq!(cache.order.len(), MAX_LYRICS_CACHE_ENTRIES);
        assert_eq!(cache.get("t-0"), None);
        assert_eq!(
            cache.get(&format!("t-{}", MAX_LYRICS_CACHE_ENTRIES + 4)),
            Some(LyricsData::Plain(vec![format!(
                "line-{}",
                MAX_LYRICS_CACHE_ENTRIES + 4
            )]))
        );

        cache.insert("missing", LyricsData::NotFound);
        assert_eq!(cache.get("missing"), Some(LyricsData::NotFound));
        if let Some(entry) = cache.entries.get_mut("missing") {
            entry.expires_at = Some(Instant::now() - Duration::from_secs(1));
        }
        assert_eq!(cache.get("missing"), None);

        cache.clear();
        assert!(cache.entries.is_empty());
        assert!(cache.order.is_empty());
    }
}
