use crate::cache::CacheManager;
use crate::model::Track;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeBackend {
    Wpctl,
    Pactl,
    Amixer,
}

#[derive(Debug, Clone, Copy)]
pub struct PlaybackState {
    pub idle: bool,
    pub paused: bool,
    pub position: f64,
    pub duration: f64,
    pub volume: u8,
    pub muted: bool,
    pub system_synced: bool,
}

impl Default for PlaybackState {
    fn default() -> Self {
        Self {
            idle: true,
            paused: false,
            position: 0.0,
            duration: 0.0,
            volume: 70,
            muted: false,
            system_synced: false,
        }
    }
}

fn which_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(bin);
        candidate.is_file()
    })
}

pub fn detect_system_volume_backend() -> Option<VolumeBackend> {
    if which_exists("wpctl") {
        Some(VolumeBackend::Wpctl)
    } else if which_exists("pactl") {
        Some(VolumeBackend::Pactl)
    } else if which_exists("amixer") {
        Some(VolumeBackend::Amixer)
    } else {
        None
    }
}

pub fn parse_wpctl_output(stdout: &str) -> Option<(u8, bool)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"Volume:\s*([0-9]+(?:\.[0-9]+)?)").unwrap());
    let caps = re.captures(stdout)?;
    let f = caps.get(1)?.as_str().parse::<f64>().ok()?;
    if !f.is_finite() {
        return None;
    }
    let vol = (f * 100.0).round().clamp(0.0, 100.0) as u8;
    let muted = stdout.to_uppercase().contains("[MUTED]");
    Some((vol, muted))
}

pub fn parse_pct_volume(stdout: &str) -> Option<u8> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(\d+)%").unwrap());
    let caps = re.captures(stdout)?;
    let v = caps.get(1)?.as_str().parse::<u16>().ok()?;
    Some(v.min(100) as u8)
}

pub fn parse_amixer_output(stdout: &str) -> Option<(u8, bool)> {
    static RE_MUTE: OnceLock<Regex> = OnceLock::new();
    let re_mute = RE_MUTE.get_or_init(|| Regex::new(r"(?i)\[(on|off)\]").unwrap());
    let vol = parse_pct_volume(stdout)?;
    let muted = re_mute
        .captures(stdout)
        .and_then(|c| c.get(1))
        .is_some_and(|m| m.as_str().eq_ignore_ascii_case("off"));
    Some((vol, muted))
}

pub fn read_system_volume(backend: VolumeBackend) -> Option<(u8, bool)> {
    match backend {
        VolumeBackend::Wpctl => {
            let out = Command::new("wpctl")
                .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            parse_wpctl_output(&String::from_utf8_lossy(&out.stdout))
        }
        VolumeBackend::Pactl => {
            let v_out = Command::new("pactl")
                .args(["get-sink-volume", "@DEFAULT_SINK@"])
                .output()
                .ok()?;
            if !v_out.status.success() {
                return None;
            }
            let vol = parse_pct_volume(&String::from_utf8_lossy(&v_out.stdout))?;
            let m_out = Command::new("pactl")
                .args(["get-sink-mute", "@DEFAULT_SINK@"])
                .output()
                .ok();
            let muted = m_out
                .filter(|o| o.status.success())
                .is_some_and(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains("yes"));
            Some((vol, muted))
        }
        VolumeBackend::Amixer => {
            let out = Command::new("amixer")
                .args(["sget", "Master"])
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            parse_amixer_output(&String::from_utf8_lossy(&out.stdout))
        }
    }
}

