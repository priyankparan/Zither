use crate::model::{finite_non_negative, Track};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use zbus::interface;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum MprisCommand {
    PlayPause,
    Next,
    Previous,
    Stop,
    Seek(i64),
    SetPosition(f64),
    SetLoopStatus(String),
    SetShuffle(bool),
    SetVolume(f64),
}

#[derive(Clone)]
struct MprisSnapshot {
    status: String,
    position_us: i64,
    track: Option<Track>,
    duration_s: f64,
    loop_status: String,
    shuffle: bool,
    volume: f64,
}

impl Default for MprisSnapshot {
    fn default() -> Self {
        Self {
            status: "Stopped".to_string(),
            position_us: 0,
            track: None,
            duration_s: 0.0,
            loop_status: "None".to_string(),
            shuffle: false,
            volume: 1.0,
        }
    }
}

pub fn loop_status_from_flags(repeat: bool, repeat_one: bool) -> &'static str {
    if repeat_one {
        "Track"
    } else if repeat {
        "Playlist"
    } else {
        "None"
    }
}

fn normalize_loop_status(status: &str) -> &'static str {
    match status.trim().to_ascii_lowercase().as_str() {
        "track" => "Track",
        "playlist" => "Playlist",
        _ => "None",
    }
}

fn seek_offset_secs(offset_us: i64) -> i64 {
    if offset_us == 0 {
        return 0;
    }
    let rounded = (offset_us as f64 / 1_000_000.0).round() as i64;
    if rounded == 0 {
        offset_us.signum()
    } else {
        rounded
    }
}

fn track_object_path_str(track: &Track) -> String {
    let safe_id: String = track
        .id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!(
        "/org/mpris/MediaPlayer2/Track/{}",
        if safe_id.is_empty() { "track" } else { &safe_id }
    )
}

struct MprisRoot;

