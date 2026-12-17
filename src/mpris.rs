use crate::model::Track;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use zbus::interface;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

#[derive(Debug, Clone, Copy)]
pub enum MprisCommand {
    PlayPause,
    Next,
    Previous,
    Stop,
    Seek(i64),
}

#[derive(Clone, Default)]
struct MprisSnapshot {
    status: String,
    position_us: i64,
    track: Option<Track>,
    duration_s: f64,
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
        let _ = self.tx.send(MprisCommand::Seek(offset / 1_000_000));
    }

    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.snapshot
            .lock()
            .map(|s| s.status.clone())
            .unwrap_or_else(|_| "Stopped".to_string())
    }

    #[zbus(property)]
    fn loop_status(&self) -> &str {
        "None"
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn shuffle(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let snap = self.snapshot.lock().map(|s| s.clone()).unwrap_or_default();
        build_metadata_map(&snap)
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        1.0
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
}

fn build_metadata_map(snap: &MprisSnapshot) -> HashMap<String, OwnedValue> {
    let mut map = HashMap::new();
    let Some(track) = &snap.track else {
        return map;
    };
    let safe_id: String = track
        .id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path_str = format!(
        "/org/mpris/MediaPlayer2/Track/{}",
        if safe_id.is_empty() { "track" } else { &safe_id }
    );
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
    if !track.id.is_empty() {
        let art_url = format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", track.id);
        if let Ok(v) = OwnedValue::try_from(Value::from(art_url)) {
            map.insert("mpris:artUrl".to_string(), v);
        }
    }
    let dur = if snap.duration_s > 0.0 {
        snap.duration_s
    } else {
        track.duration.unwrap_or(0) as f64
    };
    let len_us = (dur.max(0.0) * 1_000_000.0) as i64;
    if let Ok(v) = OwnedValue::try_from(Value::from(len_us)) {
        map.insert("mpris:length".to_string(), v);
    }
    map
}

pub struct MprisService {
    snapshot: Arc<Mutex<MprisSnapshot>>,
    conn: Option<zbus::Connection>,
}

impl MprisService {
    pub async fn start(tx: mpsc::UnboundedSender<MprisCommand>) -> Self {
        let snapshot = Arc::new(Mutex::new(MprisSnapshot {
            status: "Stopped".to_string(),
            position_us: 0,
            track: None,
            duration_s: 0.0,
        }));

        let root = MprisRoot;
        let player = MprisPlayer {
            tx,
            snapshot: snapshot.clone(),
        };

        let conn = match zbus::connection::Builder::session() {
            Ok(builder) => match builder
                .name("org.mpris.MediaPlayer2.zither")
                .and_then(|b| b.serve_at("/org/mpris/MediaPlayer2", root))
                .and_then(|b| b.serve_at("/org/mpris/MediaPlayer2", player))
            {
                Ok(b) => b.build().await.ok(),
                Err(_) => None,
            },
            Err(_) => None,
        };

        Self { snapshot, conn }
    }

    pub async fn update(
        &self,
        track: Option<&Track>,
        paused: bool,
        idle: bool,
        position_s: f64,
        duration_s: f64,
    ) {
        let next_status = if idle || track.is_none() {
            "Stopped"
        } else if paused {
            "Paused"
        } else {
            "Playing"
        }
        .to_string();
        let next_pos = (position_s.max(0.0) * 1_000_000.0) as i64;

        let changed = {
            let Ok(mut g) = self.snapshot.lock() else {
                return;
            };
            let status_changed = g.status != next_status;
            let track_changed = g.track.as_ref().map(|t| &t.id) != track.map(|t| &t.id)
                || (g.duration_s - duration_s).abs() > 0.5;
            g.status = next_status;
            g.position_us = next_pos;
            g.track = track.cloned();
            g.duration_s = duration_s;
            status_changed || track_changed
        };

        if changed {
            if let Some(conn) = &self.conn {
                if let Ok(iface_ref) = conn
                    .object_server()
                    .interface::<_, MprisPlayer>("/org/mpris/MediaPlayer2")
                    .await
                {
                    let emitter = iface_ref.signal_emitter();
                    let _ = iface_ref.get().await.playback_status_changed(emitter).await;
                    let _ = iface_ref.get().await.metadata_changed(emitter).await;
                }
            }
        }
    }

    pub async fn stop(self) {
        if let Some(conn) = self.conn {
            let _ = conn.release_name("org.mpris.MediaPlayer2.zither").await;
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
        };
        let map = build_metadata_map(&snap);
        assert!(map.contains_key("xesam:title"));
        assert!(map.contains_key("xesam:artist"));
        assert!(map.contains_key("mpris:artUrl"));
        assert!(!map.contains_key("xesam:url"));
    }
}
