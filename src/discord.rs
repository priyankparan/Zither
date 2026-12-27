use crate::model::{finite_non_negative, Track};
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
/// Discord activity type 2 = "Listening to <name>" (music player instead of game).
pub const ACTIVITY_TYPE_LISTENING: u8 = 2;
/// Public non-secret Discord Application ID for Zither's local IPC presence label.
pub const DEFAULT_CLIENT_ID: &str = "1586441507618168999";

const RECONNECT_INTERVAL: Duration = Duration::from_secs(10);
const SEEK_THRESHOLD_SECS: f64 = 2.0;
const IO_TIMEOUT: Duration = Duration::from_millis(250);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_FRAME_LEN: usize = 64 * 1024;
const MAX_TEXT_LEN: usize = 128;

const IPC_SUBDIRS: &[&str] = &[
    "",
    ".flatpak/dev.vencord.Vesktop/xdg-run",
    ".flatpak/com.discordapp.Discord/xdg-run",
    "app/dev.vencord.Vesktop",
    "app/com.discordapp.Discord",
];

pub fn encode_frame(opcode: u32, payload: &Value) -> io::Result<Vec<u8>> {
    let body = serde_json::to_vec(payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let len = u32::try_from(body.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame payload too large"))?;
    let mut buf = Vec::with_capacity(8 + body.len());
    buf.extend_from_slice(&opcode.to_le_bytes());
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(&body);
    Ok(buf)
}

pub fn decode_frame(bytes: &[u8]) -> io::Result<(u32, Value, usize)> {
    if bytes.len() < 8 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "incomplete IPC frame header",
        ));
    }
    let opcode = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPC frame exceeds maximum allowed size",
        ));
    }
    let total = 8usize
        .checked_add(len)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "IPC frame length overflow"))?;
    if bytes.len() < total {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "incomplete IPC frame payload",
        ));
    }
    let payload: Value = serde_json::from_slice(&bytes[8..total])
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((opcode, payload, total))
}

fn read_frame(stream: &mut UnixStream) -> io::Result<(u32, Value)> {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header)?;
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPC frame exceeds maximum allowed size",
        ));
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body)?;
    let payload: Value = serde_json::from_slice(&body)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((opcode, payload))
}

fn write_frame(stream: &mut UnixStream, opcode: u32, payload: &Value) -> io::Result<()> {
    let frame = encode_frame(opcode, payload)?;
    stream.write_all(&frame)?;
    stream.flush()
}

pub fn candidate_socket_paths(runtime_dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(IPC_SUBDIRS.len() * 10);
    for subdir in IPC_SUBDIRS {
        let base = if subdir.is_empty() {
            runtime_dir.to_path_buf()
        } else {
            runtime_dir.join(subdir)
        };
        for idx in 0..10 {
            paths.push(base.join(format!("discord-ipc-{idx}")));
        }
    }
    paths
}

fn find_socket_paths() -> Vec<PathBuf> {
    let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return Vec::new();
    };
    candidate_socket_paths(Path::new(&runtime_dir))
}

fn validate_client_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(trimmed.to_string())
}

fn parse_client_id_json(contents: &str) -> Option<String> {
    let val: Value = serde_json::from_str(contents).ok()?;
    val.get("client_id")
        .and_then(Value::as_str)
        .and_then(validate_client_id)
}

fn load_client_id() -> Option<String> {
    if let Ok(env_val) = std::env::var("ZITHER_DISCORD_CLIENT_ID") {
        if let Some(id) = validate_client_id(&env_val) {
            return Some(id);
        }
        if matches!(
            env_val.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "none"
        ) {
            return None;
        }
    }
    let config_path = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::config_dir)
        .map(|p| p.join("zither").join("discord.json"));
    if let Some(path) = config_path {
        if let Ok(contents) = std::fs::read_to_string(path) {
            if let Some(id) = parse_client_id_json(&contents) {
                return Some(id);
            }
        }
    }
    Some(DEFAULT_CLIENT_ID.to_string())
}

fn truncate_text(s: &str, max_utf16: usize) -> String {
    let trimmed = s.trim();
    let mut out = String::new();
    let mut units = 0usize;
    for ch in trimmed.chars() {
        let len = ch.len_utf16();
        if units + len > max_utf16 {
            break;
        }
        out.push(ch);
        units += len;
    }
    out
}

pub fn build_handshake_payload(client_id: &str) -> Value {
    json!({
        "v": 1,
        "client_id": client_id,
    })
}