#[interface(name = "org.mpris.MediaPlayer2")]
impl MprisRoot {
    fn raise(&self) {}
    fn quit(&self) {}

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &str {
        "Zither"
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        "zither"
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<&str> {
        vec!["https", "http"]
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<&str> {
        vec!["audio/mpeg", "audio/mp4", "audio/webm"]
    }
}

struct MprisPlayer {
    tx: mpsc::UnboundedSender<MprisCommand>,
    snapshot: Arc<Mutex<MprisSnapshot>>,
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl MprisPlayer {
    fn play_pause(&self) {
        let _ = self.tx.send(MprisCommand::PlayPause);
    }

    fn play(&self) {
        let paused = self
            .snapshot
            .lock()
            .map(|s| s.status == "Paused")
            .unwrap_or(false);
        if paused {
            let _ = self.tx.send(MprisCommand::PlayPause);
        }
    }

    fn pause(&self) {
        let playing = self
            .snapshot
            .lock()
            .map(|s| s.status == "Playing")
            .unwrap_or(false);
        if playing {
            let _ = self.tx.send(MprisCommand::PlayPause);
        }
    }

    fn next(&self) {
        let _ = self.tx.send(MprisCommand::Next);
    }

    fn previous(&self) {
        let _ = self.tx.send(MprisCommand::Previous);
    }

    fn stop(&self) {
        let _ = self.tx.send(MprisCommand::Stop);
    }

    fn seek(&self, offset: i64) {
        let _ = self.tx.send(MprisCommand::Seek(seek_offset_secs(offset)));
    }

    fn set_position(&self, track_id: OwnedObjectPath, position_us: i64) {
        let matches_current = self
            .snapshot
            .lock()
            .ok()
            .and_then(|g| {
                if g.status == "Stopped" {
                    return Some(false);
                }
                g.track
                    .as_ref()
                    .map(|t| track_object_path_str(t) == track_id.as_str())
            })
            .unwrap_or(false);
        if !matches_current {
            return;
        }
        let secs = (position_us.max(0) as f64) / 1_000_000.0;
        let _ = self.tx.send(MprisCommand::SetPosition(secs));
    }

    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.snapshot
            .lock()
            .map(|s| s.status.clone())
            .unwrap_or_else(|_| "Stopped".to_string())
    }

    #[zbus(property)]
    fn loop_status(&self) -> String {
        self.snapshot
            .lock()
            .map(|s| s.loop_status.clone())
            .unwrap_or_else(|_| "None".to_string())
    }

    #[zbus(property)]
    fn set_loop_status(&self, status: String) {
        let normalized = normalize_loop_status(&status).to_string();
        let _ = self.tx.send(MprisCommand::SetLoopStatus(normalized));
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn shuffle(&self) -> bool {
        self.snapshot.lock().map(|s| s.shuffle).unwrap_or(false)
    }

    #[zbus(property)]
    fn set_shuffle(&self, value: bool) {
        let _ = self.tx.send(MprisCommand::SetShuffle(value));
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let snap = self.snapshot.lock().map(|s| s.clone()).unwrap_or_default();
        build_metadata_map(&snap)
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.snapshot.lock().map(|s| s.volume).unwrap_or(1.0)
    }

    #[zbus(property)]
    fn set_volume(&self, value: f64) {
        let clamped = if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            return;
        };
        let _ = self.tx.send(MprisCommand::SetVolume(clamped));
    }

    #[zbus(property)]
    fn position(&self) -> i64 {
        self.snapshot.lock().map(|s| s.position_us).unwrap_or(0)
    }

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }

    #[zbus(signal)]
    async fn seeked(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        position: i64,
    ) -> zbus::Result<()>;
}

fn build_metadata_map(snap: &MprisSnapshot) -> HashMap<String, OwnedValue> {
    let mut map = HashMap::new();
    let Some(track) = &snap.track else {
        return map;
    };
    let path_str = track_object_path_str(track);
    if let Ok(obj_path) = OwnedObjectPath::try_from(path_str) {
        if let Ok(v) = OwnedValue::try_from(Value::ObjectPath(obj_path.into_inner())) {
            map.insert("mpris:trackid".to_string(), v);
        }
    }
    if let Ok(v) = OwnedValue::try_from(Value::from(track.title.clone())) {
        map.insert("xesam:title".to_string(), v);
    }
    if let Ok(v) = OwnedValue::try_from(Value::from(vec![track.artist.clone()])) {
        map.insert("xesam:artist".to_string(), v);
    }
    if let Ok(v) = OwnedValue::try_from(Value::from(track.title.clone())) {
        map.insert("xesam:album".to_string(), v);
    }
    if !track.id.is_empty() {
        let art_url = format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", track.id);
        if let Ok(v) = OwnedValue::try_from(Value::from(art_url)) {
            map.insert("mpris:artUrl".to_string(), v);
        }
    }
    let dur = {
        let d = finite_non_negative(snap.duration_s);
        if d > 0.0 {
            d
        } else {
            track.duration.unwrap_or(0) as f64
        }
    };
    let len_us = (dur * 1_000_000.0) as i64;
    if let Ok(v) = OwnedValue::try_from(Value::from(len_us)) {
        map.insert("mpris:length".to_string(), v);
    }
    map
}

const SEEK_SIGNAL_THRESHOLD_US: u64 = 2_000_000;

#[derive(Debug, Default, PartialEq, Eq)]
struct SnapshotChanges {
    status_changed: bool,
    track_changed: bool,
    loop_changed: bool,
    shuffle_changed: bool,
    volume_changed: bool,
    seeked: bool,
    next_pos: i64,
}

#[allow(clippy::too_many_arguments)]
fn apply_snapshot_update(
    g: &mut MprisSnapshot,
    track: Option<&Track>,
    paused: bool,
    idle: bool,
    position_s: f64,
    duration_s: f64,
    loop_status: &str,
    shuffle: bool,
    volume: f64,
) -> SnapshotChanges {
    let next_status = if idle || track.is_none() {
        "Stopped"
    } else if paused {
        "Paused"
    } else {
        "Playing"
    }
    .to_string();
    let safe_pos_s = finite_non_negative(position_s);
    let safe_dur_s = finite_non_negative(duration_s);
    let next_pos = (safe_pos_s * 1_000_000.0) as i64;
    let next_loop = normalize_loop_status(loop_status).to_string();
    let next_vol = if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        1.0
    };