pub fn write_system_volume(backend: Option<VolumeBackend>, volume: Option<u8>, muted: Option<bool>) -> bool {
    let Some(backend) = backend else {
        return false;
    };
    let mut ok = false;
    match backend {
        VolumeBackend::Wpctl => {
            if let Some(v) = volume {
                let pct = format!("{}%", v.min(100));
                if let Ok(out) = Command::new("wpctl")
                    .args(["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", &pct])
                    .output()
                {
                    ok |= out.status.success();
                }
            }
            if let Some(m) = muted {
                if let Ok(out) = Command::new("wpctl")
                    .args(["set-mute", "@DEFAULT_AUDIO_SINK@", if m { "1" } else { "0" }])
                    .output()
                {
                    ok |= out.status.success();
                }
            }
        }
        VolumeBackend::Pactl => {
            if let Some(v) = volume {
                let pct = format!("{}%", v.min(100));
                if let Ok(out) = Command::new("pactl")
                    .args(["set-sink-volume", "@DEFAULT_SINK@", &pct])
                    .output()
                {
                    ok |= out.status.success();
                }
            }
            if let Some(m) = muted {
                if let Ok(out) = Command::new("pactl")
                    .args(["set-sink-mute", "@DEFAULT_SINK@", if m { "1" } else { "0" }])
                    .output()
                {
                    ok |= out.status.success();
                }
            }
        }
        VolumeBackend::Amixer => {
            if let Some(v) = volume {
                let pct = format!("{}%", v.min(100));
                if let Ok(out) = Command::new("amixer")
                    .args(["sset", "Master", &pct])
                    .output()
                {
                    ok |= out.status.success();
                }
            }
            if let Some(m) = muted {
                if let Ok(out) = Command::new("amixer")
                    .args(["sset", "Master", if m { "mute" } else { "unmute" }])
                    .output()
                {
                    ok |= out.status.success();
                }
            }
        }
    }
    ok
}

struct MpvInner {
    proc: Option<Child>,
    volume: u8,
    muted: bool,
    normalize: bool,
    last_sys_poll: Option<Instant>,
}

pub struct MpvController {
    socket_path: PathBuf,
    cache: CacheManager,
    system_backend: Option<VolumeBackend>,
    active_gen: AtomicU64,
    inner: Mutex<MpvInner>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub url: String,
    pub user_agent: Option<String>,
    pub headers: Vec<String>,
}

pub fn parse_ytdlp_stream_json(stdout: &str) -> Result<StreamInfo, String> {
    let val: Value = serde_json::from_str(stdout.trim())
        .map_err(|e| format!("Invalid yt-dlp JSON: {e}"))?;
    let url = val
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "yt-dlp returned no playable stream URL".to_string())?;

    let mut user_agent = None;
    let mut headers = Vec::new();
    if let Some(obj) = val.get("http_headers").and_then(Value::as_object) {
        for (k, v) in obj {
            if let Some(vs) = v.as_str() {
                if k.eq_ignore_ascii_case("user-agent") {
                    user_agent = Some(vs.to_string());
                } else {
                    headers.push(format!("{k}: {vs}"));
                }
            }
        }
    }
    Ok(StreamInfo {
        url,
        user_agent,
        headers,
    })
}

impl MpvController {
    pub fn new(
        cache: CacheManager,
        socket_path: Option<PathBuf>,
        system_backend: Option<VolumeBackend>,
    ) -> Self {
        let sock = socket_path.unwrap_or_else(|| cache.mpv_socket_path());
        cache.register_temp_path(sock.clone());
        let backend = system_backend.or_else(detect_system_volume_backend);
        let ctrl = Self {
            socket_path: sock,
            cache,
            system_backend: backend,
            active_gen: AtomicU64::new(0),
            inner: Mutex::new(MpvInner {
                proc: None,
                volume: 70,
                muted: false,
                normalize: false,
                last_sys_poll: None,
            }),
        };
        ctrl.sync_from_system(true);
        ctrl
    }

