use crate::model::{parse_duration_text, Playlist, Track};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserAuth {
    pub cookie: String,
    pub sapisid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub normalize: bool,
    #[serde(default = "default_true")]
    pub radio: bool,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub repeat: bool,
}

fn default_true() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            normalize: false,
            radio: true,
            shuffle: false,
            repeat: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthClientCredentials {
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthTokens {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

pub fn default_data_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("zither");
        }
    }
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from(".local/share"))
        .join("zither")
}

#[cfg(unix)]
fn set_private_perms(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_private_perms(_path: &Path) {}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T, private: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_string_pretty(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, body)?;
    if private {
        set_private_perms(&tmp);
    }
    fs::rename(&tmp, path)?;
    if private {
        set_private_perms(path);
    }
    Ok(())
}

fn parse_track_value(val: &serde_json::Value) -> Option<Track> {
    let obj = val.as_object()?;
    let id = obj.get("id")?.as_str()?.trim();
    if id.is_empty() {
        return None;
    }
    let title = obj
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| id.to_string());
    let artist = obj
        .get("artist")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "Unknown".to_string());
    let url = obj
        .get("url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={id}"));

    let duration = match obj.get("duration") {
        Some(serde_json::Value::Number(n)) => {
            if let Some(u) = n.as_u64() {
                Some(u)
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() && f >= 0.0 {
                    Some(f as u64)
                } else {
                    None
                }
            } else {
                None
            }
        }
        Some(serde_json::Value::String(s)) => parse_duration_text(s),
        _ => None,
    };

    Some(Track {
        id: id.to_string(),
        title,
        artist,
        url,
        duration,
    })
}

fn load_tracks_tolerant(path: &Path) -> Vec<Track> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    items.iter().filter_map(parse_track_value).collect()
}

fn load_playlists_tolerant(path: &Path) -> Vec<Playlist> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(name_raw) = obj.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let name = name_raw.trim();
        if name.is_empty() {
            continue;
        }
        let remote_id = obj
            .get("remote_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let tracks = obj
            .get("tracks")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(parse_track_value).collect())
            .unwrap_or_default();
        out.push(Playlist {
            name: name.to_string(),
            remote_id,
            tracks,
        });
    }
    out
}

fn load_search_history_tolerant(path: &Path) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut queries = Vec::new();
    for item in items {
        let Some(s) = item.as_str() else {
            continue;
        };
        let q = s.trim();
        if q.is_empty() {
            continue;
        }
        let key = q.to_lowercase();
        if seen.insert(key) {
            queries.push(q.to_string());
        }
    }
    queries
}

#[derive(Default)]
struct StoreData {
    history: Vec<Track>,
    saved: Vec<Track>,
    playlists: Vec<Playlist>,
    search_history: Vec<String>,
}

/// Persistent XDG data store for user library, playlists, query history, and OAuth tokens.
/// Never wiped by exit cache cleanup.
#[derive(Clone)]
pub struct LibraryStore {
    data_dir: PathBuf,
    inner: Arc<RwLock<StoreData>>,
}