pub struct ActivityPayloadArgs<'a> {
    pub track: Option<&'a Track>,
    pub paused: bool,
    pub idle: bool,
    pub position_s: f64,
    pub duration_s: f64,
    pub now_unix_s: u64,
    pub pid: u32,
    pub nonce: u64,
}

pub fn build_activity_payload(args: &ActivityPayloadArgs<'_>) -> Value {
    let activity = match args.track {
        Some(t) if !args.idle && !args.paused => {
            let mut obj = serde_json::Map::new();
            obj.insert("type".to_string(), json!(ACTIVITY_TYPE_LISTENING));
            // Display the song details directly in the status line (Spotify-style).
            obj.insert("status_display_type".to_string(), json!(2));
            let details = truncate_text(&t.title, MAX_TEXT_LEN);
            if details.chars().count() >= 2 {
                obj.insert("details".to_string(), Value::String(details.clone()));
            }
            let state = truncate_text(&t.artist, MAX_TEXT_LEN);
            if state.chars().count() >= 2 {
                obj.insert("state".to_string(), Value::String(state));
            }
            if !t.id.is_empty() {
                let mut assets = serde_json::Map::new();
                assets.insert(
                    "large_image".to_string(),
                    Value::String(format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", t.id)),
                );
                let label = if details.chars().count() >= 2 {
                    details
                } else {
                    "Zither".to_string()
                };
                assets.insert("large_text".to_string(), Value::String(label));
                obj.insert("assets".to_string(), Value::Object(assets));
            }
            let pos = finite_non_negative(args.position_s);
            let start_s = args.now_unix_s.saturating_sub(pos.round() as u64);
            let mut ts = serde_json::Map::new();
            ts.insert("start".to_string(), json!(start_s));
            let dur = finite_non_negative(args.duration_s);
            if dur > 0.0 {
                let end_s = start_s.saturating_add(dur.round() as u64);
                ts.insert("end".to_string(), json!(end_s));
            }
            obj.insert("timestamps".to_string(), Value::Object(ts));
            Value::Object(obj)
        }
        _ => Value::Null,
    };

    json!({
        "cmd": "SET_ACTIVITY",
        "args": {
            "pid": args.pid,
            "activity": activity,
        },
        "nonce": args.nonce.to_string(),
    })
}

fn unix_now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Clone, PartialEq)]
enum SentState {
    Cleared,
    Playing {
        track_id: String,
        expected_start_s: u64,
        duration_s: u64,
    },
}

fn should_send_update(
    last: Option<&SentState>,
    track: Option<&Track>,
    paused: bool,
    idle: bool,
    position_s: f64,
    duration_s: f64,
    now_unix_s: u64,
) -> bool {
    match track {
        Some(t) if !idle && !paused => {
            let pos_s = finite_non_negative(position_s);
            let dur_f = finite_non_negative(duration_s);
            let start_s = now_unix_s.saturating_sub(pos_s.round() as u64);
            let dur_s = if dur_f > 0.0 {
                dur_f.round() as u64
            } else {
                0
            };
            match last {
                Some(SentState::Playing {
                    track_id,
                    expected_start_s,
                    duration_s: last_dur,
                }) => {
                    track_id != &t.id
                        || *last_dur != dur_s
                        || start_s.abs_diff(*expected_start_s) as f64 > SEEK_THRESHOLD_SECS
                }
                _ => true,
            }
        }
        _ => !matches!(last, Some(SentState::Cleared)),
    }
}

fn verify_rpc_reply(reply: &Value, expected_nonce: &str) -> Option<bool> {
    if reply.get("nonce").and_then(Value::as_str) != Some(expected_nonce) {
        return None;
    }
    Some(reply.get("evt").and_then(Value::as_str) != Some("ERROR"))
}

struct DiscordRpcInner {
    client_id: String,
    socket_paths_override: Option<Vec<PathBuf>>,
    stream: Option<UnixStream>,
    last_connect_attempt: Option<Instant>,
    last_sent: Option<SentState>,
    nonce: u64,
}

impl DiscordRpcInner {
    fn new(client_id: String, socket_paths_override: Option<Vec<PathBuf>>) -> Self {
        Self {
            client_id,
            socket_paths_override,
            stream: None,
            last_connect_attempt: None,
            last_sent: None,
            nonce: 0,
        }
    }