    let prev_track_id = g.track.as_ref().map(|t| t.id.as_str());
    let next_track_id = track.map(|t| t.id.as_str());
    let same_track = prev_track_id.is_some() && prev_track_id == next_track_id;
    let status_changed = g.status != next_status;
    let track_changed =
        prev_track_id != next_track_id || (g.duration_s - safe_dur_s).abs() > 0.5;
    let loop_changed = g.loop_status != next_loop;
    let shuffle_changed = g.shuffle != shuffle;
    let volume_changed = (g.volume - next_vol).abs() > 0.005;
    let seeked = same_track
        && !track_changed
        && next_pos.abs_diff(g.position_us) > SEEK_SIGNAL_THRESHOLD_US;

    g.status = next_status;
    g.position_us = next_pos;
    g.track = track.cloned();
    g.duration_s = safe_dur_s;
    g.loop_status = next_loop;
    g.shuffle = shuffle;
    g.volume = next_vol;

    SnapshotChanges {
        status_changed,
        track_changed,
        loop_changed,
        shuffle_changed,
        volume_changed,
        seeked,
        next_pos,
    }
}

pub struct MprisService {
    snapshot: Arc<Mutex<MprisSnapshot>>,
    conn: Option<zbus::Connection>,
    bus_name: Option<String>,
}