impl LibraryStore {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let dir = data_dir.unwrap_or_else(default_data_dir);
        let history = load_tracks_tolerant(&dir.join("history.json"));
        let saved = load_tracks_tolerant(&dir.join("saved.json"));
        let playlists = load_playlists_tolerant(&dir.join("playlists.json"));
        let search_history = load_search_history_tolerant(&dir.join("search_history.json"));
        Self {
            data_dir: dir,
            inner: Arc::new(RwLock::new(StoreData {
                history,
                saved,
                playlists,
                search_history,
            })),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn load_settings(&self) -> AppSettings {
        let path = self.data_dir.join("settings.json");
        let Ok(raw) = fs::read_to_string(&path) else {
            return AppSettings::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &AppSettings) {
        let path = self.data_dir.join("settings.json");
        let _ = write_json_atomic(&path, settings, false);
    }

    pub fn history(&self) -> Vec<Track> {
        self.inner.read().map(|g| g.history.clone()).unwrap_or_default()
    }

    pub fn saved(&self) -> Vec<Track> {
        self.inner.read().map(|g| g.saved.clone()).unwrap_or_default()
    }

    pub fn playlists(&self) -> Vec<Playlist> {
        self.inner.read().map(|g| g.playlists.clone()).unwrap_or_default()
    }

    pub fn search_history(&self) -> Vec<String> {
        self.inner
            .read()
            .map(|g| g.search_history.clone())
            .unwrap_or_default()
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        self.inner
            .read()
            .map(|g| (g.saved.len(), g.playlists.len(), g.history.len()))
            .unwrap_or((0, 0, 0))
    }

    pub fn is_saved(&self, track_id: &str) -> bool {
        self.inner
            .read()
            .map(|g| g.saved.iter().any(|t| t.id == track_id))
            .unwrap_or(false)
    }

    pub fn get_playlist(&self, name: &str) -> Option<Playlist> {
        let key = name.trim().to_lowercase();
        self.inner.read().ok().and_then(|g| {
            g.playlists
                .iter()
                .find(|pl| pl.name.to_lowercase() == key)
                .cloned()
        })
    }

    pub fn record_play(&self, track: Track, max_items: usize) {
        if let Ok(mut g) = self.inner.write() {
            g.history.retain(|t| t.id != track.id);
            g.history.insert(0, track);
            g.history.truncate(max_items);
            let _ = write_json_atomic(&self.data_dir.join("history.json"), &g.history, false);
        }
    }

    pub fn toggle_saved(&self, track: Track) -> bool {
        if let Ok(mut g) = self.inner.write() {
            let now_saved = if g.saved.iter().any(|t| t.id == track.id) {
                g.saved.retain(|t| t.id != track.id);
                false
            } else {
                g.saved.insert(0, track);
                true
            };
            let _ = write_json_atomic(&self.data_dir.join("saved.json"), &g.saved, false);
            return now_saved;
        }
        false
    }

    pub fn record_search(&self, query: &str, max_items: usize) {
        let clean = query.trim();
        if clean.is_empty() {
            return;
        }
        let key = clean.to_lowercase();
        if let Ok(mut g) = self.inner.write() {
            g.search_history.retain(|q| q.to_lowercase() != key);
            g.search_history.insert(0, clean.to_string());
            g.search_history.truncate(max_items);
            let _ = write_json_atomic(
                &self.data_dir.join("search_history.json"),
                &g.search_history,
                false,
            );
        }
    }

    pub fn filter_search_history(&self, term: &str) -> Vec<String> {
        let needle = term.trim().to_lowercase();
        let Ok(g) = self.inner.read() else {
            return Vec::new();
        };
        if needle.is_empty() {
            return g.search_history.clone();
        }
        let mut prefixes = Vec::new();
        let mut contains = Vec::new();
        for q in &g.search_history {
            let ql = q.to_lowercase();
            if ql.starts_with(&needle) {
                prefixes.push(q.clone());
            } else if ql.contains(&needle) {
                contains.push(q.clone());
            }
        }
        prefixes.extend(contains);
        prefixes
    }

    pub fn remove_search_history(&self, query: &str) -> bool {
        let key = query.trim().to_lowercase();
        if let Ok(mut g) = self.inner.write() {
            let before = g.search_history.len();
            g.search_history.retain(|q| q.to_lowercase() != key);
            if g.search_history.len() != before {
                let _ = write_json_atomic(
                    &self.data_dir.join("search_history.json"),
                    &g.search_history,
                    false,
                );
                return true;
            }
        }
        false
    }

    /// Returns `(playlist, newly_created, newly_added_tracks_for_existing_remote)`
    pub fn create_playlist(
        &self,
        name: &str,
        tracks: Vec<Track>,
    ) -> Result<(Playlist, bool, Vec<Track>), String> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err("Playlist name cannot be empty".to_string());
        }
        let key = clean.to_lowercase();
        let mut g = self
            .inner
            .write()
            .map_err(|_| "Store lock poisoned".to_string())?;
        if let Some(existing) = g.playlists.iter_mut().find(|p| p.name.to_lowercase() == key) {
            let mut seen: HashSet<String> = existing.tracks.iter().map(|t| t.id.clone()).collect();
            let mut added = Vec::new();
            for t in tracks {
                if seen.insert(t.id.clone()) {
                    added.push(t.clone());
                    existing.tracks.push(t);
                }
            }
            let cloned = existing.clone();
            if !added.is_empty() {
                let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
            }
            return Ok((cloned, false, added));
        }
        let pl = Playlist {
            name: clean.to_string(),
            remote_id: None,
            tracks,
        };
        g.playlists.push(pl.clone());
        let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
        Ok((pl, true, Vec::new()))
    }