    pub fn sync_from_system(&self, force: bool) -> bool {
        let Some(backend) = self.system_backend else {
            return false;
        };
        {
            let Ok(mut g) = self.inner.lock() else {
                return false;
            };
            let now = Instant::now();
            if !force {
                if let Some(prev) = g.last_sys_poll {
                    if now.duration_since(prev) < Duration::from_secs(1) {
                        return false;
                    }
                }
            }
            g.last_sys_poll = Some(now);
        }
        let Some((sys_vol, sys_muted)) = read_system_volume(backend) else {
            return false;
        };
        let mut need_ipc = false;
        let mut running = false;
        if let Ok(mut g) = self.inner.lock() {
            need_ipc = g.volume != sys_vol || g.muted != sys_muted;
            g.volume = sys_vol;
            g.muted = sys_muted;
            if let Some(child) = g.proc.as_mut() {
                running = matches!(child.try_wait(), Ok(None));
            }
        }
        if need_ipc && running {
            self.command(&[json!("set_property"), json!("volume"), json!(sys_vol)]);
            self.command(&[json!("set_property"), json!("mute"), json!(sys_muted)]);
        }
        true
    }

    pub fn start(&self) -> Result<(), String> {
        {
            let mut g = self.inner.lock().map_err(|_| "Player lock poisoned".to_string())?;
            if let Some(child) = g.proc.as_mut() {
                if matches!(child.try_wait(), Ok(None)) {
                    return Ok(());
                }
            }
        }
        self.sync_from_system(true);
        if self.socket_path.exists() {
            let _ = std::fs::remove_file(&self.socket_path);
        }
        let (vol, muted, normalize) = {
            let g = self.inner.lock().map_err(|_| "Player lock poisoned".to_string())?;
            (g.volume, g.muted, g.normalize)
        };
        let sock_str = self.socket_path.to_string_lossy().to_string();
        let af_arg = if normalize {
            "--af=dynaudnorm=f=150:g=15"
        } else {
            "--af="
        };
        let child = Command::new("mpv")
            .args([
                "--no-video",
                "--audio-display=no",
                "--no-config",
                "--load-scripts=no",
                "--idle=yes",
                "--really-quiet",
                "--cache=yes",
                "--demuxer-max-bytes=2M",
                "--demuxer-max-back-bytes=1M",
                af_arg,
                &format!("--volume={vol}"),
                &format!("--mute={}", if muted { "yes" } else { "no" }),
                &format!("--input-ipc-server={sock_str}"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    "mpv not found in PATH".to_string()
                } else {
                    format!("Failed to start mpv: {e}")
                }
            })?;

        if let Ok(mut g) = self.inner.lock() {
            g.proc = Some(child);
        }
        for _ in 0..40 {
            if self.socket_path.exists() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    pub fn stop(&self) {
        if let Ok(mut g) = self.inner.lock() {
            if let Some(mut child) = g.proc.take() {
                let running = matches!(child.try_wait(), Ok(None));
                if running {
                    drop(g);
                    self.command(&[json!("quit")]);
                    let deadline = Instant::now() + Duration::from_millis(1200);
                    while Instant::now() < deadline {
                        if matches!(child.try_wait(), Ok(Some(_))) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(40));
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        if self.socket_path.exists() {
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    fn command(&self, args: &[Value]) -> Option<Value> {
        if !self.socket_path.exists() {
            return None;
        }
        let payload = format!("{}\n", json!({ "command": args }));
        let mut stream = UnixStream::connect(&self.socket_path).ok()?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(1000)));
        stream.write_all(payload.as_bytes()).ok()?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        for _ in 0..8 {
            line.clear();
            let n = reader.read_line(&mut line).ok()?;
            if n == 0 {
                break;
            }
            if let Ok(msg) = serde_json::from_str::<Value>(&line) {
                if let Some(err) = msg.get("error").and_then(Value::as_str) {
                    if err == "success" {
                        return msg.get("data").cloned();
                    }
                    return None;
                }
            }
        }
        None
    }

    pub fn resolve_stream_info(&self, track: &Track) -> Result<StreamInfo, String> {
        if let Some(cached) = self.cache.get_stream_url(&track.id) {
            if let Ok(info) = serde_json::from_str::<StreamInfo>(&cached) {
                return Ok(info);
            }
            if cached.starts_with("http") {
                return Ok(StreamInfo {
                    url: cached,
                    user_agent: None,
                    headers: Vec::new(),
                });
            }
        }
        let out = Command::new("yt-dlp")
            .args([
                "-f",
                "bestaudio/best",
                "--dump-single-json",
                "--no-playlist",
                "--no-warnings",
                "--no-cache-dir",
                &track.url,
            ])
            .output()
            .map_err(|e| format!("Failed to run yt-dlp: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let msg = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("yt-dlp failed to resolve stream");
            return Err(msg.trim().to_string());
        }
        let info = parse_ytdlp_stream_json(&String::from_utf8_lossy(&out.stdout))?;
        if let Ok(serialized) = serde_json::to_string(&info) {
            self.cache
                .put_stream_url(&track.id, serialized, Duration::from_secs(1200));
        }
        Ok(info)
    }

    pub fn resolve_stream_url(&self, track: &Track) -> String {
        self.resolve_stream_info(track)
            .map(|i| i.url)
            .unwrap_or_else(|_| track.url.clone())
    }

    pub fn set_active_gen(&self, gen: u64) {
        self.active_gen.store(gen, Ordering::SeqCst);
    }

    pub fn is_active_gen(&self, gen: u64) -> bool {
        self.active_gen.load(Ordering::SeqCst) == gen
    }

    pub fn play_track_for_gen(&self, gen: u64, track: &Track, fresh: bool) -> Result<bool, String> {
        if !self.is_active_gen(gen) {
            return Ok(false);
        }
        if fresh {
            self.cache.invalidate_stream_url(&track.id);
        }
        self.start()?;
        let info = self.resolve_stream_info(track)?;
        if !self.is_active_gen(gen) {
            return Ok(false);
        }
        if let Some(ua) = info.user_agent {
            self.command(&[json!("set_property"), json!("user-agent"), json!(ua)]);
        } else {
            self.command(&[json!("set_property"), json!("user-agent"), json!("")]);
        }
        self.command(&[
            json!("set_property"),
            json!("http-header-fields"),
            json!(info.headers),
        ]);
        self.command(&[
            json!("set_property"),
            json!("force-media-title"),
            json!(format!("{} - {}", track.artist, track.title)),
        ]);
        self.command(&[json!("loadfile"), json!(info.url), json!("replace")])
            .ok_or_else(|| "mpv IPC failed to load stream".to_string())?;
        self.command(&[json!("set_property"), json!("pause"), json!(false)]);
        Ok(true)
    }

    pub fn play_track(&self, track: &Track) -> Result<(), String> {
        self.start()?;
        let info = self.resolve_stream_info(track)?;
        if let Some(ua) = info.user_agent {
            self.command(&[json!("set_property"), json!("user-agent"), json!(ua)]);
        } else {
            self.command(&[json!("set_property"), json!("user-agent"), json!("")]);
        }
        self.command(&[
            json!("set_property"),
            json!("http-header-fields"),
            json!(info.headers),
        ]);
        self.command(&[
            json!("set_property"),
            json!("force-media-title"),
            json!(format!("{} - {}", track.artist, track.title)),
        ]);
        self.command(&[json!("loadfile"), json!(info.url), json!("replace")])
            .ok_or_else(|| "mpv IPC failed to load stream".to_string())?;
        self.command(&[json!("set_property"), json!("pause"), json!(false)]);
        Ok(())
    }

    pub fn play_track_fresh(&self, track: &Track) -> Result<(), String> {
        self.cache.invalidate_stream_url(&track.id);
        self.play_track(track)
    }

    pub fn toggle_pause(&self) {
        self.command(&[json!("cycle"), json!("pause")]);
    }

    pub fn set_normalize(&self, enabled: bool) {
        if let Ok(mut g) = self.inner.lock() {
            g.normalize = enabled;
        }
        let filter = if enabled { "dynaudnorm=f=150:g=15" } else { "" };
        self.command(&[json!("set_property"), json!("af"), json!(filter)]);
    }

    pub fn seek(&self, seconds: i64) {
        self.command(&[json!("seek"), json!(seconds), json!("relative")]);
    }

    pub fn set_volume(&self, value: i32) -> u8 {
        let clamped = value.clamp(0, 100) as u8;
        if let Ok(mut g) = self.inner.lock() {
            g.volume = clamped;
            g.last_sys_poll = Some(Instant::now());
        }
        self.command(&[json!("set_property"), json!("volume"), json!(clamped)]);
        write_system_volume(self.system_backend, Some(clamped), None);
        clamped
    }

    pub fn add_volume(&self, delta: i32) -> u8 {
        let current = self.inner.lock().map(|g| g.volume as i32).unwrap_or(70);
        self.set_volume(current + delta)
    }

    pub fn toggle_mute(&self) -> bool {
        let next_muted = if let Ok(mut g) = self.inner.lock() {
            g.muted = !g.muted;
            g.last_sys_poll = Some(Instant::now());
            g.muted
        } else {
            false
        };
        self.command(&[json!("set_property"), json!("mute"), json!(next_muted)]);
        write_system_volume(self.system_backend, None, Some(next_muted));
        next_muted
    }

    pub fn get_state(&self) -> PlaybackState {
        self.sync_from_system(false);
        let sys_synced = self.system_backend.is_some();
        let (running, vol, muted) = {
            let Ok(mut g) = self.inner.lock() else {
                return PlaybackState::default();
            };
            let running = g
                .proc
                .as_mut()
                .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
            (running, g.volume, g.muted)
        };

        if !running {
            return PlaybackState {
                idle: true,
                volume: vol,
                muted,
                system_synced: sys_synced,
                ..PlaybackState::default()
            };
        }

        let idle = self
            .command(&[json!("get_property"), json!("idle-active")])
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let paused = self
            .command(&[json!("get_property"), json!("pause")])
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let pos = self
            .command(&[json!("get_property"), json!("time-pos")])
            .and_then(|v| v.as_f64())
            .filter(|f| f.is_finite())
            .unwrap_or(0.0);
        let dur = self
            .command(&[json!("get_property"), json!("duration")])
            .and_then(|v| v.as_f64())
            .filter(|f| f.is_finite())
            .unwrap_or(0.0);

        let mut final_vol = vol;
        let mut final_muted = muted;
        if !sys_synced {
            if let Some(v) = self
                .command(&[json!("get_property"), json!("volume")])
                .and_then(|v| v.as_f64())
                .filter(|f| f.is_finite())
            {
                final_vol = v.round().clamp(0.0, 100.0) as u8;
            }
            if let Some(m) = self
                .command(&[json!("get_property"), json!("mute")])
                .and_then(|v| v.as_bool())
            {
                final_muted = m;
            }
            if let Ok(mut g) = self.inner.lock() {
                g.volume = final_vol;
                g.muted = final_muted;
            }
        }

        PlaybackState {
            idle,
            paused,
            position: pos,
            duration: dur,
            volume: final_vol,
            muted: final_muted,
            system_synced: sys_synced,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ytdlp_stream_json_with_headers() {
        let raw = r#"{
            "url": "https://rr1.googlevideo.com/videoplayback?id=123",
            "http_headers": {
                "User-Agent": "Mozilla/5.0 Test",
                "Accept": "*/*"
            }
        }"#;
        let info = parse_ytdlp_stream_json(raw).expect("valid json");
        assert_eq!(info.url, "https://rr1.googlevideo.com/videoplayback?id=123");
        assert_eq!(info.user_agent.as_deref(), Some("Mozilla/5.0 Test"));
        assert_eq!(info.headers, vec!["Accept: */*".to_string()]);
    }

    #[test]
    fn rejects_ytdlp_json_without_url() {
        let err = parse_ytdlp_stream_json(r#"{"title":"No URL"}"#).unwrap_err();
        assert!(err.contains("no playable stream URL"));
    }
}