impl MprisService {
    pub async fn start(tx: mpsc::UnboundedSender<MprisCommand>) -> Self {
        let snapshot = Arc::new(Mutex::new(MprisSnapshot::default()));

        let root = MprisRoot;
        let player = MprisPlayer {
            tx,
            snapshot: snapshot.clone(),
        };

        let primary = "org.mpris.MediaPlayer2.zither".to_string();
        let fallback = format!("org.mpris.MediaPlayer2.zither.instance{}", std::process::id());

        let (conn, bus_name) = match zbus::connection::Builder::session() {
            Ok(builder) => match builder
                .serve_at("/org/mpris/MediaPlayer2", root)
                .and_then(|b| b.serve_at("/org/mpris/MediaPlayer2", player))
            {
                Ok(b) => match b.build().await {
                    Ok(conn) => {
                        if conn.request_name(primary.as_str()).await.is_ok() {
                            (Some(conn), Some(primary))
                        } else if conn.request_name(fallback.as_str()).await.is_ok() {
                            (Some(conn), Some(fallback))
                        } else {
                            (None, None)
                        }
                    }
                    Err(_) => (None, None),
                },
                Err(_) => (None, None),
            },
            Err(_) => (None, None),
        };

        Self {
            snapshot,
            conn,
            bus_name,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update(
        &self,
        track: Option<&Track>,
        paused: bool,
        idle: bool,
        position_s: f64,
        duration_s: f64,
        loop_status: &str,
        shuffle: bool,
        volume: f64,
    ) {
        let changes = {
            let Ok(mut g) = self.snapshot.lock() else {
                return;
            };
            apply_snapshot_update(
                &mut g,
                track,
                paused,
                idle,
                position_s,
                duration_s,
                loop_status,
                shuffle,
                volume,
            )
        };

        if changes.status_changed
            || changes.track_changed
            || changes.loop_changed
            || changes.shuffle_changed
            || changes.volume_changed
            || changes.seeked
        {
            if let Some(conn) = &self.conn {
                if let Ok(iface_ref) = conn
                    .object_server()
                    .interface::<_, MprisPlayer>("/org/mpris/MediaPlayer2")
                    .await
                {
                    let emitter = iface_ref.signal_emitter();
                    let iface = iface_ref.get().await;
                    if changes.status_changed {
                        let _ = iface.playback_status_changed(emitter).await;
                    }
                    if changes.track_changed {
                        let _ = iface.metadata_changed(emitter).await;
                    }
                    if changes.loop_changed {
                        let _ = iface.loop_status_changed(emitter).await;
                    }
                    if changes.shuffle_changed {
                        let _ = iface.shuffle_changed(emitter).await;
                    }
                    if changes.volume_changed {
                        let _ = iface.volume_changed(emitter).await;
                    }
                    if changes.seeked {
                        let _ = MprisPlayer::seeked(emitter, changes.next_pos).await;
                    }
                }
            }
        }
    }

    pub async fn stop(self) {
        if let (Some(conn), Some(name)) = (self.conn, self.bus_name) {
            let _ = conn.release_name(name.as_str()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_includes_art_url_and_omits_youtube_xesam_url() {
        let snap = MprisSnapshot {
            status: "Playing".to_string(),
            position_us: 0,
            track: Some(Track {
                id: "kXYiU_JCYtU".to_string(),
                title: "Numb".to_string(),
                artist: "Linkin Park".to_string(),
                url: "https://www.youtube.com/watch?v=kXYiU_JCYtU".to_string(),
                duration: Some(188),
            }),
            duration_s: 188.0,
            ..MprisSnapshot::default()
        };
        let map = build_metadata_map(&snap);
        assert!(map.contains_key("xesam:title"));
        assert!(map.contains_key("xesam:artist"));
        assert!(map.contains_key("mpris:artUrl"));
        assert!(!map.contains_key("xesam:url"));
    }

    #[test]
    fn normalizes_loop_status_and_flags() {
        assert_eq!(loop_status_from_flags(false, false), "None");
        assert_eq!(loop_status_from_flags(true, false), "Playlist");
        assert_eq!(loop_status_from_flags(false, true), "Track");
        assert_eq!(loop_status_from_flags(true, true), "Track");
        assert_eq!(normalize_loop_status("track"), "Track");
        assert_eq!(normalize_loop_status("Playlist"), "Playlist");
        assert_eq!(normalize_loop_status("invalid"), "None");
    }

    #[test]
    fn setters_and_set_position_emit_commands_without_mutating_snapshot() {
        let track = Track {
            id: "abc".to_string(),
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            url: "https://www.youtube.com/watch?v=abc".to_string(),
            duration: Some(120),
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let snapshot = Arc::new(Mutex::new(MprisSnapshot {
            status: "Playing".to_string(),
            position_us: 10_000_000,
            track: Some(track.clone()),
            duration_s: 120.0,
            loop_status: "None".to_string(),
            shuffle: false,
            volume: 0.5,
        }));
        let player = MprisPlayer {
            tx,
            snapshot: snapshot.clone(),
        };
        player.set_loop_status("playlist".to_string());
        player.set_shuffle(true);
        player.set_volume(1.5);
        player.set_volume(f64::NAN);
        let matching = OwnedObjectPath::try_from(track_object_path_str(&track)).unwrap();
        let stale = OwnedObjectPath::try_from("/org/mpris/MediaPlayer2/Track/other").unwrap();
        player.set_position(stale, 30_000_000);
        player.set_position(matching, 42_500_000);

        assert_eq!(rx.try_recv().unwrap(), MprisCommand::SetLoopStatus("Playlist".to_string()));
        assert_eq!(rx.try_recv().unwrap(), MprisCommand::SetShuffle(true));
        assert_eq!(rx.try_recv().unwrap(), MprisCommand::SetVolume(1.0));
        assert_eq!(rx.try_recv().unwrap(), MprisCommand::SetPosition(42.5));
        assert!(rx.try_recv().is_err());

        // Snapshot remains unchanged until MprisService::update() applies App state.
        assert_eq!(player.loop_status(), "None");
        assert!(!player.shuffle());
        assert_eq!(player.volume(), 0.5);
        assert_eq!(player.position(), 10_000_000);
    }

    #[test]
    fn set_position_ignores_when_stopped() {
        let track = Track {
            id: "abc".to_string(),
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            url: "https://www.youtube.com/watch?v=abc".to_string(),
            duration: Some(120),
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let snapshot = Arc::new(Mutex::new(MprisSnapshot {
            status: "Stopped".to_string(),
            track: Some(track.clone()),
            ..MprisSnapshot::default()
        }));
        let player = MprisPlayer { tx, snapshot };
        let matching = OwnedObjectPath::try_from(track_object_path_str(&track)).unwrap();
        player.set_position(matching, 42_500_000);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn seek_offset_rounds_sub_second_without_dropping_to_zero() {
        assert_eq!(seek_offset_secs(0), 0);
        assert_eq!(seek_offset_secs(100_000), 1);
        assert_eq!(seek_offset_secs(-100_000), -1);
        assert_eq!(seek_offset_secs(500_000), 1);
        assert_eq!(seek_offset_secs(-500_000), -1);
        assert_eq!(seek_offset_secs(5_200_000), 5);
        assert_eq!(seek_offset_secs(-5_800_000), -6);
    }

    #[test]
    fn seeked_threshold_and_volume_clamping_and_nan() {
        let track = Track {
            id: "t1".to_string(),
            title: "Track 1".to_string(),
            artist: "Artist".to_string(),
            url: "https://www.youtube.com/watch?v=t1".to_string(),
            duration: Some(180),
        };
        let track2 = Track {
            id: "t2".to_string(),
            title: "Track 2".to_string(),
            artist: "Artist".to_string(),
            url: "https://www.youtube.com/watch?v=t2".to_string(),
            duration: Some(180),
        };

        let mut snap = MprisSnapshot {
            status: "Playing".to_string(),
            position_us: 10_000_000,
            track: Some(track.clone()),
            duration_s: 180.0,
            loop_status: "None".to_string(),
            shuffle: false,
            volume: 0.5,
        };

        // At threshold (2.0s) -> no Seeked.
        let c = apply_snapshot_update(&mut snap, Some(&track), false, false, 12.0, 180.0, "None", false, 0.5);
        assert!(!c.seeked);

        // Above threshold (2.5s jump) -> Seeked.
        let c = apply_snapshot_update(&mut snap, Some(&track), false, false, 14.5, 180.0, "None", false, 0.5);
        assert!(c.seeked);
        assert_eq!(c.next_pos, 14_500_000);

        // Duration jump > 0.5s -> track_changed suppresses Seeked.
        let c = apply_snapshot_update(&mut snap, Some(&track), false, false, 30.0, 182.0, "None", false, 0.5);
        assert!(c.track_changed);
        assert!(!c.seeked);

        // Track change -> no Seeked.
        let c = apply_snapshot_update(&mut snap, Some(&track2), false, false, 0.0, 180.0, "None", false, 0.5);
        assert!(c.track_changed);
        assert!(!c.seeked);

        // Volume clamping and NaN/Inf defaulting to 1.0.
        let c = apply_snapshot_update(&mut snap, Some(&track2), false, false, 0.0, 180.0, "None", false, -0.5);
        assert!(c.volume_changed);
        assert_eq!(snap.volume, 0.0);

        let c = apply_snapshot_update(&mut snap, Some(&track2), false, false, 0.0, 180.0, "None", false, 2.5);
        assert!(c.volume_changed);
        assert_eq!(snap.volume, 1.0);

        let c = apply_snapshot_update(&mut snap, Some(&track2), false, false, 0.0, 180.0, "None", false, 0.4);
        assert!(c.volume_changed);
        assert_eq!(snap.volume, 0.4);

        let c = apply_snapshot_update(&mut snap, Some(&track2), false, false, 0.0, 180.0, "None", false, f64::NAN);
        assert!(c.volume_changed);
        assert_eq!(snap.volume, 1.0);
    }

    #[test]
    fn finite_non_negative_sanitizes_nan_inf_and_negatives() {
        assert_eq!(finite_non_negative(f64::NAN), 0.0);
        assert_eq!(finite_non_negative(f64::INFINITY), 0.0);
        assert_eq!(finite_non_negative(f64::NEG_INFINITY), 0.0);
        assert_eq!(finite_non_negative(-5.0), 0.0);
        assert_eq!(finite_non_negative(12.5), 12.5);
    }
}
