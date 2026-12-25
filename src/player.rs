use crate::cache::CacheManager;
use crate::model::{AudioQuality, Track};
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

const IOS_USER_AGENT: &str = "com.google.ios.youtube/20.10.4";

pub fn parse_innertube_player_audio(val: &Value, quality: AudioQuality) -> Result<StreamInfo, String> {
    if let Some(status) = val.pointer("/playabilityStatus/status").and_then(Value::as_str) {
        if status != "OK" {
            let reason = val
                .pointer("/playabilityStatus/reason")
                .and_then(Value::as_str)
                .unwrap_or(status);
            return Err(format!("InnerTube status {status}: {reason}"));
        }
    }

    let formats = val
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array)
        .ok_or_else(|| "InnerTube response missing adaptiveFormats".to_string())?;

    let mut audio: Vec<(u64, &str)> = formats
        .iter()
        .filter_map(|f| {
            let mime = f.get("mimeType").and_then(Value::as_str)?;
            if !mime.starts_with("audio/") {
                return None;
            }
            let url = f
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let bitrate = f.get("bitrate").and_then(Value::as_u64).unwrap_or(0);
            Some((bitrate, url))
        })
        .collect();

    if audio.is_empty() {
        return Err("InnerTube response contained no playable audio URLs".to_string());
    }

    audio.sort_by_key(|(br, _)| *br);

    let chosen = match quality {
        AudioQuality::Kbps96 => audio
            .iter()
            .rev()
            .find(|(br, _)| *br <= 96_000)
            .copied()
            .unwrap_or(audio[0]),
        AudioQuality::Kbps160 => audio
            .iter()
            .rev()
            .find(|(br, _)| *br <= 165_000)
            .copied()
            .unwrap_or(audio[0]),
        AudioQuality::Best => *audio.last().unwrap(),
    };

    Ok(StreamInfo {
        url: chosen.1.to_string(),
        user_agent: Some(IOS_USER_AGENT.to_string()),
        headers: Vec::new(),
    })
}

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
    ipc: Option<BufReader<UnixStream>>,
    volume: u8,
    muted: bool,
    normalize: bool,
    quality: crate::model::AudioQuality,
    last_sys_poll: Option<Instant>,
}

pub struct MpvController {
    socket_path: PathBuf,
    cache: CacheManager,
    system_backend: Option<VolumeBackend>,
    has_pactl: bool,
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
            has_pactl: which_exists("pactl"),
            active_gen: AtomicU64::new(0),
            inner: Mutex::new(MpvInner {
                proc: None,
                ipc: None,
                volume: 70,
                muted: false,
                normalize: false,
                quality: crate::model::AudioQuality::Best,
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
            g.ipc = None;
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
        if let Ok(mut g) = self.inner.lock() {
            g.ipc = None;
        }
        if self.socket_path.exists() {
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    pub fn stop_playback(&self) {
        self.command(&[json!("stop")]);
    }

    fn connect_ipc(&self) -> Option<BufReader<UnixStream>> {
        if !self.socket_path.exists() {
            return None;
        }
        let stream = UnixStream::connect(&self.socket_path).ok()?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(1000)));
        Some(BufReader::new(stream))
    }

    fn command_once(&self, reader: &mut BufReader<UnixStream>, payload: &[u8], req_id: u64) -> Result<Option<Value>, ()> {
        reader.get_mut().write_all(payload).map_err(|_| ())?;
        reader.get_mut().flush().map_err(|_| ())?;
        let mut line = String::new();
        for _ in 0..32 {
            line.clear();
            let n = reader.read_line(&mut line).map_err(|_| ())?;
            if n == 0 {
                return Err(());
            }
            if let Ok(msg) = serde_json::from_str::<Value>(&line) {
                if msg.get("request_id").and_then(Value::as_u64) == Some(req_id) {
                    if let Some(err) = msg.get("error").and_then(Value::as_str) {
                        if err == "success" {
                            return Ok(msg.get("data").cloned());
                        }
                        return Ok(None);
                    }
                }
            }
        }
        Ok(None)
    }

    fn command(&self, args: &[Value]) -> Option<Value> {
        static REQ_SEQ: AtomicU64 = AtomicU64::new(1);
        let req_id = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
        let payload = format!("{}\n", json!({ "command": args, "request_id": req_id }));
        let mut g = self.inner.lock().ok()?;
        for attempt in 0..2 {
            if g.ipc.is_none() {
                g.ipc = self.connect_ipc();
            }
            let Some(reader) = g.ipc.as_mut() else {
                return None;
            };
            match self.command_once(reader, payload.as_bytes(), req_id) {
                Ok(res) => return res,
                Err(()) => {
                    g.ipc = None;
                    if attempt == 1 {
                        return None;
                    }
                }
            }
        }
        None
    }

    pub fn set_quality(&self, q: crate::model::AudioQuality) {
        if let Ok(mut g) = self.inner.lock() {
            g.quality = q;
        }
    }

    pub fn resolve_stream_info(&self, track: &Track) -> Result<StreamInfo, String> {
        if let Some(cached) = self.cached_stream_info(&track.id) {
            return Ok(cached);
        }
        let fmt = self.current_ytdlp_format();
        let out = Command::new("yt-dlp")
            .args([
                "-f",
                fmt,
                "--dump-single-json",
                "--no-playlist",
                "--no-warnings",
                &track.url,
            ])
            .output()
            .map_err(|e| format!("Failed to run yt-dlp: {e}"))?;
        self.finish_ytdlp_output(&track.id, out)
    }

    fn safe_track_id(track_id: &str) -> String {
        track_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    }

    fn is_cached_audio_file(path: &std::path::Path) -> bool {
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 10_240)
    }

