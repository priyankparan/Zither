use crate::model::{parse_duration_text, Playlist, Track};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

pub const MAX_SESSION_QUEUE: usize = 200;
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    #[serde(default)]
    pub queue: Vec<Track>,
    #[serde(default)]
    pub current_index: Option<usize>,
    #[serde(default)]
    pub position: f64,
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
    #[serde(default)]
    pub repeat_one: bool,
    #[serde(default = "default_quality")]
    pub quality: String,
}

fn default_true() -> bool {
    true
}

fn default_quality() -> String {
    "best".to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            normalize: false,
            radio: true,
            shuffle: false,
            repeat: false,
            repeat_one: false,
            quality: default_quality(),
        }
    }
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
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data.json");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{name}.tmp.{}.{seq}", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
        drop(file);
        if private {
            set_private_perms(&tmp);
        }
        fs::rename(&tmp, path)?;
        if private {
            set_private_perms(path);
        }
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

pub fn cap_session_state(session: &SessionState, max_len: usize) -> SessionState {
    if max_len == 0 {
        return SessionState {
            queue: Vec::new(),
            current_index: None,
            position: session.position,
        };
    }
    let len = session.queue.len();
    if len <= max_len {
        return session.clone();
    }
    let idx = session.current_index.unwrap_or(0).min(len - 1);
    let half = max_len / 2;
    let start = if idx <= half {
        0
    } else if idx + (max_len - half) >= len {
        len.saturating_sub(max_len)
    } else {
        idx - half
    };
    let end = (start + max_len).min(len);
    SessionState {
        queue: session.queue[start..end].to_vec(),
        current_index: session
            .current_index
            .map(|ci| ci.saturating_sub(start).min(end - start - 1)),
        position: session.position,
    }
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

/// Persistent XDG data store for user library, playlists, and query history.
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

    pub fn load_session(&self) -> SessionState {
        let path = self.data_dir.join("session.json");
        let Ok(raw) = fs::read_to_string(&path) else {
            return SessionState::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save_session(&self, session: &SessionState) {
        let path = self.data_dir.join("session.json");
        let capped = cap_session_state(session, MAX_SESSION_QUEUE);
        let _ = write_json_atomic(&path, &capped, false);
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

    pub fn rename_playlist(&self, old_name: &str, new_name: &str) -> Result<Playlist, String> {
        let old_key = old_name.trim().to_lowercase();
        let clean_new = new_name.trim();
        if clean_new.is_empty() {
            return Err("Playlist name cannot be empty".to_string());
        }
        let new_key = clean_new.to_lowercase();
        let mut g = self
            .inner
            .write()
            .map_err(|_| "Store lock poisoned".to_string())?;
        let Some(idx) = g.playlists.iter().position(|p| p.name.to_lowercase() == old_key) else {
            return Err(format!("Playlist '{old_name}' not found"));
        };
        if g.playlists
            .iter()
            .enumerate()
            .any(|(i, p)| i != idx && p.name.to_lowercase() == new_key)
        {
            return Err(format!("Playlist '{clean_new}' already exists"));
        }
        g.playlists[idx].name = clean_new.to_string();
        let updated = g.playlists[idx].clone();
        let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
        Ok(updated)
    }

    pub fn reorder_playlist_track(
        &self,
        playlist_name: &str,
        from_idx: usize,
        to_idx: usize,
    ) -> Result<Vec<Track>, String> {
        let key = playlist_name.trim().to_lowercase();
        let mut g = self
            .inner
            .write()
            .map_err(|_| "Store lock poisoned".to_string())?;
        let Some(pl) = g.playlists.iter_mut().find(|p| p.name.to_lowercase() == key) else {
            return Err(format!("Playlist '{playlist_name}' not found"));
        };
        let len = pl.tracks.len();
        if from_idx >= len || to_idx >= len {
            return Err(format!(
                "Track index out of bounds (from={from_idx}, to={to_idx}, len={len})"
            ));
        }
        if from_idx != to_idx {
            let track = pl.tracks.remove(from_idx);
            pl.tracks.insert(to_idx, track);
            let updated = pl.tracks.clone();
            let _ = write_json_atomic(&self.data_dir.join("playlists.json"), &g.playlists, false);
            return Ok(updated);
        }
        Ok(pl.tracks.clone())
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
            repeat_one: false,
            quality: "160 kbps".to_string(),
        };
        store.save_settings(&settings);
        let loaded = store.load_settings();
        assert_eq!(loaded, settings);
    }

    #[test]
    fn persists_and_loads_session_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = LibraryStore::new(Some(dir.path().to_path_buf()));
        assert_eq!(store.load_session(), SessionState::default());

        let session = SessionState {
            queue: vec![Track::new("abc", "Song", "Artist", "https://example.com/abc", Some(200))],
            current_index: Some(0),
            position: 45.5,
        };
        store.save_session(&session);
        assert_eq!(store.load_session(), session);
    }

    #[test]
    fn renames_and_reorders_playlist_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let store = LibraryStore::new(Some(dir.path().to_path_buf()));
        let t1 = Track::new("1", "One", "A", "https://example.com/1", Some(100));
        let t2 = Track::new("2", "Two", "B", "https://example.com/2", Some(120));
        let t3 = Track::new("3", "Three", "C", "https://example.com/3", Some(140));
        store.create_playlist("Chill", vec![t1.clone(), t2.clone(), t3.clone()]).unwrap();
        store.create_playlist("Focus", vec![]).unwrap();

        assert!(store.rename_playlist("Chill", "").is_err());
        assert!(store.rename_playlist("Chill", "focus").is_err());
        assert!(store.rename_playlist("Missing", "New").is_err());
        let renamed = store.rename_playlist("chill", "Late Night").unwrap();
        assert_eq!(renamed.name, "Late Night");
        assert!(store.get_playlist("Chill").is_none());
        assert!(store.get_playlist("Late Night").is_some());

        assert!(store.reorder_playlist_track("Late Night", 0, 5).is_err());
        let reordered = store.reorder_playlist_track("Late Night", 2, 0).unwrap();
        assert_eq!(reordered.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["3", "1", "2"]);
    }

    #[test]
    fn cap_session_state_centers_around_current_index() {
        let queue: Vec<Track> = (0..300)
            .map(|i| Track::new(format!("t{i}"), "Song", "Artist", "https://example.com", Some(100)))
            .collect();

        // Centered in the middle
        let mid = cap_session_state(
            &SessionState {
                queue: queue.clone(),
                current_index: Some(150),
                position: 12.0,
            },
            200,
        );
        assert_eq!(mid.queue.len(), 200);
        assert_eq!(mid.current_index, Some(100));
        assert_eq!(mid.queue[mid.current_index.unwrap()].id, "t150");
        assert_eq!(mid.position, 12.0);

        // Near start
        let start = cap_session_state(
            &SessionState {
                queue: queue.clone(),
                current_index: Some(10),
                position: 0.0,
            },
            200,
        );
        assert_eq!(start.queue.len(), 200);
        assert_eq!(start.current_index, Some(10));
        assert_eq!(start.queue[0].id, "t0");

        // Near end
        let end = cap_session_state(
            &SessionState {
                queue,
                current_index: Some(295),
                position: 0.0,
            },
            200,
        );
        assert_eq!(end.queue.len(), 200);
        assert_eq!(end.queue[end.current_index.unwrap()].id, "t295");
        assert_eq!(end.queue[199].id, "t299");
    }

    #[test]
    fn write_json_atomic_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("settings.json");
        write_json_atomic(&target, &AppSettings::default(), false).unwrap();
        write_json_atomic(&target, &AppSettings::default(), false).unwrap();
        let entries: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["settings.json"]);
    }
}
