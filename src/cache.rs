use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
struct CachedStream {
    url: String,
    expires_at: Instant,
}

/// Manages all ephemeral runtime caches (in-memory stream URLs, XDG cache dir,
/// and temporary mpv IPC sockets) and guarantees complete teardown on exit.
#[derive(Clone)]
pub struct CacheManager {
    inner: Arc<CacheInner>,
}

struct CacheInner {
    cache_dir: PathBuf,
    temp_paths: Mutex<Vec<PathBuf>>,
    stream_urls: Mutex<HashMap<String, CachedStream>>,
}

impl CacheManager {
    pub fn new(cache_dir: Option<PathBuf>) -> Self {
        let dir = cache_dir.unwrap_or_else(default_cache_dir);
        let pid = std::process::id();
        let default_sock = std::env::temp_dir().join(format!("zither-mpv-{pid}.sock"));
        Self {
            inner: Arc::new(CacheInner {
                cache_dir: dir,
                temp_paths: Mutex::new(vec![default_sock]),
                stream_urls: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn cache_dir(&self) -> &Path {
        &self.inner.cache_dir
    }

    pub fn mpv_socket_path(&self) -> PathBuf {
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("zither-mpv-{pid}.sock"));
        self.register_temp_path(path.clone());
        path
    }

    pub fn register_temp_path(&self, path: PathBuf) {
        if let Ok(mut guard) = self.inner.temp_paths.lock() {
            if !guard.iter().any(|p| p == &path) {
                guard.push(path);
            }
        }
    }

    pub fn get_stream_url(&self, video_id: &str) -> Option<String> {
        let mut guard = self.inner.stream_urls.lock().ok()?;
        let now = Instant::now();
        if let Some(entry) = guard.get(video_id) {
            if entry.expires_at > now {
                return Some(entry.url.clone());
            }
        }
        guard.remove(video_id);
        None
    }

    pub fn put_stream_url(&self, video_id: &str, url: String, ttl: Duration) {
        if let Ok(mut guard) = self.inner.stream_urls.lock() {
            guard.insert(
                video_id.to_string(),
                CachedStream {
                    url,
                    expires_at: Instant::now() + ttl,
                },
            );
        }
    }

    pub fn invalidate_stream_url(&self, video_id: &str) {
        if let Ok(mut guard) = self.inner.stream_urls.lock() {
            guard.remove(video_id);
        }
    }

    pub fn stream_cache_len(&self) -> usize {
        self.inner
            .stream_urls
            .lock()
            .map(|g| g.len())
            .unwrap_or(0)
    }

    /// Purge all ephemeral caches:
    /// - in-memory resolved stream URL cache
    /// - registered temp files and `/tmp/zither-*` artifacts owned by this pid
    /// - `$XDG_CACHE_HOME/zither` directory and all nested files
    /// Never touches `$XDG_DATA_HOME/zither`.
    pub fn clear_all(&self) {
        if let Ok(mut streams) = self.inner.stream_urls.lock() {
            streams.clear();
        }

        if let Ok(paths) = self.inner.temp_paths.lock() {
            for p in paths.iter() {
                remove_path_best_effort(p);
            }
        }

        // Sweep any leftover `/tmp/zither-<pid>*` temp artifacts from this process
        let pid_prefix = format!("zither-mpv-{}.", std::process::id());
        let pid_tmp_prefix = format!("zither-{}-", std::process::id());
        if let Ok(entries) = fs::read_dir(std::env::temp_dir()) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if name.starts_with(&pid_prefix) || name.starts_with(&pid_tmp_prefix) {
                        remove_path_best_effort(&entry.path());
                    }
                }
            }
        }

        if self.inner.cache_dir.exists() {
            let _ = fs::remove_dir_all(&self.inner.cache_dir);
        }
    }
}

/// RAII guard guaranteeing cache cleanup whenever the application exits or unwinds.
pub struct CacheGuard {
    cache: CacheManager,
}

impl CacheGuard {
    pub fn new(cache: CacheManager) -> Self {
        Self { cache }
    }
}

impl Drop for CacheGuard {
    fn drop(&mut self) {
        self.cache.clear_all();
    }
}

pub fn default_cache_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("zither");
        }
    }
    dirs::cache_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("zither-cache"))
        .join("zither")
}

fn remove_path_best_effort(path: &Path) {
    if !path.exists() {
        return;
    }
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    } else {
        let _ = fs::remove_file(path);
    }
}