    fn ensure_connected(&mut self) -> bool {
        if self.stream.is_some() {
            return true;
        }
        if let Some(last) = self.last_connect_attempt {
            if last.elapsed() < RECONNECT_INTERVAL {
                return false;
            }
        }
        self.last_connect_attempt = Some(Instant::now());

        let paths = match &self.socket_paths_override {
            Some(p) => p.clone(),
            None => find_socket_paths(),
        };
        let handshake = build_handshake_payload(&self.client_id);
        for path in paths {
            if !path.exists() {
                continue;
            }
            let Ok(mut stream) = UnixStream::connect(&path) else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
            if write_frame(&mut stream, OP_HANDSHAKE, &handshake).is_err() {
                continue;
            }
            let Ok((op, reply)) = read_frame(&mut stream) else {
                continue;
            };
            if op != OP_FRAME || reply.get("evt").and_then(Value::as_str) != Some("READY") {
                continue;
            }
            self.stream = Some(stream);
            self.last_sent = None;
            return true;
        }
        false
    }

    fn send_payload(&mut self, payload: &Value, expected_nonce: &str) -> bool {
        let Some(stream) = self.stream.as_mut() else {
            return false;
        };
        if write_frame(stream, OP_FRAME, payload).is_err() {
            self.stream = None;
            self.last_sent = None;
            return false;
        }
        for _ in 0..8 {
            match read_frame(stream) {
                Ok((op, reply)) if op == OP_FRAME => {
                    if let Some(ok) = verify_rpc_reply(&reply, expected_nonce) {
                        return ok;
                    }
                }
                _ => {
                    self.stream = None;
                    self.last_sent = None;
                    return false;
                }
            }
        }
        self.stream = None;
        self.last_sent = None;
        false
    }

    fn update(&mut self, snap: &PresenceSnapshot) {
        if !self.ensure_connected() {
            return;
        }
        let now_s = unix_now_s();
        if !should_send_update(
            self.last_sent.as_ref(),
            snap.track.as_ref(),
            snap.paused,
            snap.idle,
            snap.position_s,
            snap.duration_s,
            now_s,
        ) {
            return;
        }

        self.nonce = self.nonce.wrapping_add(1);
        let nonce_str = self.nonce.to_string();
        let payload = build_activity_payload(&ActivityPayloadArgs {
            track: snap.track.as_ref(),
            paused: snap.paused,
            idle: snap.idle,
            position_s: snap.position_s,
            duration_s: snap.duration_s,
            now_unix_s: now_s,
            pid: std::process::id(),
            nonce: self.nonce,
        });
        if self.send_payload(&payload, &nonce_str) {
            self.last_sent = match snap.track.as_ref() {
                Some(t) if !snap.idle && !snap.paused => {
                    let pos_s = finite_non_negative(snap.position_s);
                    let dur_f = finite_non_negative(snap.duration_s);
                    let expected_start_s = now_s.saturating_sub(pos_s.round() as u64);
                    let dur_s = if dur_f > 0.0 {
                        dur_f.round() as u64
                    } else {
                        0
                    };
                    Some(SentState::Playing {
                        track_id: t.id.clone(),
                        expected_start_s,
                        duration_s: dur_s,
                    })
                }
                _ => Some(SentState::Cleared),
            };
        }
    }

    fn clear(&mut self) {
        self.last_connect_attempt = None;
        if self.stream.is_none() {
            return;
        }
        self.nonce = self.nonce.wrapping_add(1);
        let nonce_str = self.nonce.to_string();
        let payload = build_activity_payload(&ActivityPayloadArgs {
            track: None,
            paused: true,
            idle: true,
            position_s: 0.0,
            duration_s: 0.0,
            now_unix_s: unix_now_s(),
            pid: std::process::id(),
            nonce: self.nonce,
        });
        let _ = self.send_payload(&payload, &nonce_str);
        self.stream = None;
        self.last_sent = Some(SentState::Cleared);
    }
}

#[derive(Clone)]
struct PresenceSnapshot {
    track: Option<Track>,
    paused: bool,
    idle: bool,
    position_s: f64,
    duration_s: f64,
}

#[derive(Default)]
struct WorkerMailbox {
    pending: Option<PresenceSnapshot>,
    clear_requested: bool,
    shutdown: bool,
    finished: bool,
}

struct WorkerFinishGuard(Arc<(Mutex<WorkerMailbox>, Condvar)>);

impl Drop for WorkerFinishGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.0;
        if let Ok(mut guard) = lock.lock() {
            guard.finished = true;
            cvar.notify_all();
        }
    }
}

