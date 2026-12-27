use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

pub const MAX_CACHED_AUDIO_FILES: usize = 15;
pub const MAX_CACHED_AUDIO_BYTES: u64 = 200 * 1024 * 1024;
pub const STALE_PART_FILE_AGE: Duration = Duration::from_secs(10 * 60);

/// Manages all ephemeral runtime caches (XDG cache dir and temporary mpv IPC sockets)
/// and guarantees complete teardown on exit.
#[derive(Clone)]
pub struct CacheManager {
    inner: Arc<CacheInner>,
}

struct CacheInner {
    cache_dir: PathBuf,
    temp_paths: Mutex<HashSet<PathBuf>>,
}

impl CacheManager {
    pub fn new(cache_dir: Option<PathBuf>) -> Self {
        let dir = cache_dir.unwrap_or_else(default_cache_dir);
        let pid = std::process::id();
        let default_sock = std::env::temp_dir().join(format!("zither-mpv-{pid}.sock"));
        let mut temp_paths = HashSet::new();
        temp_paths.insert(default_sock);
        Self {
            inner: Arc::new(CacheInner {
                cache_dir: dir,
                temp_paths: Mutex::new(temp_paths),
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
            guard.insert(path);
        }
    }

    /// Cap downloaded `/tmp/zither-track-*` audio files by count and total byte size,
    /// deleting oldest files first while optionally protecting the currently active file.
    pub fn prune_audio_cache(&self, protect: Option<&Path>) -> usize {
        prune_audio_cache_in(
            &std::env::temp_dir(),
            MAX_CACHED_AUDIO_FILES,
            MAX_CACHED_AUDIO_BYTES,
            protect,
        )
    }

    /// Purge all ephemeral caches:
    /// - in-memory lyrics cache
    /// - registered temp files and `/tmp/zither-*` artifacts owned by this pid
    /// - `$XDG_CACHE_HOME/zither` directory and all nested files
    ///
    /// Never touches `$XDG_DATA_HOME/zither`.
    pub fn clear_all(&self) {
        crate::lyrics::clear_lyrics_cache();

        if let Ok(mut paths) = self.inner.temp_paths.lock() {
            for p in paths.drain() {
                remove_path_best_effort(&p);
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

/// Prunes completed `zither-track-*` audio files in `dir`, keeping the newest
/// files within both `max_files` and `max_bytes`. Never deletes `protect`.
pub fn prune_audio_cache_in(
    dir: &Path,
    max_files: usize,
    max_bytes: u64,
    protect: Option<&Path>,
) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("zither-track-") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if name.ends_with(".part") {
            let is_stale = SystemTime::now()
                .duration_since(mtime)
                .is_ok_and(|age| age > STALE_PART_FILE_AGE);
            if is_stale
                && protect.is_none_or(|p| p != path.as_path())
                && fs::remove_file(&path).is_ok()
            {
                removed += 1;
            }
            continue;
        }
        let is_audio = name.ends_with(".webm")
            || name.ends_with(".m4a")
            || name.ends_with(".opus")
            || name.ends_with(".ogg");
        if !is_audio {
            continue;
        }
        files.push((path, meta.len(), mtime));
    }

    // Sort protected first, then newest first, so protected files always count
    // toward the cap before deciding which older unprotected files to evict.
    files.sort_by(|a, b| {
        let a_prot = protect.is_some_and(|p| p == a.0.as_path());
        let b_prot = protect.is_some_and(|p| p == b.0.as_path());
        b_prot.cmp(&a_prot).then_with(|| b.2.cmp(&a.2))
    });

    let now = SystemTime::now();
    let mut kept_count = 0usize;
    let mut kept_bytes = 0u64;

    for (path, len, mtime) in files {
        let is_protected = protect.is_some_and(|p| p == path.as_path());
        let is_recent = now
            .duration_since(mtime)
            .is_ok_and(|age| age < STALE_PART_FILE_AGE);
        if is_protected
            || is_recent
            || (kept_count < max_files && kept_bytes.saturating_add(len) <= max_bytes)
        {
            kept_count += 1;
            kept_bytes = kept_bytes.saturating_add(len);
        } else if fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prunes_audio_cache_by_count_and_bytes_keeping_protected() {
        let dir = tempfile::tempdir().unwrap();
        let old_base = SystemTime::now() - STALE_PART_FILE_AGE - Duration::from_secs(300);
        let make = |name: &str, size: usize, age_offset_secs: u64| {
            let p = dir.path().join(name);
            let f = fs::File::create(&p).unwrap();
            fs::write(&p, vec![0u8; size]).unwrap();
            f.set_modified(old_base + Duration::from_secs(age_offset_secs))
                .unwrap();
            p
        };

        let f1 = make("zither-track-1.webm", 100, 10);
        let f2 = make("zither-track-2.m4a", 100, 20);
        let f3 = make("zither-track-3.opus", 100, 30);
        let part = make("zither-track-4.webm.part", 500, 40);
        // Set part file to fresh so it stays untouched
        fs::OpenOptions::new()
            .write(true)
            .open(&part)
            .unwrap()
            .set_modified(SystemTime::now())
            .unwrap();

        // Protect oldest file f1; cap to 2 files -> f2 deleted, f1 & f3 kept, fresh .part untouched.
        let removed = prune_audio_cache_in(dir.path(), 2, 10_000, Some(&f1));
        assert_eq!(removed, 1);
        assert!(f1.exists());
        assert!(!f2.exists());
        assert!(f3.exists());
        assert!(part.exists());

        // Byte cap 100 -> f1 kept (protected), f3 deleted.
        let removed_bytes = prune_audio_cache_in(dir.path(), 10, 100, Some(&f1));
        assert_eq!(removed_bytes, 1);
        assert!(f1.exists());
        assert!(!f3.exists());
    }

    #[test]
    fn protects_recent_audio_files_from_cross_instance_prune() {
        let dir = tempfile::tempdir().unwrap();
        let recent = dir.path().join("zither-track-recent.webm");
        let old = dir.path().join("zither-track-old.webm");
        fs::write(&recent, vec![0u8; 500]).unwrap();
        let f = fs::File::create(&old).unwrap();
        fs::write(&old, vec![0u8; 500]).unwrap();
        f.set_modified(SystemTime::now() - STALE_PART_FILE_AGE - Duration::from_secs(60))
            .unwrap();
        drop(f);

        // Even with max_files=0 and max_bytes=0, recent unprotected file is kept.
        let removed = prune_audio_cache_in(dir.path(), 0, 0, None);
        assert_eq!(removed, 1);
        assert!(recent.exists());
        assert!(!old.exists());
    }

    #[test]
    fn prunes_stale_part_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let fresh_part = dir.path().join("zither-track-fresh.webm.part");
        let stale_part = dir.path().join("zither-track-stale.webm.part");
        let protected_stale_part = dir.path().join("zither-track-prot.webm.part");
        fs::write(&fresh_part, b"fresh").unwrap();
        let stale_mtime = SystemTime::now() - STALE_PART_FILE_AGE - Duration::from_secs(60);
        for p in [&stale_part, &protected_stale_part] {
            let f = fs::File::create(p).unwrap();
            f.set_modified(stale_mtime).unwrap();
        }

        let removed = prune_audio_cache_in(dir.path(), 10, 10_000, Some(&protected_stale_part));
        assert_eq!(removed, 1);
        assert!(fresh_part.exists());
        assert!(protected_stale_part.exists());
        assert!(!stale_part.exists());
    }

    #[test]
    fn register_temp_path_deduplicates_entries() {
        let dir = tempfile::tempdir().unwrap();
        let cache = CacheManager::new(Some(dir.path().to_path_buf()));
        let initial_len = cache.inner.temp_paths.lock().unwrap().len();
        let p = dir.path().join("zither-track-dedup.webm");
        cache.register_temp_path(p.clone());
        cache.register_temp_path(p);
        assert_eq!(cache.inner.temp_paths.lock().unwrap().len(), initial_len + 1);
    }

    #[test]
    fn clear_all_clears_lyrics_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = CacheManager::new(Some(dir.path().to_path_buf()));
        crate::lyrics::cache_lyrics("clear-all-test-id", crate::lyrics::LyricsData::NotFound);
        cache.clear_all();
        assert_eq!(crate::lyrics::cached_lyrics("clear-all-test-id"), None);
    }
}
