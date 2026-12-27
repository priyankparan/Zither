use crate::model::{parse_artist_title, parse_duration_text, CollectionItem, CollectionKind, Track};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io;
use std::process::Stdio;
use std::time::Duration;
use url::Url;

const YTM_BASE: &str = "https://music.youtube.com/youtubei/v1";
const YTM_SONGS_SEARCH_PARAMS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";
const YTM_ARTISTS_SEARCH_PARAMS: &str = "EgWKAQIgAWoMEA4QChADEAQQCRAF";
const YTM_ALBUMS_SEARCH_PARAMS: &str = "EgWKAQIYAWoMEA4QChADEAQQCRAF";
const MAX_JSON_DEPTH: usize = 32;
const YTDLP_SEARCH_TIMEOUT: Duration = Duration::from_secs(15);

fn innertube_context() -> Value {
    json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": "1.20241120.01.00",
            "hl": "en",
            "gl": "US"
        },
        "user": {
            "lockedSafetyMode": false
        }
    })
}

#[derive(Clone)]
pub struct YTMusicClient {
    http: reqwest::Client,
}

impl Default for YTMusicClient {
    fn default() -> Self {
        Self::new()
    }
}

impl YTMusicClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) Zither/0.2")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { http }
    }

    async fn innertube_post(&self, endpoint: &str, mut body: Value) -> Result<Value, String> {
        if let Some(obj) = body.as_object_mut() {
            obj.entry("context").or_insert_with(innertube_context);
        }

        let url = format!("{YTM_BASE}/{endpoint}?prettyPrint=false");
        let resp = self
            .http
            .post(&url)
            .header("Origin", "https://music.youtube.com")
            .header("Referer", "https://music.youtube.com/")
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("YouTube Music request error: {e}"))?;

        if !resp.status().is_success() {
            let code = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            return Err(format!(
                "YouTube Music HTTP {code}: {}",
                txt.chars().take(180).collect::<String>()
            ));
        }

        resp.json::<Value>()
            .await
            .map_err(|e| format!("Invalid YouTube Music JSON: {e}"))
    }

    pub async fn search_songs(&self, query: &str, limit: usize) -> Result<Vec<Track>, String> {
        let resp = self
            .innertube_post(
                "search",
                json!({
                    "query": query,
                    "params": YTM_SONGS_SEARCH_PARAMS,
                }),
            )
            .await?;

        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        collect_renderer_tracks(&resp, &mut tracks, &mut seen, limit, 0);
        Ok(tracks)
    }

    pub async fn search_artists(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<CollectionItem>, String> {
        let resp = self
            .innertube_post(
                "search",
                json!({
                    "query": query,
                    "params": YTM_ARTISTS_SEARCH_PARAMS,
                }),
            )
            .await?;

        let mut items = Vec::new();
        let mut seen = HashSet::new();
        collect_collection_items(&resp, CollectionKind::Artist, &mut items, &mut seen, limit, 0);
        Ok(items)
    }

    pub async fn search_albums(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<CollectionItem>, String> {
        let resp = self
            .innertube_post(
                "search",
                json!({
                    "query": query,
                    "params": YTM_ALBUMS_SEARCH_PARAMS,
                }),
            )
            .await?;

        let mut items = Vec::new();
        let mut seen = HashSet::new();
        collect_collection_items(&resp, CollectionKind::Album, &mut items, &mut seen, limit, 0);
        Ok(items)
    }

    pub async fn get_browse_tracks(&self, browse_id: &str, limit: usize) -> Result<Vec<Track>, String> {
        let resp = self
            .innertube_post("browse", json!({ "browseId": browse_id }))
            .await?;

        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        collect_renderer_tracks(&resp, &mut tracks, &mut seen, limit, 0);
        Ok(tracks)
    }

    pub async fn get_radio_tracks(&self, seed_id: &str, limit: usize) -> Result<Vec<Track>, String> {
        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        seen.insert(seed_id.to_string());

        if let Ok(resp) = self
            .innertube_post(
                "next",
                json!({
                    "videoId": seed_id,
                    "playlistId": format!("RDAMVM{seed_id}"),
                    "isAudioOnly": true,
                }),
            )
            .await
        {
            collect_radio_tracks(&resp, &mut tracks, &mut seen, limit, 0);
        }

        if !tracks.is_empty() {
            return Ok(tracks);
        }

        let url = format!("https://music.youtube.com/watch?v={seed_id}&list=RDAMVM{seed_id}");
        let fallback = search_via_ytdlp(&url, limit + 1).await?;
        Ok(fallback
            .into_iter()
            .filter(|t| t.id != seed_id && t.duration.is_none_or(|d| d <= 900))
            .take(limit)
            .collect())
    }

    pub async fn get_playlist_tracks(
        &self,
        playlist_id: &str,
        limit: usize,
    ) -> Result<Vec<(Track, Option<String>)>, String> {
        let browse_id = if playlist_id.starts_with("VL")
            || playlist_id.starts_with("FE")
            || playlist_id == "LM"
        {
            playlist_id.to_string()
        } else {
            format!("VL{playlist_id}")
        };

        let resp = self
            .innertube_post("browse", json!({ "browseId": browse_id }))
            .await?;

        let mut items = Vec::new();
        let mut seen = HashSet::new();
        collect_renderer_tracks_with_set_id(&resp, &mut items, &mut seen, limit, 0);
        Ok(items)
    }
}

pub async fn search_tracks(
    query: &str,
    limit: usize,
    ytmusic: Option<&YTMusicClient>,
) -> Result<Vec<Track>, String> {
    let target = query.trim();
    if target.is_empty() {
        return Ok(Vec::new());
    }

    let is_url = target.starts_with("http://") || target.starts_with("https://");
    if is_url {
        if let Some(client) = ytmusic {
            if let Ok(url) = Url::parse(target) {
                if let Some((_, pl_id)) = url.query_pairs().find(|(k, _)| k == "list") {
                    if let Ok(items) = client.get_playlist_tracks(&pl_id, limit.max(100)).await {
                        if !items.is_empty() {
                            return Ok(items.into_iter().map(|(t, _)| t).collect());
                        }
                    }
                }
            }
        }
        return search_via_ytdlp(target, limit).await;
    }

    // Strictly YouTube Music songs — never fall back to generic YouTube ytsearch:
    let Some(client) = ytmusic else {
        return Err("YouTube Music client unavailable".to_string());
    };
    client.search_songs(target, limit).await
}

async fn search_via_ytdlp(target: &str, limit: usize) -> Result<Vec<Track>, String> {
    if !target.starts_with("http://") && !target.starts_with("https://") {
        return Err("Generic YouTube search is disabled; use YouTube Music API".to_string());
    }

    let mut cmd = tokio::process::Command::new("yt-dlp");
    cmd.args([
        target,
        "--flat-playlist",
        "--dump-single-json",
        "--no-warnings",
        "--no-cache-dir",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

    let child = cmd.spawn().map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            "yt-dlp not found in PATH".to_string()
        } else {
            format!("Failed to launch yt-dlp: {e}")
        }
    })?;

    let out = tokio::time::timeout(YTDLP_SEARCH_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "yt-dlp timed out after 15s".to_string())?
        .map_err(|e| format!("Failed to wait for yt-dlp: {e}"))?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || stdout.trim().is_empty() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("yt-dlp failed");
        return Err(msg.to_string());
    }

    let mut tracks = parse_ytdlp_json_str(&stdout)?;
    tracks.truncate(limit);
    Ok(tracks)
}