/// Native, zero-dependency, local-session-only Discord Rich Presence client
/// using activity type 2 ("Listening to Zither").
///
/// All IPC I/O runs on a background thread; `update()` and `clear()` are
/// non-blocking, and `Drop` waits up to `SHUTDOWN_TIMEOUT` for the worker
/// to flush `SET_ACTIVITY: null` before joining.
pub struct DiscordRpc {
    mailbox: Option<Arc<(Mutex<WorkerMailbox>, Condvar)>>,
    _worker: Option<JoinHandle<()>>,
}

impl Default for DiscordRpc {
    fn default() -> Self {
        Self::new()
    }
}

impl DiscordRpc {
    pub fn new() -> Self {
        Self::with_client_id(load_client_id())
    }

    pub fn with_client_id(client_id: Option<String>) -> Self {
        Self::with_client_id_and_paths(client_id, None)
    }

    fn with_client_id_and_paths(
        client_id: Option<String>,
        socket_paths_override: Option<Vec<PathBuf>>,
    ) -> Self {
        let Some(client_id) = client_id else {
            return Self {
                mailbox: None,
                _worker: None,
            };
        };

        let mailbox = Arc::new((Mutex::new(WorkerMailbox::default()), Condvar::new()));
        let worker_mailbox = mailbox.clone();
        let worker = std::thread::Builder::new()
            .name("zither-discord-rpc".to_string())
            .spawn(move || {
                let _finish_guard = WorkerFinishGuard(worker_mailbox.clone());
                let mut inner = DiscordRpcInner::new(client_id, socket_paths_override);
                let (lock, cvar) = &*worker_mailbox;
                loop {
                    let (shutdown, clear_req, snap) = {
                        let Ok(mut guard) = lock.lock() else {
                            break;
                        };
                        while !guard.shutdown && !guard.clear_requested && guard.pending.is_none() {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        let shutdown = guard.shutdown;
                        let clear_req = guard.clear_requested;
                        guard.clear_requested = false;
                        let snap = guard.pending.take();
                        (shutdown, clear_req, snap)
                    };
                    if shutdown {
                        inner.clear();
                        break;
                    }
                    if clear_req {
                        inner.clear();
                    } else if let Some(s) = snap {
                        inner.update(&s);
                    }
                }
            })
            .ok();

        Self {
            mailbox: if worker.is_some() {
                Some(mailbox)
            } else {
                None
            },
            _worker: worker,
        }
    }

    pub fn update(
        &mut self,
        track: Option<&Track>,
        paused: bool,
        idle: bool,
        position_s: f64,
        duration_s: f64,
    ) {
        let Some(mailbox) = &self.mailbox else {
            return;
        };
        let (lock, cvar) = &**mailbox;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = Some(PresenceSnapshot {
                track: track.cloned(),
                paused,
                idle,
                position_s,
                duration_s,
            });
            guard.clear_requested = false;
            cvar.notify_one();
        }
    }

    pub fn clear(&mut self) {
        let Some(mailbox) = &self.mailbox else {
            return;
        };
        let (lock, cvar) = &**mailbox;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = None;
            guard.clear_requested = true;
            cvar.notify_one();
        }
    }
}