    fn find_cached_audio_file(&self, track_id: &str) -> Option<PathBuf> {
        if track_id.is_empty() {
            return None;
        }
        let safe_id = Self::safe_track_id(track_id);
        let tmp = std::env::temp_dir();
        for ext in ["webm", "m4a", "opus", "ogg"] {
            let path = tmp.join(format!("zither-track-{safe_id}.{ext}"));
            if Self::is_cached_audio_file(&path) {
                self.cache.register_temp_path(path.clone());
                return Some(path);
            }
        }
        None
    }

    fn visionos_format(&self) -> &'static str {
        match self
            .inner
            .lock()
            .map(|g| g.quality)
            .unwrap_or(AudioQuality::Best)
        {
            AudioQuality::Kbps96 => "bestaudio[abr<=96][ext=webm]/bestaudio[abr<=96]/bestaudio",
            AudioQuality::Kbps160 => "bestaudio[abr<=160][ext=webm]/bestaudio[abr<=160]/bestaudio",
            AudioQuality::Best => "bestaudio[ext=webm]/bestaudio",
        }
    }

    /// Cancellable async stream resolver:
    /// 1. Reuses `/tmp/zither-track-<id>.{webm,m4a,opus,ogg}` (>10 KB) instantly if present.
    /// 2. Downloads via `yt-dlp --ignore-config --extractor-args "youtube:player_client=visionos"`
    ///    with `kill_on_drop(true)` so track skips kill stale downloads immediately.
    /// 3. Registers the file with `CacheManager` for exit cleanup and returns the local path so
    ///    `mpv` plays cleanly with zero HTTP 403 errors.
    pub async fn resolve_stream_info_async(&self, track: &Track) -> Result<StreamInfo, String> {
        if let Some(local) = self.find_cached_audio_file(&track.id) {
            return Ok(StreamInfo {
                url: local.to_string_lossy().into_owned(),
                user_agent: None,
                headers: Vec::new(),
            });
        }

        let safe_id = Self::safe_track_id(&track.id);
        let tmp = std::env::temp_dir();
        for ext in ["webm", "m4a", "opus", "ogg", "webm.part", "m4a.part", "opus.part", "ogg.part"] {
            self.cache
                .register_temp_path(tmp.join(format!("zither-track-{safe_id}.{ext}")));
        }

        let fmt = self.visionos_format();
        let output_tpl = tmp
            .join(format!("zither-track-{safe_id}.%(ext)s"))
            .to_string_lossy()
            .into_owned();

        let mut cmd = tokio::process::Command::new("yt-dlp");
        cmd.args([
            "--ignore-config",
            "--extractor-args",
            "youtube:player_client=visionos",
            "-f",
            fmt,
            "--no-playlist",
            "--no-warnings",
            "-o",
            &output_tpl,
            &track.url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

        let out = cmd
            .spawn()
            .map_err(|e| format!("Failed to run yt-dlp: {e}"))?
            .wait_with_output()
            .await
            .map_err(|e| format!("Failed to wait for yt-dlp: {e}"))?;

        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let msg = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("yt-dlp failed to download audio");
            return Err(msg.trim().to_string());
        }

        let local_path = self
            .find_cached_audio_file(&track.id)
            .ok_or_else(|| "yt-dlp finished but downloaded audio file was not found".to_string())?;
        let local_info = StreamInfo {
            url: local_path.to_string_lossy().into_owned(),
            user_agent: None,
            headers: Vec::new(),
        };
        if let Ok(serialized) = serde_json::to_string(&local_info) {
            self.cache
                .put_stream_url(&track.id, serialized, Duration::from_secs(14400));
        }
        Ok(local_info)
    }

    fn cached_stream_info(&self, track_id: &str) -> Option<StreamInfo> {
        let cached = self.cache.get_stream_url(track_id)?;
        if let Ok(info) = serde_json::from_str::<StreamInfo>(&cached) {
            return Some(info);
        }
        if cached.starts_with("http") {
            return Some(StreamInfo {
                url: cached,
                user_agent: None,
                headers: Vec::new(),
            });
        }
        None
    }

    fn current_ytdlp_format(&self) -> &'static str {
        self.inner
            .lock()
            .map(|g| g.quality.ytdlp_format())
            .unwrap_or("bestaudio/best")
    }

    fn finish_ytdlp_output(
        &self,
        track_id: &str,
        out: std::process::Output,
    ) -> Result<StreamInfo, String> {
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
                .put_stream_url(track_id, serialized, Duration::from_secs(14400));
        }
        Ok(info)
    }

    pub fn invalidate_stream_cache(&self, track_id: &str) {
        self.cache.invalidate_stream_url(track_id);
    }

    pub fn load_stream_for_gen(
        &self,
        gen: u64,
        track: &Track,
        info: StreamInfo,
    ) -> Result<bool, String> {
        if !self.is_active_gen(gen) {
            return Ok(false);
        }
        self.start()?;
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

        // Confirm mpv didn't immediately reject the stream and drop back to idle with no path
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(120));
            if !self.is_active_gen(gen) {
                return Ok(false);
            }
            let idle = self
                .command(&[json!("get_property"), json!("idle-active")])
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let path = self
                .command(&[json!("get_property"), json!("path")])
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            if !idle && !path.is_empty() {
                return Ok(true);
            }
            if idle && path.is_empty() {
                return Err("mpv dropped back to idle (stream rejected or unreachable)".to_string());
            }
        }
        Ok(true)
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

        // Confirm mpv didn't immediately reject the stream and drop back to idle with no path
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(120));
            if !self.is_active_gen(gen) {
                return Ok(false);
            }
            let idle = self
                .command(&[json!("get_property"), json!("idle-active")])
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let path = self
                .command(&[json!("get_property"), json!("path")])
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            if !idle && !path.is_empty() {
                return Ok(true);
            }
            if idle && path.is_empty() {
                return Err("mpv dropped back to idle (stream rejected or unreachable)".to_string());
            }
        }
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

    pub fn seek_start(&self) {
        self.command(&[json!("seek"), json!(0), json!("absolute")]);
        self.command(&[json!("set_property"), json!("pause"), json!(false)]);
    }

    pub fn list_audio_devices(&self) -> Vec<crate::model::AudioDevice> {
        if !self.has_pactl {
            return vec![crate::model::AudioDevice {
                id: "0".to_string(),
                name: "default".to_string(),
                label: "desktop".to_string(),
                active: true,
            }];
        }
        let default_sink = Command::new("pactl")
            .args(["get-default-sink"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();

        let Ok(out) = Command::new("pactl")
            .args(["list", "short", "sinks"])
            .output()
        else {
            return vec![];
        };
        if !out.status.success() {
            return vec![];
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let mut cols = line.split_whitespace();
                let id = cols.next()?.to_string();
                let name = cols.next()?.to_string();
                let active = name == default_sink;
                let label = if name.starts_with("bluez_output.") {
                    "bluetooth".to_string()
                } else if name.contains("Speaker") || name.contains("analog") {
                    "desktop".to_string()
                } else if name.contains("hdmi") || name.contains("HDMI") {
                    "hdmi".to_string()
                } else {
                    name.split('.').next().unwrap_or(&name).to_string()
                };
                Some(crate::model::AudioDevice {
                    id,
                    name,
                    label,
                    active,
                })
            })
            .collect()
    }

    pub fn set_audio_device(&self, name: &str) -> bool {
        if !self.has_pactl {
            return false;
        }
        Command::new("pactl")
            .args(["set-default-sink", name])
            .status()
            .is_ok_and(|s| s.success())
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

    #[test]
    fn parses_innertube_ios_audio_respecting_quality() {
        let sample = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "adaptiveFormats": [
                    { "mimeType": "video/mp4; codecs=\"avc1\"", "bitrate": 500000, "url": "https://example.com/v" },
                    { "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 64000, "url": "https://example.com/a64" },
                    { "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 160000, "url": "https://example.com/a160" },
                    { "mimeType": "audio/mp4; codecs=\"mp4a\"", "bitrate": 256000, "url": "https://example.com/a256" }
                ]
            }
        });
        assert_eq!(
            parse_innertube_player_audio(&sample, AudioQuality::Kbps96).unwrap().url,
            "https://example.com/a64"
        );
        assert_eq!(
            parse_innertube_player_audio(&sample, AudioQuality::Kbps160).unwrap().url,
            "https://example.com/a160"
        );
        let best = parse_innertube_player_audio(&sample, AudioQuality::Best).unwrap();
        assert_eq!(best.url, "https://example.com/a256");
        assert_eq!(best.user_agent.as_deref(), Some(IOS_USER_AGENT));
        assert!(best.headers.is_empty());
    }
}