pub fn parse_ytdlp_json_str(raw: &str) -> Result<Vec<Track>, String> {
    let data: Value =
        serde_json::from_str(raw).map_err(|_| "Invalid JSON response from yt-dlp".to_string())?;
    let Some(obj) = data.as_object() else {
        return Ok(Vec::new());
    };

    let entries: Vec<&Value> = if let Some(arr) = obj.get("entries").and_then(Value::as_array) {
        arr.iter().collect()
    } else if obj.get("id").is_some() {
        vec![&data]
    } else {
        Vec::new()
    };

    let mut tracks = Vec::new();
    for entry in entries {
        let Some(eobj) = entry.as_object() else {
            continue;
        };
        let Some(vid_val) = eobj.get("id") else {
            continue;
        };
        let vid = match vid_val {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => continue,
        };
        if vid.is_empty() {
            continue;
        }
        let url_str = eobj
            .get("url")
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
            .map(str::to_string)
            .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={vid}"));

        let raw_title = eobj
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(&vid);
        let channel = eobj
            .get("channel")
            .or_else(|| eobj.get("uploader"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let (artist, title) = parse_artist_title(raw_title, channel);

        let duration = match eobj.get("duration") {
            Some(Value::Number(n)) => n
                .as_u64()
                .or_else(|| n.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f as u64)),
            _ => None,
        };

        tracks.push(Track {
            id: vid,
            title,
            artist,
            url: url_str,
            duration,
        });
    }
    Ok(tracks)
}

fn join_runs_text(val: &Value) -> String {
    let Some(runs) = val.get("runs").and_then(Value::as_array) else {
        return String::new();
    };
    runs.iter()
        .filter_map(|r| r.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("")
}

pub fn parse_innertube_responsive_item(item: &Value) -> Option<(Track, Option<String>)> {
    if !item.is_object() {
        return None;
    }
    let video_id = item
        .pointer("/playlistItemData/videoId")
        .or_else(|| item.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId"))
        .or_else(|| item.pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/navigationEndpoint/watchEndpoint/videoId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();

    let set_video_id = item
        .pointer("/playlistItemData/playlistSetVideoId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let title = item
        .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
        .map(join_runs_text)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| video_id.clone());

    let mut artists = Vec::new();
    let mut duration = None;

    if let Some(runs) = item
        .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs")
        .and_then(Value::as_array)
    {
        for run in runs {
            let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if text.is_empty() || text == "•" || text == "·" || text == "&" || text == "," {
                continue;
            }
            let has_browse = run
                .pointer("/navigationEndpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)
                .is_some();
            if let Some(parsed_dur) = parse_duration_text(text) {
                duration = Some(parsed_dur);
            } else if (has_browse || artists.is_empty())
                && !text.ends_with("views")
                && !text.ends_with("plays")
            {
                artists.push(text.to_string());
            }
        }
    }

    if duration.is_none() {
        if let Some(fixed_cols) = item.get("fixedColumns").and_then(Value::as_array) {
            for col in fixed_cols {
                if let Some(text) = col.pointer("/musicResponsiveListItemFixedColumnRenderer/text") {
                    let s = join_runs_text(text);
                    if let Some(d) = parse_duration_text(&s) {
                        duration = Some(d);
                        break;
                    }
                }
            }
        }
    }

    let artist = if artists.is_empty() {
        "Unknown".to_string()
    } else {
        artists.join(", ")
    };

    Some((
        Track {
            id: video_id.clone(),
            title,
            artist,
            url: format!("https://music.youtube.com/watch?v={video_id}"),
            duration,
        },
        set_video_id,
    ))
}

fn parse_playlist_panel_video_renderer(item: &Value) -> Option<Track> {
    let vid = item.get("videoId")?.as_str()?.trim();
    if vid.is_empty() {
        return None;
    }
    let title = item
        .get("title")
        .map(join_runs_text)
        .unwrap_or_default()
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    let artist = item
        .get("longBylineText")
        .or_else(|| item.get("shortBylineText"))
        .and_then(|v| v.get("runs"))
        .and_then(Value::as_array)
        .and_then(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .map(str::trim)
                .find(|s| !s.is_empty() && *s != "•" && *s != ",")
                .map(str::to_string)
        })
        .unwrap_or_else(|| "YouTube Music".to_string());
    let duration = item
        .get("lengthText")
        .map(join_runs_text)
        .and_then(|s| parse_duration_text(&s));
    if duration.is_some_and(|d| d > 900) {
        return None;
    }
    Some(Track {
        id: vid.to_string(),
        title,
        artist,
        url: format!("https://music.youtube.com/watch?v={vid}"),
        duration,
    })
}

fn collect_radio_tracks(
    node: &Value,
    out: &mut Vec<Track>,
    seen: &mut HashSet<String>,
    limit: usize,
    depth: usize,
) {
    if depth >= MAX_JSON_DEPTH || out.len() >= limit {
        return;
    }
    match node {
        Value::Object(map) => {
            if let Some(item) = map.get("playlistPanelVideoRenderer") {
                if let Some(track) = parse_playlist_panel_video_renderer(item) {
                    if seen.insert(track.id.clone()) {
                        out.push(track);
                        if out.len() >= limit {
                            return;
                        }
                    }
                }
            }
            for v in map.values() {
                collect_radio_tracks(v, out, seen, limit, depth + 1);
                if out.len() >= limit {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_radio_tracks(v, out, seen, limit, depth + 1);
                if out.len() >= limit {
                    return;
                }
            }
        }
        _ => {}
    }
}

fn collect_renderer_tracks(
    node: &Value,
    out: &mut Vec<Track>,
    seen: &mut HashSet<String>,
    limit: usize,
    depth: usize,
) {
    if depth >= MAX_JSON_DEPTH || out.len() >= limit {
        return;
    }
    match node {
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                if let Some((track, _)) = parse_innertube_responsive_item(item) {
                    if seen.insert(track.id.clone()) {
                        out.push(track);
                        if out.len() >= limit {
                            return;
                        }
                    }
                }
            }
            for v in map.values() {
                collect_renderer_tracks(v, out, seen, limit, depth + 1);
                if out.len() >= limit {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_renderer_tracks(v, out, seen, limit, depth + 1);
                if out.len() >= limit {
                    return;
                }
            }
        }
        _ => {}
    }
}

fn collect_renderer_tracks_with_set_id(
    node: &Value,
    out: &mut Vec<(Track, Option<String>)>,
    seen: &mut HashSet<String>,
    limit: usize,
    depth: usize,
) {
    if depth >= MAX_JSON_DEPTH || out.len() >= limit {
        return;
    }
    match node {
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                if let Some((track, set_id)) = parse_innertube_responsive_item(item) {
                    if seen.insert(track.id.clone()) {
                        out.push((track, set_id));
                        if out.len() >= limit {
                            return;
                        }
                    }
                }
            }
            for v in map.values() {
                collect_renderer_tracks_with_set_id(v, out, seen, limit, depth + 1);
                if out.len() >= limit {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_renderer_tracks_with_set_id(v, out, seen, limit, depth + 1);
                if out.len() >= limit {
                    return;
                }
            }
        }
        _ => {}
    }
}

fn collect_collection_items(
    node: &Value,
    kind: CollectionKind,
    out: &mut Vec<CollectionItem>,
    seen: &mut HashSet<String>,
    limit: usize,
    depth: usize,
) {
    if depth >= MAX_JSON_DEPTH || out.len() >= limit {
        return;
    }
    match node {
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                if let Some(browse_id) = item
                    .pointer("/navigationEndpoint/browseEndpoint/browseId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    let name = item
                        .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
                        .map(join_runs_text)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let subtitle = item
                        .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text")
                        .map(join_runs_text)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if !name.is_empty() && seen.insert(browse_id.to_string()) {
                        out.push(CollectionItem {
                            kind,
                            name,
                            subtitle,
                            browse_id: browse_id.to_string(),
                        });
                        if out.len() >= limit {
                            return;
                        }
                    }
                }
            }
            for v in map.values() {
                collect_collection_items(v, kind, out, seen, limit, depth + 1);
                if out.len() >= limit {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_collection_items(v, kind, out, seen, limit, depth + 1);
                if out.len() >= limit {
                    return;
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ytm_radio_panel_and_filters_long_compilations() {
        let song = serde_json::json!({
            "videoId": "abc123",
            "title": { "runs": [{ "text": "Yellow" }] },
            "longBylineText": { "runs": [{ "text": "Coldplay" }, { "text": " • " }, { "text": "Parachutes" }] },
            "lengthText": { "runs": [{ "text": "4:27" }] }
        });
        let track = parse_playlist_panel_video_renderer(&song).expect("valid song");
        assert_eq!(track.artist, "Coldplay");
        assert_eq!(track.title, "Yellow");
        assert_eq!(track.duration, Some(267));
        assert_eq!(track.url, "https://music.youtube.com/watch?v=abc123");

        let compilation = serde_json::json!({
            "videoId": "long999",
            "title": { "runs": [{ "text": "3 Hour Chill Mix" }] },
            "longBylineText": { "runs": [{ "text": "Random Channel" }] },
            "lengthText": { "runs": [{ "text": "3:00:00" }] }
        });
        assert!(parse_playlist_panel_video_renderer(&compilation).is_none());
    }

    #[test]
    fn collect_helpers_respect_max_json_depth() {
        let wrap_deep = |leaf: Value| {
            let mut v = leaf;
            for _ in 0..(MAX_JSON_DEPTH + 5) {
                v = serde_json::json!({ "nested": [v] });
            }
            v
        };

        let radio_leaf = serde_json::json!({
            "playlistPanelVideoRenderer": {
                "videoId": "deep1",
                "title": { "runs": [{ "text": "Deep Track" }] },
                "longBylineText": { "runs": [{ "text": "Artist" }] },
                "lengthText": { "runs": [{ "text": "3:00" }] }
            }
        });
        let item_leaf = serde_json::json!({
            "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": "deep2", "playlistSetVideoId": "set2" },
                "navigationEndpoint": { "browseEndpoint": { "browseId": "UCdeep" } },
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Deep Song" }] } } },
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist" }, { "text": " • " }, { "text": "2:00" }] } } }
                ]
            }
        });

        let deep_radio = wrap_deep(radio_leaf);
        let deep_item = wrap_deep(item_leaf);

        let mut radio_out = Vec::new();
        let mut seen = HashSet::new();
        collect_radio_tracks(&deep_radio, &mut radio_out, &mut seen, 10, 0);
        assert!(radio_out.is_empty());

        let mut tracks_out = Vec::new();
        seen.clear();
        collect_renderer_tracks(&deep_item, &mut tracks_out, &mut seen, 10, 0);
        assert!(tracks_out.is_empty());

        let mut set_out = Vec::new();
        seen.clear();
        collect_renderer_tracks_with_set_id(&deep_item, &mut set_out, &mut seen, 10, 0);
        assert!(set_out.is_empty());

        let mut col_out = Vec::new();
        seen.clear();
        collect_collection_items(
            &deep_item,
            CollectionKind::Artist,
            &mut col_out,
            &mut seen,
            10,
            0,
        );
        assert!(col_out.is_empty());
    }

    #[test]
    fn collect_and_ytdlp_truncate_to_limit() {
        let make_item = |id: &str| {
            serde_json::json!({
                "musicResponsiveListItemRenderer": {
                    "playlistItemData": { "videoId": id },
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": id }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist" }] } } }
                    ]
                }
            })
        };
        let tree = serde_json::json!({
            "items": [make_item("v1"), make_item("v2"), make_item("v3")]
        });
        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        collect_renderer_tracks(&tree, &mut tracks, &mut seen, 2, 0);
        assert_eq!(tracks.len(), 2);

        let raw = serde_json::json!({
            "entries": [
                { "id": "a", "title": "A", "duration": 100 },
                { "id": "b", "title": "B", "duration": 120 },
                { "id": "c", "title": "C", "duration": 140 }
            ]
        })
        .to_string();
        let mut ytdlp_tracks = parse_ytdlp_json_str(&raw).unwrap();
        assert_eq!(ytdlp_tracks.len(), 3);
        ytdlp_tracks.truncate(2);
        assert_eq!(ytdlp_tracks.len(), 2);
        assert_eq!(ytdlp_tracks[0].id, "a");
        assert_eq!(ytdlp_tracks[1].id, "b");
    }
}