impl Drop for DiscordRpc {
    fn drop(&mut self) {
        let Some(mailbox) = &self.mailbox else {
            return;
        };
        let (lock, cvar) = &**mailbox;
        let finished = if let Ok(mut guard) = lock.lock() {
            guard.pending = None;
            guard.clear_requested = false;
            guard.shutdown = true;
            cvar.notify_all();
            match cvar.wait_timeout_while(guard, SHUTDOWN_TIMEOUT, |g| !g.finished) {
                Ok((g, _)) => g.finished,
                Err(_) => false,
            }
        } else {
            false
        };
        if finished {
            if let Some(worker) = self._worker.take() {
                let _ = worker.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track() -> Track {
        Track::new(
            "dQw4w9WgXcQ",
            "Never Gonna Give You Up",
            "Rick Astley",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            Some(213),
        )
    }

    #[test]
    fn binary_frame_round_trip_and_errors() {
        let payload = build_handshake_payload("1586441507618168999");
        let encoded = encode_frame(OP_HANDSHAKE, &payload).unwrap();
        let (op, decoded, consumed) = decode_frame(&encoded).unwrap();
        assert_eq!(op, OP_HANDSHAKE);
        assert_eq!(decoded, payload);
        assert_eq!(consumed, encoded.len());
        assert!(decode_frame(&encoded[..encoded.len() - 1]).is_err());
    }

    #[test]
    fn socket_path_discovery_covers_native_vesktop_and_flatpak() {
        let paths = candidate_socket_paths(Path::new("/run/user/1000"));
        assert_eq!(paths.len(), 50);
        assert!(paths.contains(&PathBuf::from("/run/user/1000/discord-ipc-0")));
        assert!(paths.contains(&PathBuf::from(
            "/run/user/1000/.flatpak/dev.vencord.Vesktop/xdg-run/discord-ipc-0"
        )));
        assert!(paths.contains(&PathBuf::from(
            "/run/user/1000/.flatpak/com.discordapp.Discord/xdg-run/discord-ipc-0"
        )));
        assert!(paths.contains(&PathBuf::from(
            "/run/user/1000/app/dev.vencord.Vesktop/discord-ipc-0"
        )));
    }

    #[test]
    fn activity_payload_is_listening_music_and_clears() {
        let track = sample_track();
        let playing = build_activity_payload(&ActivityPayloadArgs {
            track: Some(&track),
            paused: false,
            idle: false,
            position_s: 30.0,
            duration_s: 213.0,
            now_unix_s: 1000,
            pid: 42,
            nonce: 7,
        });
        let act = &playing["args"]["activity"];
        assert_eq!(act["type"], ACTIVITY_TYPE_LISTENING);
        assert_eq!(act["status_display_type"], 2);
        assert_eq!(act["details"], "Never Gonna Give You Up");
        assert_eq!(act["state"], "Rick Astley");
        assert_eq!(
            act["assets"]["large_image"],
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"
        );
        assert_eq!(act["assets"]["large_text"], "Never Gonna Give You Up");
        assert_eq!(act["timestamps"]["start"], 970);
        assert_eq!(act["timestamps"]["end"], 1183);

        let cleared = build_activity_payload(&ActivityPayloadArgs {
            track: Some(&track),
            paused: true,
            idle: false,
            position_s: 30.0,
            duration_s: 213.0,
            now_unix_s: 1000,
            pid: 42,
            nonce: 8,
        });
        assert!(cleared["args"]["activity"].is_null());
    }

    #[test]
    fn verify_rpc_reply_checks_nonce_and_error() {
        assert_eq!(
            verify_rpc_reply(&json!({"nonce": "1", "evt": "READY"}), "2"),
            None
        );
        assert_eq!(
            verify_rpc_reply(&json!({"nonce": "2", "evt": "ERROR"}), "2"),
            Some(false)
        );
        assert_eq!(
            verify_rpc_reply(&json!({"nonce": "2", "cmd": "SET_ACTIVITY"}), "2"),
            Some(true)
        );
    }

    #[test]
    fn non_finite_position_and_duration_are_sanitized() {
        let track = sample_track();
        let payload = build_activity_payload(&ActivityPayloadArgs {
            track: Some(&track),
            paused: false,
            idle: false,
            position_s: f64::NAN,
            duration_s: f64::INFINITY,
            now_unix_s: 1000,
            pid: 42,
            nonce: 9,
        });
        let ts = &payload["args"]["activity"]["timestamps"];
        assert_eq!(ts["start"], 1000);
        assert!(ts.get("end").is_none());
    }

    #[test]
    fn throttling_ignores_small_drift_and_triggers_on_seek_or_pause() {
        let track = sample_track();
        let last = SentState::Playing {
            track_id: track.id.clone(),
            expected_start_s: 970,
            duration_s: 213,
        };
        assert!(!should_send_update(
            Some(&last),
            Some(&track),
            false,
            false,
            31.0,
            213.0,
            1001
        ));
        assert!(should_send_update(
            Some(&last),
            Some(&track),
            false,
            false,
            40.0,
            213.0,
            1001
        ));
        assert!(should_send_update(
            Some(&last),
            Some(&track),
            true,
            false,
            31.0,
            213.0,
            1001
        ));
    }

    #[test]
    fn decode_frame_rejects_oversized_payload() {
        let mut header = [0u8; 8];
        header[..4].copy_from_slice(&OP_FRAME.to_le_bytes());
        header[4..8].copy_from_slice(&((MAX_FRAME_LEN + 1) as u32).to_le_bytes());
        let err = decode_frame(&header).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn send_payload_clears_stream_on_nonce_mismatch_exhaustion() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let _ = client.set_read_timeout(Some(IO_TIMEOUT));
        let _ = client.set_write_timeout(Some(IO_TIMEOUT));
        let _ = server.set_read_timeout(Some(IO_TIMEOUT));
        let _ = server.set_write_timeout(Some(IO_TIMEOUT));

        let server_thread = std::thread::spawn(move || {
            let _ = read_frame(&mut server);
            for i in 0..8 {
                let reply = json!({
                    "cmd": "SET_ACTIVITY",
                    "nonce": format!("wrong-{i}"),
                });
                let _ = write_frame(&mut server, OP_FRAME, &reply);
            }
        });

        let mut inner = DiscordRpcInner::new(DEFAULT_CLIENT_ID.to_string(), None);
        inner.stream = Some(client);
        inner.last_sent = Some(SentState::Cleared);
        let payload = build_activity_payload(&ActivityPayloadArgs {
            track: None,
            paused: true,
            idle: true,
            position_s: 0.0,
            duration_s: 0.0,
            now_unix_s: 1000,
            pid: 42,
            nonce: 1,
        });
        assert!(!inner.send_payload(&payload, "1"));
        assert!(inner.stream.is_none());
        assert!(inner.last_sent.is_none());
        let _ = server_thread.join();
    }

    #[test]
    fn clear_resets_last_connect_attempt() {
        let mut inner = DiscordRpcInner::new(DEFAULT_CLIENT_ID.to_string(), None);
        inner.last_connect_attempt = Some(Instant::now());
        inner.clear();
        assert!(inner.last_connect_attempt.is_none());
    }

    #[test]
    fn worker_lifecycle_mock_listener_update_clear_and_drop_join() {
        use std::os::unix::net::UnixListener;

        let unique = format!(
            "zither-discord-test-{}-{}",
            std::process::id(),
            unix_now_s()
        );
        let sock_dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&sock_dir).unwrap();
        let sock_path = sock_dir.join("discord-ipc-0");
        let listener = UnixListener::bind(&sock_path).unwrap();
        listener.set_nonblocking(false).unwrap();

        let (seen_tx, seen_rx) = std::sync::mpsc::channel::<Value>();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let Ok((op, _hs)) = read_frame(&mut stream) else {
                    continue;
                };
                assert_eq!(op, OP_HANDSHAKE);
                let _ = write_frame(&mut stream, OP_FRAME, &json!({"evt": "READY"}));
                while let Ok((op, payload)) = read_frame(&mut stream) {
                    assert_eq!(op, OP_FRAME);
                    let nonce = payload
                        .get("nonce")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let _ = seen_tx.send(payload);
                    let _ = write_frame(
                        &mut stream,
                        OP_FRAME,
                        &json!({"cmd": "SET_ACTIVITY", "nonce": nonce}),
                    );
                }
            }
        });