    pub fn save_playlist(&self, name: &str, tracks: Vec<Track>) -> Result<Playlist, String> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err("Playlist name cannot be empty".to_string());
        }
        let key = clean.to_lowercase();
        let mut g = self
            .inner
            .write()
            .map_err(|_| "Store lock poisoned".to_string())?;
        let pl = if let Some(existing) = g.playlists.iter_mut().find(|p| p.name.to_lowercase() == key) {
            existing.tracks = tracks;
            existing.clone()
        } else {
            let created = Playlist {
                name: clean.to_string(),
                remote_id: None,
                tracks,
            };
            g.playlists.push(created.clone());
            created
        };
        let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
        Ok(pl)
    }

    pub fn set_playlist_remote_id(&self, name: &str, remote_id: &str) {
        let key = name.trim().to_lowercase();
        if let Ok(mut g) = self.inner.write() {
            if let Some(pl) = g.playlists.iter_mut().find(|p| p.name.to_lowercase() == key) {
                pl.remote_id = Some(remote_id.to_string());
                let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
            }
        }
    }

    /// Returns `Some(remote_id)` if a playlist was removed, or `None` if not found.
    pub fn delete_playlist(&self, name: &str) -> Option<Option<String>> {
        let key = name.trim().to_lowercase();
        let mut g = self.inner.write().ok()?;
        let pos = g.playlists.iter().position(|p| p.name.to_lowercase() == key)?;
        let removed = g.playlists.remove(pos);
        let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
        Some(removed.remote_id)
    }

    /// Returns `(added, remote_id_if_linked, newly_created_remote_needed)`
    pub fn add_to_playlist(
        &self,
        playlist_name: &str,
        track: Track,
    ) -> (bool, Option<String>) {
        let key = playlist_name.trim().to_lowercase();
        let Ok(mut g) = self.inner.write() else {
            return (false, None);
        };
        if let Some(pl) = g.playlists.iter_mut().find(|p| p.name.to_lowercase() == key) {
            if pl.tracks.iter().any(|t| t.id == track.id) {
                return (false, pl.remote_id.clone());
            }
            let rid = pl.remote_id.clone();
            pl.tracks.push(track);
            let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
            return (true, rid);
        }
        let pl = Playlist {
            name: playlist_name.trim().to_string(),
            remote_id: None,
            tracks: vec![track],
        };
        g.playlists.push(pl);
        let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
        (true, None)
    }

    pub fn remove_from_playlist(
        &self,
        playlist_name: &str,
        track_id: &str,
    ) -> (bool, Option<String>) {
        let key = playlist_name.trim().to_lowercase();
        let Ok(mut g) = self.inner.write() else {
            return (false, None);
        };
        let Some(pl) = g.playlists.iter_mut().find(|p| p.name.to_lowercase() == key) else {
            return (false, None);
        };
        let before = pl.tracks.len();
        pl.tracks.retain(|t| t.id != track_id);
        if pl.tracks.len() == before {
            return (false, None);
        }
        let rid = pl.remote_id.clone();
        let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
        (true, rid)
    }

    pub fn merge_ytmusic_sync(
        &self,
        liked_tracks: Vec<Track>,
        hist_tracks: Vec<Track>,
        remote_playlists: Vec<Playlist>,
    ) {
        if let Ok(mut g) = self.inner.write() {
            let seen_saved: HashSet<String> = liked_tracks.iter().map(|t| t.id.clone()).collect();
            let mut merged_saved = liked_tracks;
            for t in &g.saved {
                if !seen_saved.contains(&t.id) {
                    merged_saved.push(t.clone());
                }
            }
            g.saved = merged_saved;
            let _ = write_json_atomic(&self.data_dir.join("saved.json"), &g.saved, false);

            let mut seen_hist = HashSet::new();
            let mut merged_hist = Vec::new();
            for t in hist_tracks.into_iter().chain(g.history.iter().cloned()) {
                if seen_hist.insert(t.id.clone()) {
                    merged_hist.push(t);
                }
            }
            merged_hist.truncate(50);
            g.history = merged_hist;
            let _ = write_json_atomic(&self.data_dir.join("history.json"), &g.history, false);

            let remote_names: HashSet<String> =
                remote_playlists.iter().map(|r| r.name.to_lowercase()).collect();
            let local_only: Vec<Playlist> = g
                .playlists
                .iter()
                .filter(|pl| pl.remote_id.is_none() && !remote_names.contains(&pl.name.to_lowercase()))
                .cloned()
                .collect();
            let mut merged_playlists = remote_playlists;
            merged_playlists.extend(local_only);
            g.playlists = merged_playlists;
            let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
        }
    }

    pub fn load_client_credentials(&self) -> Option<OAuthClientCredentials> {
        let env_id = std::env::var("ZITHER_YTMUSIC_CLIENT_ID")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let env_sec = std::env::var("ZITHER_YTMUSIC_CLIENT_SECRET")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let (Some(client_id), Some(client_secret)) = (env_id, env_sec) {
            return Some(OAuthClientCredentials {
                client_id,
                client_secret,
            });
        }
        let path = self.data_dir.join("oauth_client.json");
        let raw = fs::read_to_string(path).ok()?;
        let creds: OAuthClientCredentials = serde_json::from_str(&raw).ok()?;
        if creds.client_id.trim().is_empty() || creds.client_secret.trim().is_empty() {
            None
        } else {
            Some(OAuthClientCredentials {
                client_id: creds.client_id.trim().to_string(),
                client_secret: creds.client_secret.trim().to_string(),
            })
        }
    }

    pub fn save_client_credentials(
        &self,
        client_id: &str,
        client_secret: &str,
    ) -> Result<(), String> {
        let cid = client_id.trim();
        let csec = client_secret.trim();
        if cid.is_empty() || csec.is_empty() {
            return Err("Client ID and Client Secret cannot be empty".to_string());
        }
        let creds = OAuthClientCredentials {
            client_id: cid.to_string(),
            client_secret: csec.to_string(),
        };
        write_json_atomic(&self.data_dir.join("oauth_client.json"), &creds, true)
            .map_err(|e| e.to_string())
    }

    pub fn load_oauth_tokens(&self) -> Option<OAuthTokens> {
        let path = self.data_dir.join("oauth.json");
        let raw = fs::read_to_string(path).ok()?;
        let tokens: OAuthTokens = serde_json::from_str(&raw).ok()?;
        if tokens.access_token.trim().is_empty() {
            None
        } else {
            Some(tokens)
        }
    }

    pub fn save_oauth_tokens(&self, tokens: &OAuthTokens) -> Result<(), String> {
        write_json_atomic(&self.data_dir.join("oauth.json"), tokens, true)
            .map_err(|e| e.to_string())
    }

    pub fn delete_oauth_tokens(&self) {
        let path = self.data_dir.join("oauth.json");
        if path.exists() {
            let _ = fs::remove_file(path);
        }
    }

    pub fn load_browser_auth(&self) -> Option<BrowserAuth> {
        let path = self.data_dir.join("browser_auth.json");
        let raw = fs::read_to_string(path).ok()?;
        let auth: BrowserAuth = serde_json::from_str(&raw).ok()?;
        if auth.cookie.trim().is_empty() || auth.sapisid.trim().is_empty() {
            None
        } else {
            Some(auth)
        }
    }

    pub fn save_browser_auth(&self, auth: &BrowserAuth) -> Result<(), String> {
        write_json_atomic(&self.data_dir.join("browser_auth.json"), auth, true)
            .map_err(|e| e.to_string())
    }

    pub fn delete_browser_auth(&self) {
        let path = self.data_dir.join("browser_auth.json");
        if path.exists() {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_and_loads_app_settings() {
        let dir = tempfile::tempdir().unwrap();
        let store = LibraryStore::new(Some(dir.path().to_path_buf()));
        let settings = AppSettings {
            normalize: true,
            radio: false,
            shuffle: true,
            repeat: true,
        };
        store.save_settings(&settings);
        let loaded = store.load_settings();
        assert_eq!(loaded, settings);
    }
}