        let track = sample_track();
        let mut rpc = DiscordRpc::with_client_id_and_paths(
            Some(DEFAULT_CLIENT_ID.to_string()),
            Some(vec![sock_path.clone()]),
        );

        rpc.update(Some(&track), false, false, 15.0, 213.0);
        let first = seen_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(first["cmd"], "SET_ACTIVITY");
        assert_eq!(first["args"]["activity"]["details"], "Never Gonna Give You Up");

        rpc.clear();
        let cleared = seen_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(cleared["cmd"], "SET_ACTIVITY");
        assert!(cleared["args"]["activity"].is_null());

        // Reconnect immediately after clear() without waiting 10s RECONNECT_INTERVAL.
        rpc.update(Some(&track), false, false, 30.0, 213.0);
        let resumed = seen_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(resumed["cmd"], "SET_ACTIVITY");
        assert_eq!(
            resumed["args"]["activity"]["details"],
            "Never Gonna Give You Up"
        );

        // Drop must join worker after sending SET_ACTIVITY: null.
        drop(rpc);
        let on_drop = seen_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(on_drop["cmd"], "SET_ACTIVITY");
        assert!(on_drop["args"]["activity"].is_null());

        let _ = server.join();
        let _ = std::fs::remove_dir_all(&sock_dir);
    }

    #[test]
    fn with_client_id_none_is_noop() {
        let mut rpc = DiscordRpc::with_client_id(None);
        let track = sample_track();
        rpc.update(Some(&track), false, false, 0.0, 213.0);
        rpc.clear();
    }
}
