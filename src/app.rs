use crate::lyrics::LyricsData;
use crate::model::{CollectionItem, Playlist, Track};
use crate::player::PlaybackState;
use crate::store::{AppSettings, LibraryStore};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use rand::Rng;
use ratatui::layout::Rect;
use tokio::sync::mpsc;

pub const MAX_QUEUE_LEN: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    Tracks,
    Playlists,
    Queue,
    Lyrics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchTab {
    Songs,
    Artists,
    Albums,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistFocus {
    List,
    Tracks,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptMode {
    CreatePlaylist,
    SaveQueue,
    AddNewPlaylist,
    RenamePlaylist(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SleepTimerMode {
    #[default]
    Off,
    Min15,
    Min30,
    Min60,
    EndOfTrack,
}

/// Side-effect commands emitted synchronously by `App` and executed asynchronously by the runtime loop.
#[derive(Debug, Clone)]
pub enum Effect {
    Search {
        gen: u64,
        query: String,
    },
    BrowseCollection {
        name: String,
        browse_id: String,
    },
    PlayTrack {
        gen: u64,
        track: Track,
    },
    RetryTrack {
        gen: u64,
        track: Track,
    },
    PrefetchTrack(Track),
    FetchRadio {
        seed_id: String,
        auto_play: bool,
    },
    FetchLyrics(Track),
    TogglePause,
    Stop,
    Seek(i64),
    SeekAbsolute(f64),
    Replay,
    SetQuality(crate::model::AudioQuality),
    ListDevices,
    SelectDevice(String),
    SetVolume(i32),
    AddVolume(i32),
    ToggleMute,
    SetNormalize(bool),
}

/// Events delivered back into the main loop from background workers, mpv polling, or MPRIS.
#[derive(Debug, Clone)]
pub enum BgEvent {
    SearchFinished {
        gen: u64,
        query: String,
        result: Result<Vec<Track>, String>,
        artists: Vec<CollectionItem>,
        albums: Vec<CollectionItem>,
    },
    CollectionLoaded {
        name: String,
        result: Result<Vec<Track>, String>,
    },
    PlayStarted {
        gen: u64,
    },
    PlayError {
        gen: u64,
        error: String,
    },
    VolumeUpdated {
        volume: u8,
    },
    MuteUpdated(bool),
    PlaybackTick(PlaybackState),
    MprisPlayPause,
    MprisNext,
    MprisPrevious,
    MprisStop,
    MprisSeek(i64),
    MprisSetPosition(f64),
    MprisSetLoopStatus(String),
    MprisSetShuffle(bool),
    MprisSetVolume(f64),
    RadioLoaded {
        seed_id: String,
        auto_play: bool,
        result: Result<Vec<Track>, String>,
    },
    LyricsLoaded {
        track_id: String,
        result: Result<LyricsData, String>,
    },
    DevicesListed(Vec<crate::model::AudioDevice>),
}

pub struct App {
    pub store: LibraryStore,
    pub view: View,
    pub tracks: Vec<Track>,
    pub artists: Vec<CollectionItem>,
    pub albums: Vec<CollectionItem>,
    pub search_tab: SearchTab,
    pub queue: Vec<Track>,
    pub queue_idx: usize,
    pub selected: usize,
    pub scroll: usize,
    pub current_index: Option<usize>,
    pending_next_idx: Option<usize>,
    pub current_track: Option<Track>,
    pub shuffle: bool,
    pub repeat: bool,
    pub repeat_one: bool,
    pub quality: crate::model::AudioQuality,
    pub offline_mode: bool,
    pub devices_modal_open: bool,
    pub devices: Vec<crate::model::AudioDevice>,
    pub device_idx: usize,
    pub sort_col: crate::model::SortColumn,
    pub sort_order: crate::model::SortOrder,
    pub radio: bool,
    pub radio_loading: bool,
    pub normalize: bool,

    pub lyrics_track_id: Option<String>,
    pub lyrics_data: Option<LyricsData>,
    pub lyrics_loading: bool,
    pub lyrics_error: Option<String>,
    pub lyrics_scroll: usize,
    pub lyrics_sel_idx: Option<usize>,
    pub lyrics_line_bounds: Vec<(Rect, usize)>,

    pub home_nav_idx: usize,
    pub search_gen: u64,
    pub search_tab_bounds: Vec<(Rect, SearchTab)>,
    pub table_rows_bounds: Option<Rect>,
    pub visible_row_indices: Vec<usize>,
    pub table_scroll: usize,
    pub sleep_timer_mode: SleepTimerMode,
    pub sleep_deadline: Option<std::time::Instant>,
    pending_resume_pos: Option<f64>,

    pub active_playlist_name: Option<String>,
    pub playlist_idx: usize,
    pub playlist_list_scroll: usize,
    pub playlist_track_idx: usize,
    pub playlist_focus: PlaylistFocus,
    pub prompt_mode: Option<PromptMode>,
    pub prompt_text: String,
    pub add_target: Option<Track>,
    pub add_picker_open: bool,
    pub add_picker_idx: usize,

    pub query: String,
    pub input_mode: bool,
    pub history_modal_open: bool,
    pub history_filter: String,
    pub history_idx: usize,
    search_hist_idx: isize,
    search_draft: String,

    pub volume_mode: bool,
    pub show_help: bool,
    pub help_scroll: usize,
    pub logo_btn_bounds: Option<Rect>,
    pub online_btn_bounds: Option<Rect>,
    pub quality_btn_bounds: Option<Rect>,
    pub device_btn_bounds: Option<Rect>,
    pub sidebar_item_bounds: Vec<(Rect, String)>,
    pub filter_bounds: Option<Rect>,
    pub col_header_bounds: Vec<(Rect, crate::model::SortColumn)>,
    pub np_title_bounds: Option<Rect>,
    pub vol_btn_bounds: Option<Rect>,
    pub viz_btn_bounds: Option<Rect>,
    pub progress_bounds: Option<Rect>,
    pub play_btn_bounds: Option<Rect>,
    pub prev_btn_bounds: Option<Rect>,
    pub next_btn_bounds: Option<Rect>,
    pub repeat_btn_bounds: Option<Rect>,
    pub shuffle_btn_bounds: Option<Rect>,
    pub playlist_list_bounds: Option<Rect>,
    pub filter_mode: bool,
    pub list_filter: String,

    pub searching: bool,
    pub status_msg: String,
    pub state: PlaybackState,
    pub was_playing: bool,
    pub play_gen: u64,
    pub play_loading: bool,
    play_grace_ticks: usize,
    consecutive_errors: usize,
    retried_current: bool,
    loading_ticks: usize,
    pub tick: usize,

    effect_tx: mpsc::UnboundedSender<Effect>,
}

impl App {
    pub fn new(
        store: LibraryStore,
        effect_tx: mpsc::UnboundedSender<Effect>,
    ) -> Self {
        let settings = store.load_settings();
        Self {
            store,
            view: View::Home,
            tracks: Vec::new(),
            artists: Vec::new(),
            albums: Vec::new(),
            search_tab: SearchTab::Songs,
            queue: Vec::new(),
            queue_idx: 0,
            selected: 1,
            scroll: 0,
            current_index: None,
            pending_next_idx: None,
            current_track: None,
            shuffle: settings.shuffle,
            repeat: settings.repeat,
            repeat_one: settings.repeat_one,
            quality: crate::model::AudioQuality::from_setting(&settings.quality),
            offline_mode: false,
            devices_modal_open: false,
            devices: Vec::new(),
            device_idx: 0,
            sort_col: crate::model::SortColumn::Index,
            sort_order: crate::model::SortOrder::Asc,
            radio: settings.radio,
            radio_loading: false,
            normalize: settings.normalize,
            lyrics_track_id: None,
            lyrics_data: None,
            lyrics_loading: false,
            lyrics_error: None,
            lyrics_scroll: 0,
            lyrics_sel_idx: None,
            lyrics_line_bounds: Vec::new(),
            home_nav_idx: 0,
            search_gen: 0,
            search_tab_bounds: Vec::new(),
            table_rows_bounds: None,
            visible_row_indices: Vec::new(),
            table_scroll: 0,
            sleep_timer_mode: SleepTimerMode::Off,
            sleep_deadline: None,
            pending_resume_pos: None,
            active_playlist_name: None,
            playlist_idx: 0,
            playlist_list_scroll: 0,
            playlist_track_idx: 0,
            playlist_focus: PlaylistFocus::List,
            prompt_mode: None,
            prompt_text: String::new(),
            add_target: None,
            add_picker_open: false,
            add_picker_idx: 0,
            query: String::new(),
            input_mode: false,
            history_modal_open: false,
            history_filter: String::new(),
            history_idx: 0,
            search_hist_idx: -1,
            search_draft: String::new(),
            volume_mode: false,
            show_help: false,
            help_scroll: 0,
            logo_btn_bounds: None,
            online_btn_bounds: None,
            quality_btn_bounds: None,
            device_btn_bounds: None,
            sidebar_item_bounds: Vec::new(),
            filter_bounds: None,
            col_header_bounds: Vec::new(),
            np_title_bounds: None,
            vol_btn_bounds: None,
            viz_btn_bounds: None,
            progress_bounds: None,
            play_btn_bounds: None,
            prev_btn_bounds: None,
            next_btn_bounds: None,
            repeat_btn_bounds: None,
            shuffle_btn_bounds: None,
            playlist_list_bounds: None,
            filter_mode: false,
            list_filter: String::new(),
            searching: false,
            status_msg: "Ready — press ctrl+f to search or ? for help".to_string(),
            state: PlaybackState::default(),
            was_playing: false,
            play_gen: 0,
            play_loading: false,
            play_grace_ticks: 0,
            consecutive_errors: 0,
            retried_current: false,
            loading_ticks: 0,
            tick: 0,
            effect_tx,
        }
    }

    pub fn set_view(&mut self, view: View) {
        if self.view != view {
            self.view = view;
            self.list_filter.clear();
            self.filter_mode = false;
            self.table_rows_bounds = None;
            self.visible_row_indices.clear();
            self.table_scroll = 0;
        }
    }

    pub fn home_nav_targets() -> &'static [&'static str] {
        &["home", "search", "liked", "history", "playlists", "devices"]
    }

    pub fn open_sidebar_target(&mut self, target: &str) {
        match target {
            "home" => {
                self.set_view(View::Home);
                self.active_playlist_name = None;
                self.list_filter.clear();
                self.filter_mode = false;
            }
            "search" => {
                self.input_mode = true;
                self.search_hist_idx = -1;
                self.search_draft = self.query.clone();
            }
            "liked" => {
                self.active_playlist_name = Some("liked songs".to_string());
                self.tracks = self.store.saved();
                self.search_tab = SearchTab::Songs;
                self.list_filter.clear();
                self.filter_mode = false;
                self.set_view(View::Tracks);
                self.selected = 0;
                self.scroll = 0;
            }
            "history" => {
                self.active_playlist_name = Some("history".to_string());
                self.tracks = self.store.history();
                self.search_tab = SearchTab::Songs;
                self.list_filter.clear();
                self.filter_mode = false;
                self.set_view(View::Tracks);
                self.selected = 0;
                self.scroll = 0;
            }
            "playlists" => {
                self.set_view(View::Playlists);
                self.playlist_focus = PlaylistFocus::List;
            }
            "devices" => {
                self.open_devices_modal();
            }
            s if s.starts_with("playlist:") => {
                let name = s.trim_start_matches("playlist:");
                if let Some(pl) = self.store.playlists().iter().find(|p| p.name == name).cloned() {
                    self.active_playlist_name = Some(pl.name);
                    self.tracks = pl.tracks;
                    self.search_tab = SearchTab::Songs;
                    self.list_filter.clear();
                    self.filter_mode = false;
                    self.set_view(View::Tracks);
                    self.selected = 0;
                    self.scroll = 0;
                }
            }
            _ => {}
        }
    }

    pub fn save_session(&self) {
        self.store.save_session(&crate::store::SessionState {
            queue: self.queue.clone(),
            current_index: self.current_index,
            position: self.state.position.max(0.0),
        });
    }

    pub fn restore_session(&mut self) {
        let session = self.store.load_session();
        if session.queue.is_empty() {
            return;
        }
        self.queue = session.queue;
        if let Some(idx) = session.current_index {
            if idx < self.queue.len() {
                let track = self.queue[idx].clone();
                self.current_index = Some(idx);
                self.queue_idx = idx;
                self.current_track = Some(track.clone());
                self.state.position = session.position.max(0.0);
                self.state.duration = track.duration.unwrap_or(0) as f64;
                self.state.paused = true;
                self.state.idle = true;
                self.pending_resume_pos = (session.position > 1.0).then_some(session.position);
                self.status_msg = format!("Resumed (paused): {} — Space to play", track.title);
            }
        }
    }

    pub fn cycle_sleep_timer(&mut self) {
        use std::time::{Duration, Instant};
        match self.sleep_timer_mode {
            SleepTimerMode::Off => {
                self.sleep_timer_mode = SleepTimerMode::Min15;
                self.sleep_deadline = Some(Instant::now() + Duration::from_secs(15 * 60));
                self.status_msg = "Sleep timer: 15m".to_string();
            }
            SleepTimerMode::Min15 => {
                self.sleep_timer_mode = SleepTimerMode::Min30;
                self.sleep_deadline = Some(Instant::now() + Duration::from_secs(30 * 60));
                self.status_msg = "Sleep timer: 30m".to_string();
            }
            SleepTimerMode::Min30 => {
                self.sleep_timer_mode = SleepTimerMode::Min60;
                self.sleep_deadline = Some(Instant::now() + Duration::from_secs(60 * 60));
                self.status_msg = "Sleep timer: 60m".to_string();
            }
            SleepTimerMode::Min60 => {
                self.sleep_timer_mode = SleepTimerMode::EndOfTrack;
                self.sleep_deadline = None;
                self.status_msg = "Sleep timer: end of track".to_string();
            }
            SleepTimerMode::EndOfTrack => {
                self.sleep_timer_mode = SleepTimerMode::Off;
                self.sleep_deadline = None;
                self.status_msg = "Sleep timer: off".to_string();
            }
        }
    }

    pub fn sleep_timer_label(&self) -> Option<String> {
        match self.sleep_timer_mode {
            SleepTimerMode::Off => None,
            SleepTimerMode::EndOfTrack => Some("z eot".to_string()),
            SleepTimerMode::Min15 | SleepTimerMode::Min30 | SleepTimerMode::Min60 => {
                let deadline = self.sleep_deadline?;
                let rem = deadline.saturating_duration_since(std::time::Instant::now()).as_secs();
                let mins = rem / 60;
                let secs = rem % 60;
                Some(format!("z {mins}:{secs:02}"))
            }
        }
    }

    pub fn check_sleep_timer(&mut self) {
        if let Some(deadline) = self.sleep_deadline {
            if std::time::Instant::now() >= deadline {
                self.sleep_timer_mode = SleepTimerMode::Off;
                self.sleep_deadline = None;
                if !self.state.paused && !self.state.idle {
                    self.state.paused = true;
                    self.emit(Effect::TogglePause);
                }
                self.status_msg = "Sleep timer paused playback".to_string();
            }
        }
    }

    fn effective_duration(&self) -> f64 {
        if self.state.duration > 0.0 {
            self.state.duration
        } else {
            self.current_track
                .as_ref()
                .and_then(|t| t.duration)
                .unwrap_or(0) as f64
        }
    }

    pub fn seek_relative(&mut self, delta: i64) {
        if self.current_track.is_some() {
            let max_dur = self.effective_duration();
            let next = if max_dur > 0.0 {
                (self.state.position + delta as f64).clamp(0.0, max_dur)
            } else {
                (self.state.position + delta as f64).max(0.0)
            };
            self.state.position = next;
        }
        self.emit(Effect::Seek(delta));
    }

    pub fn seek_absolute(&mut self, pos_s: f64) {
        let max_dur = self.effective_duration();
        let target = if max_dur > 0.0 {
            pos_s.clamp(0.0, max_dur)
        } else {
            pos_s.max(0.0)
        };
        self.state.position = target;
        self.emit(Effect::SeekAbsolute(target));
    }

    pub fn move_playlist_track(&mut self, delta: isize) {
        let Some(pl) = self.current_playlist() else {
            return;
        };
        if pl.tracks.len() < 2 {
            return;
        }
        let from = self.playlist_track_idx.min(pl.tracks.len() - 1);
        let to_signed = from as isize + delta;
        if to_signed < 0 || to_signed >= pl.tracks.len() as isize {
            return;
        }
        let to = to_signed as usize;
        match self.store.reorder_playlist_track(&pl.name, from, to) {
            Ok(updated) => {
                if self.active_playlist_name.as_deref() == Some(&pl.name) {
                    self.tracks = updated.clone();
                }
                self.playlist_track_idx = to;
                self.status_msg = format!("Moved '{}' to #{}", updated[to].title, to + 1);
            }
            Err(e) => {
                self.status_msg = format!("Reorder failed: {e}");
            }
        }
    }

    fn navigate_visible_row(&self, current: usize, delta: isize, fallback_len: usize) -> usize {
        if !self.visible_row_indices.is_empty() {
            let len = self.visible_row_indices.len();
            if let Some(pos) = self.visible_row_indices.iter().position(|&idx| idx == current) {
                let next_pos = if delta >= 0 {
                    (pos + delta as usize).min(len - 1)
                } else {
                    pos.saturating_sub((-delta) as usize)
                };
                return self.visible_row_indices[next_pos];
            }
            return self.visible_row_indices[0];
        }
        if fallback_len == 0 {
            return 0;
        }
        if delta >= 0 {
            (current + delta as usize).min(fallback_len - 1)
        } else {
            current.saturating_sub((-delta) as usize)
        }
    }

    pub fn toggle_play_pause(&mut self) {
        if self.current_track.is_some() && self.state.idle && !self.play_loading {
            if let Some(idx) = self.current_index {
                self.play_index(idx);
                return;
            } else if let Some(track) = self.current_track.clone() {
                self.play_track(track, None);
                return;
            }
        }
        self.emit(Effect::TogglePause);
    }

    fn emit(&self, eff: Effect) {
        let _ = self.effect_tx.send(eff);
    }

    pub fn start_search(&mut self, query: &str) {
        let q = query.trim().to_string();
        self.input_mode = false;
        self.search_hist_idx = -1;
        if q.is_empty() {
            return;
        }
        if self.offline_mode {
            self.status_msg = "Offline mode — search unavailable".to_string();
            return;
        }
        self.search_gen = self.search_gen.wrapping_add(1);
        let gen = self.search_gen;
        self.store.record_search(&q, 50);
        self.searching = true;
        self.status_msg = format!("Searching: {q}");
        self.emit(Effect::Search { gen, query: q });
    }

    pub fn play_track(&mut self, track: Track, index: Option<usize>) {
        if self.offline_mode {
            self.status_msg = "Offline mode — playback unavailable".to_string();
            return;
        }
        self.current_index = index;
        self.pending_next_idx = None;
        self.current_track = Some(track.clone());
        self.play_gen = self.play_gen.wrapping_add(1);
        let gen = self.play_gen;
        self.play_loading = true;
        self.play_grace_ticks = 0;
        self.was_playing = false;
        self.retried_current = false;
        self.consecutive_errors = 0;
        self.loading_ticks = 0;
        self.state.idle = true;
        self.state.position = 0.0;
        self.state.duration = 0.0;
        self.status_msg = format!("Loading: {}", track.title);
        self.store.record_play(track.clone(), 25);
        self.save_session();
        self.emit(Effect::PlayTrack {
            gen,
            track: track.clone(),
        });
        if self.view == View::Lyrics {
            self.request_lyrics(&track);
        }
        if self.radio && !self.radio_loading && !self.repeat && self.upcoming_count() <= 1 {
            self.radio_loading = true;
            self.emit(Effect::FetchRadio {
                seed_id: track.id.clone(),
                auto_play: false,
            });
        }
    }

    pub fn request_lyrics(&mut self, track: &Track) {
        if self.offline_mode {
            self.lyrics_error = Some("Offline mode — lyrics unavailable".to_string());
            self.lyrics_loading = false;
            return;
        }
        if self.lyrics_track_id.as_deref() == Some(&track.id)
            && (self.lyrics_loading || self.lyrics_data.is_some())
        {
            return;
        }
        self.lyrics_track_id = Some(track.id.clone());
        self.lyrics_data = None;
        self.lyrics_error = None;
        self.lyrics_loading = true;
        self.lyrics_scroll = 0;
        self.lyrics_sel_idx = None;
        self.emit(Effect::FetchLyrics(track.clone()));
    }

    fn save_settings(&self) {
        self.store.save_settings(&AppSettings {
            normalize: self.normalize,
            radio: self.radio,
            shuffle: self.shuffle,
            repeat: self.repeat,
            repeat_one: self.repeat_one,
            quality: self.quality.label().to_string(),
        });
    }

    pub fn active_device_label(&self) -> String {
        self.devices
            .iter()
            .find(|d| d.active)
            .map(|d| d.label.clone())
            .unwrap_or_else(|| "desktop".to_string())
    }

    pub fn cycle_quality(&mut self) {
        self.quality = self.quality.cycle();
        self.status_msg = format!("Quality: {}", self.quality.label());
        self.emit(Effect::SetQuality(self.quality));
        self.save_settings();
    }

    pub fn toggle_offline(&mut self) {
        self.offline_mode = !self.offline_mode;
        self.status_msg = if self.offline_mode {
            "Offline mode enabled".to_string()
        } else {
            "Online".to_string()
        };
    }

    pub fn open_devices_modal(&mut self) {
        self.devices_modal_open = true;
        self.device_idx = self.devices.iter().position(|d| d.active).unwrap_or(0);
        self.emit(Effect::ListDevices);
    }

    pub fn toggle_sort(&mut self, col: crate::model::SortColumn) {
        if self.sort_col == col {
            self.sort_order = match self.sort_order {
                crate::model::SortOrder::Asc => crate::model::SortOrder::Desc,
                crate::model::SortOrder::Desc => crate::model::SortOrder::Asc,
            };
        } else {
            self.sort_col = col;
            self.sort_order = crate::model::SortOrder::Asc;
        }
    }

    pub fn replay_current(&mut self) {
        if self.current_track.is_some() {
            self.state.position = 0.0;
            self.state.paused = false;
            if self.state.idle {
                if let Some(idx) = self.current_index {
                    self.play_index(idx);
                    return;
                }
            }
            self.status_msg = "Replaying from 00:00".to_string();
            self.emit(Effect::Replay);
        } else if let Some(idx) = self.current_index {
            self.play_index(idx);
        }
    }

    pub fn cycle_repeat(&mut self) {
        // Spec order: off -> repeat all -> repeat one -> off
        if !self.repeat {
            self.repeat = true;
            self.repeat_one = false;
            self.status_msg = "Repeat: All".to_string();
        } else if !self.repeat_one {
            self.repeat = true;
            self.repeat_one = true;
            self.status_msg = "Repeat: One".to_string();
        } else {
            self.repeat = false;
            self.repeat_one = false;
            self.status_msg = "Repeat: Off".to_string();
        }
        self.save_settings();
    }

    pub fn play_index(&mut self, idx: usize) {
        if self.queue.is_empty() && !self.tracks.is_empty() {
            self.queue = self.tracks.clone();
        }
        if let Some(track) = self.queue.get(idx).cloned() {
            self.play_track(track, Some(idx));
        }
    }

    pub fn play_from_tracks(&mut self, idx: usize) {
        if let Some(track) = self.tracks.get(idx).cloned() {
            self.pending_next_idx = None;
            if self.active_playlist_name.is_some() {
                self.queue = self.tracks.clone();
                self.queue_idx = idx;
                self.play_index(idx);
            } else {
                // Playing from search results: queue only the chosen track so
                // Radio ("Up Next") populates a unique continuation instead of
                // stepping through the remaining search results.
                self.queue = vec![track];
                self.queue_idx = 0;
                self.play_index(0);
            }
        }
    }

    /// Caps `self.queue` at `MAX_QUEUE_LEN`, preferring to drop oldest played items before `current_index`.
    /// Returns the number of items removed from the front of the queue.
    pub fn trim_queue(&mut self) -> usize {
        self.trim_queue_protecting(None).0
    }

    /// Caps `self.queue` at `MAX_QUEUE_LEN`, preferring to drop oldest played items before `current_index`.
    /// When `protect_idx` is provided and would be dropped by tail truncation, removes excess items
    /// after `protect_idx` first and then before `protect_idx` (keeping index `0` if it is `current_index`).
    /// Returns `(dropped_from_front, updated_protect_idx)`.
    pub fn trim_queue_protecting(&mut self, protect_idx: Option<usize>) -> (usize, Option<usize>) {
        if self.queue.len() <= MAX_QUEUE_LEN {
            return (0, protect_idx.filter(|&p| p < self.queue.len()));
        }
        let overflow = self.queue.len() - MAX_QUEUE_LEN;
        let drop_front = match self.current_index {
            Some(cur) => overflow.min(cur),
            None => overflow,
        };
        let mut protect = protect_idx;
        if drop_front > 0 {
            self.queue.drain(0..drop_front);
            self.current_index = self.current_index.map(|c| c.saturating_sub(drop_front));
            self.queue_idx = self.queue_idx.saturating_sub(drop_front);
            self.pending_next_idx = self.pending_next_idx.and_then(|p| p.checked_sub(drop_front));
            protect = protect.and_then(|p| p.checked_sub(drop_front));
        }
        if self.queue.len() > MAX_QUEUE_LEN {
            let tail_overflow = self.queue.len() - MAX_QUEUE_LEN;
            if let Some(p) = protect.filter(|&p| p >= MAX_QUEUE_LEN && p < self.queue.len()) {
                let after = self.queue.len() - (p + 1);
                let drop_after = tail_overflow.min(after);
                if drop_after > 0 {
                    let keep_end = self.queue.len() - drop_after;
                    self.queue.truncate(keep_end);
                }
                let rem = self.queue.len().saturating_sub(MAX_QUEUE_LEN);
                if rem > 0 {
                    let min_start = if self.current_index == Some(0) { 1 } else { 0 };
                    let drain_start = p.saturating_sub(rem).max(min_start);
                    let drain_end = (drain_start + rem).min(p);
                    let drained = drain_end.saturating_sub(drain_start);
                    if drained > 0 {
                        self.queue.drain(drain_start..drain_end);
                        let shift = |idx: usize| -> Option<usize> {
                            if idx < drain_start {
                                Some(idx)
                            } else if idx >= drain_end {
                                Some(idx - drained)
                            } else {
                                None
                            }
                        };
                        let max_idx = self.queue.len().saturating_sub(1);
                        self.current_index = self.current_index.and_then(shift);
                        self.queue_idx = shift(self.queue_idx).unwrap_or(drain_start.min(max_idx));
                        self.pending_next_idx = self.pending_next_idx.and_then(shift);
                        protect = Some(p - drained);
                    }
                }
                if self.queue.len() > MAX_QUEUE_LEN {
                    self.queue.truncate(MAX_QUEUE_LEN);
                    let max_idx = self.queue.len().saturating_sub(1);
                    self.queue_idx = self.queue_idx.min(max_idx);
                    self.current_index = self.current_index.map(|c| c.min(max_idx));
                    self.pending_next_idx =
                        self.pending_next_idx.filter(|&x| x < self.queue.len());
                    protect = protect.filter(|&x| x < self.queue.len());
                }
            } else {
                self.queue.truncate(MAX_QUEUE_LEN);
                let max_idx = self.queue.len().saturating_sub(1);
                self.queue_idx = self.queue_idx.min(max_idx);
                self.current_index = self.current_index.map(|c| c.min(max_idx));
                self.pending_next_idx = self.pending_next_idx.filter(|&p| p < self.queue.len());
                protect = protect.filter(|&p| p < self.queue.len());
            }
        }
        (drop_front, protect)
    }

    pub fn play_from_home(&mut self, track: Track) {
        self.pending_next_idx = None;
        if let Some(pos) = self.queue.iter().position(|t| t.id == track.id) {
            self.queue_idx = pos;
            self.play_track(track, Some(pos));
        } else {
            self.queue.push(track.clone());
            let pos = self.queue.len() - 1;
            let (_dropped, new_pos) = self.trim_queue_protecting(Some(pos));
            let final_pos = new_pos.unwrap_or_else(|| self.queue.len().saturating_sub(1));
            self.queue_idx = final_pos;
            self.play_track(track, Some(final_pos));
        }
    }

    pub fn enqueue_track(&mut self, track: Track, play_next: bool) {
        if play_next {
            let insert_at = match self.current_index {
                Some(cur) if cur < self.queue.len() => cur + 1,
                _ => 0,
            };
            let title = track.title.clone();
            self.queue.insert(insert_at, track);
            let (_dropped, new_pos) = self.trim_queue_protecting(Some(insert_at));
            self.status_msg = if new_pos.is_some() {
                format!("Playing next: {title}")
            } else {
                format!("Queue full ({MAX_QUEUE_LEN}) — dropped: {title}")
            };
        } else {
            let title = track.title.clone();
            self.queue.push(track);
            let inserted = self.queue.len() - 1;
            let (_dropped, new_pos) = self.trim_queue_protecting(Some(inserted));
            self.status_msg = if let Some(pos) = new_pos {
                format!("Queued: {title} (#{})", pos + 1)
            } else {
                format!("Queue full ({MAX_QUEUE_LEN}) — dropped: {title}")
            };
        }
    }

    pub fn move_queue_item(&mut self, delta: isize) {
        if self.queue.len() < 2 {
            return;
        }
        let from = self.queue_idx.min(self.queue.len() - 1);
        let to_signed = from as isize + delta;
        if to_signed < 0 || to_signed >= self.queue.len() as isize {
            return;
        }
        let to = to_signed as usize;
        self.queue.swap(from, to);
        if self.current_index == Some(from) {
            self.current_index = Some(to);
        } else if self.current_index == Some(to) {
            self.current_index = Some(from);
        }
        self.queue_idx = to;
        self.status_msg = format!("Moved '{}' to #{}", self.queue[to].title, to + 1);
    }

    pub fn remove_queue_item(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let idx = self.queue_idx.min(self.queue.len() - 1);
        let removed = self.queue.remove(idx);
        if let Some(cur) = self.current_index {
            if idx < cur {
                self.current_index = Some(cur - 1);
            } else if idx == cur {
                self.current_index = None;
                self.pending_next_idx = if idx < self.queue.len() {
                    Some(idx)
                } else {
                    None
                };
            }
        } else if let Some(pending) = self.pending_next_idx {
            if idx < pending {
                self.pending_next_idx = Some(pending - 1);
            } else if idx == pending && idx >= self.queue.len() {
                self.pending_next_idx = None;
            }
        }
        if self.queue.is_empty() {
            self.queue_idx = 0;
        } else {
            self.queue_idx = idx.min(self.queue.len() - 1);
        }
        self.status_msg = format!("Removed from queue: {}", removed.title);
    }

    pub fn clear_upcoming_queue(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let removed_count = match self.current_index {
            Some(cur) if cur + 1 < self.queue.len() => {
                let n = self.queue.len() - (cur + 1);
                self.queue.truncate(cur + 1);
                self.queue_idx = self.queue_idx.min(self.queue.len() - 1);
                n
            }
            Some(cur) if cur < self.queue.len() => 0,
            _ => {
                let n = self.queue.len();
                self.queue.clear();
                self.queue_idx = 0;
                self.pending_next_idx = None;
                n
            }
        };
        self.status_msg = if removed_count == 0 {
            "No upcoming tracks to clear".to_string()
        } else {
            format!("Cleared {removed_count} upcoming tracks")
        };
    }

    pub fn upcoming_count(&self) -> usize {
        if self.queue.is_empty() {
            return 0;
        }
        match self.current_index {
            Some(cur) if cur < self.queue.len() => self.queue.len() - (cur + 1),
            _ => self.queue.len(),
        }
    }

    pub fn play_next(&mut self) {
        if self.queue.is_empty() && !self.tracks.is_empty() {
            self.queue = self.tracks.clone();
        }
        if self.queue.is_empty() {
            return;
        }
        let idx = if let Some(pending) = self.pending_next_idx.take() {
            pending.min(self.queue.len() - 1)
        } else if let Some(cur) = self.current_index.filter(|_| self.repeat && self.repeat_one) {
            cur.min(self.queue.len() - 1)
        } else if self.shuffle {
            let len = self.queue.len();
            if len > 1 {
                let mut rng = rand::thread_rng();
                let mut pick = rng.gen_range(0..len);
                if Some(pick) == self.current_index {
                    pick = (pick + 1 + rng.gen_range(0..(len - 1))) % len;
                }
                pick
            } else {
                0
            }
        } else {
            match self.current_index {
                None => 0,
                Some(i) if i + 1 < self.queue.len() => i + 1,
                Some(_) => {
                    if self.repeat {
                        0
                    } else if self.radio && !self.radio_loading && !self.offline_mode {
                        if let Some(seed) = self.current_track.as_ref().map(|t| t.id.clone()) {
                            self.radio_loading = true;
                            self.status_msg = "Loading Radio Mix...".to_string();
                            self.emit(Effect::FetchRadio {
                                seed_id: seed,
                                auto_play: true,
                            });
                            return;
                        }
                        return;
                    } else {
                        self.status_msg = "End of queue".to_string();
                        return;
                    }
                }
            }
        };
        self.play_index(idx);
    }

    pub fn play_prev(&mut self) {
        // Spec: if past first ~3s, restart current track to 0:00
        if self.current_track.is_some() && !self.state.idle && self.state.position > 3.0 {
            self.replay_current();
            return;
        }
        if self.queue.is_empty() && !self.tracks.is_empty() {
            self.queue = self.tracks.clone();
        }
        if self.queue.is_empty() {
            return;
        }
        let idx = match self.current_index {
            None | Some(0) => self.queue.len() - 1,
            Some(i) => (i - 1).min(self.queue.len() - 1),
        };
        self.play_index(idx);
    }

    fn set_volume(&mut self, value: i32) {
        let clamped = value.clamp(0, 100) as u8;
        self.state.volume = clamped;
        if self.current_track.is_none() {
            self.status_msg = format!("Volume: {clamped}%");
        }
        self.emit(Effect::SetVolume(clamped as i32));
    }

    fn adjust_volume(&mut self, delta: i32) {
        let next = (self.state.volume as i32 + delta).clamp(0, 100) as u8;
        self.state.volume = next;
        if self.current_track.is_none() {
            self.status_msg = format!("Volume: {next}%");
        }
        self.emit(Effect::AddVolume(delta));
    }

    fn toggle_mute(&mut self) {
        self.state.muted = !self.state.muted;
        if self.current_track.is_none() {
            self.status_msg = if self.state.muted {
                "Muted".to_string()
            } else {
                format!("Unmuted ({}%)", self.state.volume)
            };
        }
        self.emit(Effect::ToggleMute);
    }

    pub fn current_playlist(&mut self) -> Option<Playlist> {
        let playlists = self.store.playlists();
        if playlists.is_empty() {
            self.playlist_idx = 0;
            self.playlist_track_idx = 0;
            return None;
        }
        self.playlist_idx = self.playlist_idx.min(playlists.len() - 1);
        Some(playlists[self.playlist_idx].clone())
    }

    fn activate_playlist(&mut self, pl: &Playlist, track_index: usize) {
        self.pending_next_idx = None;
        self.tracks = pl.tracks.clone();
        self.queue = pl.tracks.clone();
        self.active_playlist_name = Some(pl.name.clone());
        self.selected = if self.tracks.is_empty() {
            0
        } else {
            track_index.min(self.tracks.len() - 1)
        };
        self.queue_idx = self.selected;
        self.scroll = 0;
        if !pl.tracks.is_empty() {
            let idx = track_index.min(pl.tracks.len() - 1);
            let title = pl.tracks[idx].title.clone();
            self.play_index(idx);
            self.status_msg = format!("Playlist [{}]: {}", pl.name, title);
        } else {
            self.status_msg = format!("Switched to empty playlist: {}", pl.name);
        }
    }

    fn selected_context_track(&mut self) -> Option<Track> {
        match self.view {
            View::Tracks => self.tracks.get(self.selected).cloned(),
            View::Queue => self.queue.get(self.queue_idx).cloned(),
            View::Home | View::Lyrics => self.current_track.clone(),
            View::Playlists => {
                let pl = self.current_playlist()?;
                pl.tracks.get(self.playlist_track_idx).cloned()
            }
        }
        .or_else(|| self.current_track.clone())
    }

    fn submit_prompt(&mut self) {
        let name = self.prompt_text.trim().to_string();
        let mode = self.prompt_mode.take();
        self.prompt_text.clear();
        let Some(mode) = mode else {
            return;
        };
        if name.is_empty() {
            return;
        }
        match mode {
            PromptMode::CreatePlaylist => {
                if let Ok((pl, _created, _)) = self.store.create_playlist(&name, Vec::new()) {
                    let playlists = self.store.playlists();
                    self.playlist_idx = playlists
                        .iter()
                        .position(|p| p.name == pl.name)
                        .unwrap_or(0);
                    self.playlist_track_idx = 0;
                    self.status_msg = format!("Created playlist: {}", pl.name);
                }
            }
            PromptMode::SaveQueue => {
                let tracks = if !self.queue.is_empty() {
                    self.queue.clone()
                } else {
                    self.tracks.clone()
                };
                if let Ok(pl) = self.store.save_playlist(&name, tracks) {
                    self.active_playlist_name = Some(pl.name.clone());
                    let playlists = self.store.playlists();
                    self.playlist_idx = playlists
                        .iter()
                        .position(|p| p.name == pl.name)
                        .unwrap_or(0);
                    self.playlist_track_idx = 0;
                    self.status_msg =
                        format!("Saved {} tracks to playlist: {}", pl.tracks.len(), pl.name);
                }
            }
            PromptMode::AddNewPlaylist => {
                if let Some(target) = self.add_target.take() {
                    if let Ok((pl, _created, _added)) =
                        self.store.create_playlist(&name, vec![target])
                    {
                        self.status_msg = format!("Added to new playlist: {}", pl.name);
                    }
                }
            }
            PromptMode::RenamePlaylist(old_name) => {
                match self.store.rename_playlist(&old_name, &name) {
                    Ok(pl) => {
                        if self.active_playlist_name.as_deref() == Some(old_name.as_str()) {
                            self.active_playlist_name = Some(pl.name.clone());
                        }
                        let playlists = self.store.playlists();
                        self.playlist_idx = playlists
                            .iter()
                            .position(|p| p.name == pl.name)
                            .unwrap_or(0);
                        self.status_msg = format!("Renamed playlist to: {}", pl.name);
                    }
                    Err(err) => {
                        self.status_msg = format!("Rename failed: {err}");
                    }
                }
            }
        }
    }

    pub fn handle_bg_event(&mut self, ev: BgEvent) {
        match ev {
            BgEvent::SearchFinished {
                gen,
                query: _,
                result,
                artists,
                albums,
            } => {
                if gen != self.search_gen {
                    return;
                }
                self.searching = false;
                self.artists = artists;
                self.albums = albums;
                self.search_tab = SearchTab::Songs;
                self.list_filter.clear();
                self.filter_mode = false;
                match result {
                    Ok(results) => {
                        let count = results.len();
                        let ac = self.artists.len();
                        let alc = self.albums.len();
                        self.tracks = results;
                        self.active_playlist_name = None;
                        self.set_view(View::Tracks);
                        self.selected = 0;
                        self.scroll = 0;
                        self.status_msg = if count > 0 || ac > 0 || alc > 0 {
                            format!("{count} songs · {ac} artists · {alc} albums (1/2/3 to switch)")
                        } else {
                            "No results".to_string()
                        };
                    }
                    Err(err) => {
                        self.status_msg = format!("Search error: {err}");
                    }
                }
            }
            BgEvent::CollectionLoaded { name, result } => {
                self.searching = false;
                self.list_filter.clear();
                self.filter_mode = false;
                match result {
                    Ok(results) => {
                        let count = results.len();
                        self.tracks = results;
                        self.active_playlist_name = Some(name.clone());
                        self.search_tab = SearchTab::Songs;
                        self.set_view(View::Tracks);
                        self.selected = 0;
                        self.scroll = 0;
                        self.status_msg = format!("{name}: {count} tracks");
                    }
                    Err(err) => {
                        self.status_msg = format!("Failed to load {name}: {err}");
                    }
                }
            }
            BgEvent::PlayStarted { gen } => {
                if gen == self.play_gen {
                    self.play_loading = false;
                    self.play_grace_ticks = 25; // ~3s grace for mpv loadfile transition
                    self.loading_ticks = 0;
                    if let Some(pos) = self.pending_resume_pos.take() {
                        self.state.position = pos;
                        self.emit(Effect::SeekAbsolute(pos));
                    }
                    // Only prefetch next track after current track has actually started playing
                    if !self.repeat && !self.shuffle {
                        if let Some(i) = self.current_index {
                            if let Some(next) = self.queue.get(i + 1).cloned() {
                                self.emit(Effect::PrefetchTrack(next));
                            }
                        }
                    }
                }
            }
            BgEvent::PlayError { gen, error: err } => {
                if gen != self.play_gen {
                    return;
                }
                self.play_loading = false;
                if !self.retried_current {
                    if let Some(track) = self.current_track.clone() {
                        self.retried_current = true;
                        self.play_loading = true;
                        self.play_grace_ticks = 0;
                        self.loading_ticks = 0;
                        self.status_msg = format!("Retrying: {}", track.title);
                        self.emit(Effect::RetryTrack { gen, track });
                        return;
                    }
                }
                self.consecutive_errors = self.consecutive_errors.saturating_add(1);
                self.status_msg = format!("Playback error: {err}");
                // Cap consecutive auto-skips so a temporary outage never cascades through the queue
                if self.queue.len() > 1 && self.consecutive_errors <= 1 {
                    let errs = self.consecutive_errors;
                    self.play_next();
                    self.consecutive_errors = errs;
                }
            }
            BgEvent::VolumeUpdated { volume } => {
                self.state.volume = volume;
            }
            BgEvent::MuteUpdated(muted) => {
                self.state.muted = muted;
            }
            BgEvent::PlaybackTick(st) => {
                if self.play_loading {
                    self.state.volume = st.volume;
                    self.state.muted = st.muted;
                    self.state.system_synced = st.system_synced;
                    return;
                }
                self.state = st;
                if !st.idle && st.duration > 0.0 {
                    self.was_playing = true;
                    self.play_grace_ticks = 0;
                    self.consecutive_errors = 0;
                    self.loading_ticks = 0;
                } else if self.play_grace_ticks > 0 {
                    // Ignore transient idle-active=true immediately after mpv loadfile
                    self.play_grace_ticks -= 1;
                    self.loading_ticks = 0;
                } else if self.was_playing && st.idle && self.current_track.is_some() {
                    self.was_playing = false;
                    self.loading_ticks = 0;
                    if self.sleep_timer_mode == SleepTimerMode::EndOfTrack {
                        self.sleep_timer_mode = SleepTimerMode::Off;
                        self.sleep_deadline = None;
                        self.state.paused = true;
                        self.state.position = 0.0;
                        self.status_msg = "Sleep timer stopped at end of track".to_string();
                    } else {
                        self.play_next();
                    }
                } else if !self.was_playing && st.idle {
                    if let Some(track) = self.current_track.clone() {
                        self.loading_ticks += 1;
                        if self.loading_ticks >= 250 {
                            self.loading_ticks = 0;
                            if !self.retried_current {
                                self.retried_current = true;
                                self.play_loading = true;
                                self.play_grace_ticks = 0;
                                self.status_msg = format!("Retrying: {}", track.title);
                                self.emit(Effect::RetryTrack {
                                    gen: self.play_gen,
                                    track,
                                });
                            } else {
                                self.consecutive_errors = self.consecutive_errors.saturating_add(1);
                                self.status_msg = format!("Skipped unplayable: {}", track.title);
                                if self.queue.len() > 1 && self.consecutive_errors <= 1 {
                                    let errs = self.consecutive_errors;
                                    self.play_next();
                                    self.consecutive_errors = errs;
                                }
                            }
                        }
                    }
                }
            }
            BgEvent::MprisPlayPause => self.toggle_play_pause(),
            BgEvent::MprisNext => self.play_next(),
            BgEvent::MprisPrevious => self.play_prev(),
            BgEvent::MprisStop => {
                self.current_track = None;
                self.was_playing = false;
                self.state.idle = true;
                self.state.position = 0.0;
                self.state.duration = 0.0;
                self.emit(Effect::Stop);
            }
            BgEvent::MprisSeek(secs) => self.seek_relative(secs),
            BgEvent::MprisSetPosition(pos_s) => self.seek_absolute(pos_s),
            BgEvent::MprisSetLoopStatus(status) => {
                match status.as_str() {
                    "Track" => {
                        self.repeat = true;
                        self.repeat_one = true;
                        self.status_msg = "Repeat: One".to_string();
                    }
                    "Playlist" => {
                        self.repeat = true;
                        self.repeat_one = false;
                        self.status_msg = "Repeat: All".to_string();
                    }
                    _ => {
                        self.repeat = false;
                        self.repeat_one = false;
                        self.status_msg = "Repeat: Off".to_string();
                    }
                }
                self.save_settings();
            }
            BgEvent::MprisSetShuffle(sh) => {
                self.shuffle = sh;
                self.status_msg = format!("Shuffle: {}", if self.shuffle { "On" } else { "Off" });
                self.save_settings();
            }
            BgEvent::MprisSetVolume(vol) => {
                self.set_volume((vol.clamp(0.0, 1.0) * 100.0).round() as i32);
            }
            BgEvent::DevicesListed(devs) => {
                self.devices = devs;
                if self.device_idx >= self.devices.len() {
                    self.device_idx = 0;
                }
            }
            BgEvent::RadioLoaded {
                seed_id: _,
                auto_play,
                result,
            } => {
                self.radio_loading = false;
                match result {
                    Ok(items) => {
                        let start_idx = self.queue.len();
                        let mut added = 0;
                        for t in items {
                            if !self.queue.iter().any(|q| q.id == t.id) {
                                self.queue.push(t);
                                added += 1;
                            }
                        }
                        let dropped = self.trim_queue();
                        if auto_play {
                            if added > 0 {
                                let play_at = start_idx.saturating_sub(dropped);
                                if play_at < self.queue.len() {
                                    self.play_index(play_at);
                                } else {
                                    self.status_msg = "End of queue — no new radio tracks".to_string();
                                }
                            } else if self.repeat && !self.queue.is_empty() {
                                self.play_index(0);
                            } else {
                                self.status_msg = "End of queue — no new radio tracks".to_string();
                            }
                        } else if added > 0 && !self.play_loading && !self.repeat && !self.shuffle {
                            if let Some(cur) = self.current_index {
                                if let Some(next) = self.queue.get(cur + 1).cloned() {
                                    self.emit(Effect::PrefetchTrack(next));
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if auto_play {
                            if self.repeat && !self.queue.is_empty() {
                                self.play_index(0);
                            } else {
                                self.status_msg = format!("Radio error: {e}");
                            }
                        }
                    }
                }
            }
            BgEvent::LyricsLoaded { track_id, result } => {
                if self.lyrics_track_id.as_deref() == Some(&track_id) {
                    self.lyrics_loading = false;
                    self.lyrics_scroll = 0;
                    self.lyrics_sel_idx = None;
                    match result {
                        Ok(data) => {
                            self.lyrics_data = Some(data);
                            self.lyrics_error = None;
                        }
                        Err(e) => {
                            self.lyrics_error = Some(e);
                        }
                    }
                }
            }
        }
    }

    fn scroll_lyrics(&mut self, delta: isize) {
        match &self.lyrics_data {
            Some(LyricsData::Synced(items)) if !items.is_empty() => {
                let base = self
                    .lyrics_sel_idx
                    .or_else(|| crate::lyrics::active_lyric_index(items, self.state.position))
                    .unwrap_or(0);
                let next = if delta >= 0 {
                    (base + delta as usize).min(items.len() - 1)
                } else {
                    base.saturating_sub((-delta) as usize)
                };
                self.lyrics_sel_idx = Some(next);
            }
            Some(LyricsData::Plain(items)) if !items.is_empty() => {
                let next = if delta >= 0 {
                    (self.lyrics_scroll + delta as usize).min(items.len().saturating_sub(1))
                } else {
                    self.lyrics_scroll.saturating_sub((-delta) as usize)
                };
                self.lyrics_scroll = next;
            }
            _ => {}
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> bool {
        let any_modal = self.show_help
            || self.history_modal_open
            || self.add_picker_open
            || self.prompt_mode.is_some()
            || self.devices_modal_open;
        if any_modal {
            match mouse.kind {
                MouseEventKind::ScrollDown if self.show_help => {
                    self.help_scroll = self.help_scroll.saturating_add(2);
                }
                MouseEventKind::ScrollUp if self.show_help => {
                    self.help_scroll = self.help_scroll.saturating_sub(2);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if self.devices_modal_open {
                        self.devices_modal_open = false;
                    } else if self.show_help {
                        self.show_help = false;
                    }
                }
                _ => {}
            }
            return true;
        }
        match mouse.kind {
            MouseEventKind::ScrollDown => match self.view {
                View::Home => {
                    let max_idx = Self::home_nav_targets().len().saturating_sub(1);
                    self.home_nav_idx = (self.home_nav_idx + 1).min(max_idx);
                }
                View::Tracks => match self.search_tab {
                    SearchTab::Songs => {
                        self.selected = self.navigate_visible_row(self.selected, 1, self.tracks.len());
                    }
                    SearchTab::Artists if !self.artists.is_empty() => {
                        self.selected = (self.selected + 1).min(self.artists.len() - 1);
                    }
                    SearchTab::Albums if !self.albums.is_empty() => {
                        self.selected = (self.selected + 1).min(self.albums.len() - 1);
                    }
                    _ => {}
                },
                View::Queue => {
                    if !self.queue.is_empty() {
                        self.queue_idx =
                            self.navigate_visible_row(self.queue_idx, 1, self.queue.len());
                    }
                }
                View::Playlists => {
                    let playlists = self.store.playlists();
                    if !playlists.is_empty() {
                        if self.playlist_focus == PlaylistFocus::List {
                            self.playlist_idx = (self.playlist_idx + 1).min(playlists.len() - 1);
                            self.playlist_track_idx = 0;
                        } else if let Some(pl) = self.current_playlist() {
                            if !pl.tracks.is_empty() {
                                self.playlist_track_idx = self.navigate_visible_row(
                                    self.playlist_track_idx,
                                    1,
                                    pl.tracks.len(),
                                );
                            }
                        }
                    }
                }
                View::Lyrics => self.scroll_lyrics(1),
            },
            MouseEventKind::ScrollUp => match self.view {
                View::Home => {
                    self.home_nav_idx = self.home_nav_idx.saturating_sub(1);
                }
                View::Tracks => match self.search_tab {
                    SearchTab::Songs => {
                        self.selected = self.navigate_visible_row(self.selected, -1, self.tracks.len());
                    }
                    SearchTab::Artists | SearchTab::Albums => {
                        self.selected = self.selected.saturating_sub(1);
                    }
                },
                View::Queue => {
                    self.queue_idx = self.navigate_visible_row(self.queue_idx, -1, self.queue.len());
                }
                View::Playlists => {
                    if self.playlist_focus == PlaylistFocus::List {
                        self.playlist_idx = self.playlist_idx.saturating_sub(1);
                        self.playlist_track_idx = 0;
                    } else {
                        let len = self.current_playlist().map(|p| p.tracks.len()).unwrap_or(0);
                        self.playlist_track_idx =
                            self.navigate_visible_row(self.playlist_track_idx, -1, len);
                    }
                }
                View::Lyrics => self.scroll_lyrics(-1),
            },
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(b) = self.logo_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.set_view(View::Home);
                        self.input_mode = false;
                        return true;
                    }
                }
                if let Some(b) = self.online_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.toggle_offline();
                        return true;
                    }
                }
                if let Some(b) = self.quality_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.cycle_quality();
                        return true;
                    }
                }
                if let Some(b) = self.device_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.open_devices_modal();
                        return true;
                    }
                }
                if let Some(b) = self.filter_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.filter_mode = true;
                        self.input_mode = false;
                        return true;
                    }
                }
                for (b, tab) in self.search_tab_bounds.clone() {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.search_tab = tab;
                        self.selected = 0;
                        self.scroll = 0;
                        self.list_filter.clear();
                        self.filter_mode = false;
                        return true;
                    }
                }
                for (b, col) in self.col_header_bounds.clone() {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.toggle_sort(col);
                        return true;
                    }
                }
                for (b, target) in self.sidebar_item_bounds.clone() {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        if let Some(rest) = target.strip_prefix("mix:") {
                            if let Ok(idx) = rest.parse::<usize>() {
                                if let Some((_lbl, q)) = crate::model::QUICK_MIXES.get(idx) {
                                    self.query = (*q).to_string();
                                    self.start_search(q);
                                }
                            }
                        } else {
                            self.open_sidebar_target(&target);
                        }
                        return true;
                    }
                }
                if let Some(b) = self.vol_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.toggle_mute();
                        return true;
                    }
                }
                if let Some(b) = self.viz_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.toggle_mute();
                        return true;
                    }
                }
                if let Some(b) = self.np_title_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.set_view(View::Queue);
                        if let Some(i) = self.current_index { self.queue_idx = i; }
                        return true;
                    }
                }
                if let Some(b) = self.prev_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.play_prev();
                        return true;
                    }
                }
                if let Some(pbb) = self.play_btn_bounds {
                    if mouse.row == pbb.y
                        && mouse.column >= pbb.x
                        && mouse.column < pbb.x.saturating_add(pbb.width)
                    {
                        self.toggle_play_pause();
                        return true;
                    }
                }
                if let Some(b) = self.next_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.play_next();
                        return true;
                    }
                }
                if let Some(b) = self.repeat_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.cycle_repeat();
                        return true;
                    }
                }
                if let Some(b) = self.shuffle_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.shuffle = !self.shuffle;
                        self.status_msg = format!("Shuffle: {}", if self.shuffle { "On" } else { "Off" });
                        self.save_settings();
                        return true;
                    }
                }
                if let Some(pb) = self.progress_bounds {
                    if mouse.row == pb.y
                        && mouse.column >= pb.x
                        && mouse.column < pb.x.saturating_add(pb.width)
                        && self.effective_duration() > 0.0
                    {
                        let dur = self.effective_duration();
                        let ratio = (mouse.column - pb.x) as f64 / (pb.width.max(1) as f64);
                        let target = (ratio * dur).clamp(0.0, dur);
                        self.seek_absolute(target);
                        return true;
                    }
                }
                if self.view == View::Lyrics {
                    for (b, idx) in self.lyrics_line_bounds.clone() {
                        if mouse.row == b.y
                            && mouse.column >= b.x
                            && mouse.column < b.x.saturating_add(b.width)
                        {
                            let target_time = match &self.lyrics_data {
                                Some(LyricsData::Synced(items)) => items.get(idx).map(|i| i.time_s),
                                _ => None,
                            };
                            if let Some(t) = target_time {
                                self.lyrics_sel_idx = None;
                                self.seek_absolute(t);
                            }
                            return true;
                        }
                    }
                }
                if let Some(tb) = self.table_rows_bounds {
                    if mouse.column >= tb.x
                        && mouse.column < tb.x.saturating_add(tb.width)
                        && mouse.row >= tb.y
                        && mouse.row < tb.y.saturating_add(tb.height)
                    {
                        let row_off = (mouse.row - tb.y) as usize;
                        match self.view {
                            View::Tracks => {
                                if self.search_tab == SearchTab::Songs {
                                    if let Some(&actual_idx) = self.visible_row_indices.get(self.table_scroll + row_off) {
                                        if self.selected == actual_idx {
                                            self.play_from_tracks(actual_idx);
                                        } else {
                                            self.selected = actual_idx;
                                        }
                                    }
                                    return true;
                                } else {
                                    let idx = self.scroll + row_off;
                                    let len = if self.search_tab == SearchTab::Artists {
                                        self.artists.len()
                                    } else {
                                        self.albums.len()
                                    };
                                    if idx < len {
                                        if self.selected == idx {
                                            if self.search_tab == SearchTab::Artists {
                                                if let Some(artist) = self.artists.get(idx).cloned() {
                                                    self.searching = true;
                                                    self.status_msg = format!("Loading artist: {}...", artist.name);
                                                    self.emit(Effect::BrowseCollection {
                                                        name: artist.name,
                                                        browse_id: artist.browse_id,
                                                    });
                                                }
                                            } else if let Some(album) = self.albums.get(idx).cloned() {
                                                self.searching = true;
                                                self.status_msg = format!("Loading album: {}...", album.name);
                                                self.emit(Effect::BrowseCollection {
                                                    name: album.name,
                                                    browse_id: album.browse_id,
                                                });
                                            }
                                        } else {
                                            self.selected = idx;
                                        }
                                    }
                                    return true;
                                }
                            }
                            View::Queue => {
                                if let Some(&actual_idx) = self.visible_row_indices.get(self.table_scroll + row_off) {
                                    if self.queue_idx == actual_idx {
                                        self.play_index(actual_idx);
                                    } else {
                                        self.queue_idx = actual_idx;
                                    }
                                }
                                return true;
                            }
                            View::Playlists => {
                                self.playlist_focus = PlaylistFocus::Tracks;
                                if let Some(&actual_idx) = self.visible_row_indices.get(self.table_scroll + row_off) {
                                    if let Some(pl) = self.current_playlist() {
                                        if actual_idx < pl.tracks.len() {
                                            if self.playlist_track_idx == actual_idx {
                                                self.activate_playlist(&pl, actual_idx);
                                            } else {
                                                self.playlist_track_idx = actual_idx;
                                            }
                                        }
                                    }
                                }
                                return true;
                            }
                            _ => {}
                        }
                    }
                }
                if self.view == View::Playlists {
                    if let Some(pb) = self.playlist_list_bounds {
                        if pb.height >= 4
                            && mouse.column > pb.x
                            && mouse.column < pb.x.saturating_add(pb.width).saturating_sub(1)
                            && mouse.row >= pb.y + 3
                            && mouse.row < pb.y.saturating_add(pb.height).saturating_sub(1)
                        {
                            self.playlist_focus = PlaylistFocus::List;
                            let idx = self.playlist_list_scroll + (mouse.row - (pb.y + 3)) as usize;
                            let pls = self.store.playlists();
                            if idx < pls.len() {
                                if self.playlist_idx == idx {
                                    let pl = pls[idx].clone();
                                    self.activate_playlist(&pl, 0);
                                } else {
                                    self.playlist_idx = idx;
                                    self.playlist_track_idx = 0;
                                }
                            }
                            return true;
                        }
                    }
                }
            }
            _ => {}
        }
        true
    }

    fn jump_to_filter_match(&mut self, forward_from_next: bool) {
        let q = self.list_filter.trim().to_lowercase();
        if q.is_empty() {
            return;
        }
        let matches = |t: &Track| {
            t.title.to_lowercase().contains(&q) || t.artist.to_lowercase().contains(&q)
        };
        match self.view {
            View::Tracks if !self.tracks.is_empty() => {
                let start = if forward_from_next { self.selected + 1 } else { 0 };
                let n = self.tracks.len();
                for off in 0..n {
                    let idx = (start + off) % n;
                    if matches(&self.tracks[idx]) {
                        self.selected = idx;
                        return;
                    }
                }
            }
            View::Queue if !self.queue.is_empty() => {
                let start = if forward_from_next { self.queue_idx + 1 } else { 0 };
                let n = self.queue.len();
                for off in 0..n {
                    let idx = (start + off) % n;
                    if matches(&self.queue[idx]) {
                        self.queue_idx = idx;
                        return;
                    }
                }
            }
            View::Playlists => {
                if let Some(pl) = self.current_playlist() {
                    if !pl.tracks.is_empty() {
                        let start = if forward_from_next { self.playlist_track_idx + 1 } else { 0 };
                        let n = pl.tracks.len();
                        for off in 0..n {
                            let idx = (start + off) % n;
                            if matches(&pl.tracks[idx]) {
                                self.playlist_focus = PlaylistFocus::Tracks;
                                self.playlist_track_idx = idx;
                                return;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Handle a terminal key event. Returns `false` if the user requested exit.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if matches!(key.kind, KeyEventKind::Release) {
            return true;
        }

        if self.filter_mode {
            match key.code {
                KeyCode::Esc => {
                    self.filter_mode = false;
                    self.list_filter.clear();
                    self.status_msg = "Filter cleared".to_string();
                }
                KeyCode::Enter => {
                    self.filter_mode = false;
                    self.jump_to_filter_match(false);
                }
                KeyCode::Backspace => {
                    self.list_filter.pop();
                    self.status_msg = format!("Filter: {}", self.list_filter);
                    self.jump_to_filter_match(false);
                }
                KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.jump_to_filter_match(true);
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) && !c.is_control() => {
                    self.list_filter.push(c);
                    self.status_msg = format!("Filter: {}", self.list_filter);
                    self.jump_to_filter_match(false);
                }
                _ => {}
            }
            return true;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            return false;
        }

        if self.input_mode {
            match key.code {
                KeyCode::Enter => {
                    let q = self.query.clone();
                    self.start_search(&q);
                }
                KeyCode::Esc => {
                    self.input_mode = false;
                    self.search_hist_idx = -1;
                }
                KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.input_mode = false;
                    self.search_hist_idx = -1;
                    self.history_filter = self.query.clone();
                    self.history_idx = 0;
                    self.history_modal_open = true;
                }
                KeyCode::Up => {
                    if self.search_hist_idx < 0 {
                        self.search_draft = self.query.clone();
                    }
                    let matches = self.store.filter_search_history(&self.search_draft);
                    if !matches.is_empty() {
                        let next = (self.search_hist_idx + 1).min((matches.len() - 1) as isize);
                        self.search_hist_idx = next;
                        self.query = matches[next as usize].clone();
                    }
                }
                KeyCode::Down => {
                    if self.search_hist_idx > 0 {
                        let matches = self.store.filter_search_history(&self.search_draft);
                        self.search_hist_idx -= 1;
                        if let Some(q) = matches.get(self.search_hist_idx as usize) {
                            self.query = q.clone();
                        }
                    } else if self.search_hist_idx == 0 {
                        self.search_hist_idx = -1;
                        self.query = self.search_draft.clone();
                    }
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.query.clear();
                    self.search_hist_idx = -1;
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    self.search_hist_idx = -1;
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) && !c.is_control() => {
                    self.query.push(c);
                    self.search_hist_idx = -1;
                }
                _ => {}
            }
            return true;
        }

        if self.history_modal_open {
            let matches = self.store.filter_search_history(&self.history_filter);
            match key.code {
                KeyCode::Esc => {
                    self.history_modal_open = false;
                }
                KeyCode::Enter => {
                    let chosen = matches
                        .get(self.history_idx)
                        .cloned()
                        .unwrap_or_else(|| self.history_filter.trim().to_string());
                    self.history_modal_open = false;
                    if !chosen.is_empty() {
                        self.query = chosen.clone();
                        self.start_search(&chosen);
                    }
                }
                KeyCode::Down => {
                    if !matches.is_empty() {
                        self.history_idx = (self.history_idx + 1).min(matches.len() - 1);
                    }
                }
                KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if !matches.is_empty() {
                        self.history_idx = (self.history_idx + 1).min(matches.len() - 1);
                    }
                }
                KeyCode::Up => {
                    self.history_idx = self.history_idx.saturating_sub(1);
                }
                KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.history_idx = self.history_idx.saturating_sub(1);
                }
                KeyCode::Delete => {
                    self.delete_selected_search_history(&matches);
                }
                KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.delete_selected_search_history(&matches);
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.history_filter.clear();
                    self.history_idx = 0;
                }
                KeyCode::Backspace => {
                    self.history_filter.pop();
                    self.history_idx = 0;
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) && !c.is_control() => {
                    self.history_filter.push(c);
                    self.history_idx = 0;
                }
                _ => {}
            }
            return true;
        }

        if self.prompt_mode.is_some() {
            match key.code {
                KeyCode::Enter => self.submit_prompt(),
                KeyCode::Esc => {
                    self.prompt_mode = None;
                    self.prompt_text.clear();
                    self.add_target = None;
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.prompt_text.clear();
                }
                KeyCode::Backspace => {
                    self.prompt_text.pop();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) && !c.is_control() => {
                    self.prompt_text.push(c);
                }
                _ => {}
            }
            return true;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('d') | KeyCode::Char('D'))
        {
            return false;
        }

        if self.show_help {
            match key.code {
                KeyCode::Char('?') | KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char(' ') => {
                    self.show_help = false;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.help_scroll += 1;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.help_scroll = self.help_scroll.saturating_sub(1);
                }
                _ => {}
            }
            return true;
        }

        if self.add_picker_open {
            let playlists = self.store.playlists();
            let total = playlists.len() + 1;
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('a') => {
                    self.add_picker_open = false;
                    self.add_target = None;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.add_picker_idx = (self.add_picker_idx + 1).min(total - 1);
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.add_picker_idx = self.add_picker_idx.saturating_sub(1);
                }
                KeyCode::Enter => {
                    self.add_picker_open = false;
                    if let Some(target) = self.add_target.take() {
                        if self.add_picker_idx < playlists.len() {
                            let pl = &playlists[self.add_picker_idx];
                            let added = self.store.add_to_playlist(&pl.name, target.clone());
                            self.status_msg = if added {
                                format!("Added to {}: {}", pl.name, target.title)
                            } else {
                                format!("Already in {}: {}", pl.name, target.title)
                            };
                        } else {
                            self.add_target = Some(target);
                            self.prompt_mode = Some(PromptMode::AddNewPlaylist);
                            self.prompt_text.clear();
                        }
                    }
                }
                _ => {}
            }
            return true;
        }

        if self.devices_modal_open {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => self.devices_modal_open = false,
                KeyCode::Up | KeyCode::Char('k') => {
                    self.device_idx = self.device_idx.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if !self.devices.is_empty() {
                        self.device_idx = (self.device_idx + 1).min(self.devices.len() - 1);
                    }
                }
                KeyCode::Enter => {
                    if let Some(dev) = self.devices.get(self.device_idx).cloned() {
                        self.status_msg = format!("Switched audio → {}", dev.label);
                        self.emit(Effect::SelectDevice(dev.name));
                    }
                    self.devices_modal_open = false;
                }
                _ => {}
            }
            return true;
        }

        if matches!(key.code, KeyCode::Char('q')) {
            return false;
        }
        if matches!(key.code, KeyCode::Char('?')) {
            self.help_scroll = 0;
            self.show_help = true;
            return true;
        }
        if matches!(key.code, KeyCode::Char('R'))
            || (matches!(key.code, KeyCode::Char('r'))
                && key.modifiers.contains(KeyModifiers::CONTROL))
        {
            self.history_filter.clear();
            self.history_idx = 0;
            self.history_modal_open = true;
            return true;
        }

        if self.volume_mode {
            match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('v') => {
                    self.volume_mode = false;
                }
                KeyCode::Left
                | KeyCode::Char('h')
                | KeyCode::Char('-')
                | KeyCode::Char('_')
                | KeyCode::Down
                | KeyCode::Char('j') => self.adjust_volume(-5),
                KeyCode::Right
                | KeyCode::Char('l')
                | KeyCode::Char('+')
                | KeyCode::Char('=')
                | KeyCode::Up
                | KeyCode::Char('k') => self.adjust_volume(5),
                KeyCode::Char(c) if c.is_ascii_digit() => {
                    let digit = c.to_digit(10).unwrap_or(0) as i32;
                    self.set_volume(digit * 10);
                }
                KeyCode::Char('f') | KeyCode::Char('F') => self.set_volume(100),
                KeyCode::Char('m') => self.toggle_mute(),
                KeyCode::Char(' ') => self.toggle_play_pause(),
                _ => {}
            }
            return true;
        }

        match key.code {
            KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.input_mode = true;
                self.search_hist_idx = -1;
                self.search_draft = self.query.clone();
            }
            KeyCode::Char('/') => {
                self.filter_mode = true;
                self.input_mode = false;
            }
            KeyCode::Char('r')
                if self.view == View::Playlists && self.playlist_focus == PlaylistFocus::List =>
            {
                if let Some(pl) = self.current_playlist() {
                    self.prompt_text = pl.name.clone();
                    self.prompt_mode = Some(PromptMode::RenamePlaylist(pl.name));
                }
            }
            KeyCode::Char('e')
                if self.view == View::Playlists && self.playlist_focus == PlaylistFocus::List =>
            {
                if let Some(pl) = self.current_playlist() {
                    self.prompt_text = pl.name.clone();
                    self.prompt_mode = Some(PromptMode::RenamePlaylist(pl.name));
                }
            }
            KeyCode::Char('s') => {
                self.shuffle = !self.shuffle;
                self.status_msg = format!("Shuffle: {}", if self.shuffle { "On" } else { "Off" });
                self.save_settings();
            }
            KeyCode::Char('r') => self.cycle_repeat(),
            KeyCode::Char('D') => self.open_devices_modal(),
            KeyCode::Char('z') => self.cycle_sleep_timer(),
            KeyCode::Char('v') => self.volume_mode = true,
            KeyCode::Char('m') => self.toggle_mute(),
            KeyCode::Char('h') | KeyCode::Char('H') => {
                self.set_view(View::Home);
                self.selected = 1;
                self.scroll = 0;
            }
            KeyCode::Char('P') => {
                self.set_view(View::Playlists);
                self.playlist_focus = PlaylistFocus::List;
            }
            KeyCode::Char('Q') => {
                self.set_view(View::Queue);
                if !self.queue.is_empty() {
                    self.queue_idx = self.queue_idx.min(self.queue.len() - 1);
                } else {
                    self.queue_idx = 0;
                }
            }
            KeyCode::Char('t') => {
                if !self.tracks.is_empty() {
                    self.set_view(View::Tracks);
                    self.selected = self.selected.min(self.tracks.len() - 1);
                    self.scroll = 0;
                }
            }
            KeyCode::Char('L') => {
                if self.view == View::Lyrics {
                    self.set_view(View::Home);
                } else {
                    self.set_view(View::Lyrics);
                    if let Some(track) = self.current_track.clone() {
                        self.request_lyrics(&track);
                    }
                }
            }
            KeyCode::Char('A') => {
                self.radio = !self.radio;
                self.save_settings();
                self.status_msg = format!("Auto-Radio: {}", if self.radio { "ON" } else { "OFF" });
            }
            KeyCode::Char('N') => {
                self.normalize = !self.normalize;
                self.save_settings();
                self.emit(Effect::SetNormalize(self.normalize));
                self.status_msg = format!(
                    "Loudness normalization: {}",
                    if self.normalize { "ON" } else { "OFF" }
                );
            }
            KeyCode::Tab => {
                if self.view == View::Playlists {
                    if !self.store.playlists().is_empty() {
                        self.playlist_focus = match self.playlist_focus {
                            PlaylistFocus::List => PlaylistFocus::Tracks,
                            PlaylistFocus::Tracks => PlaylistFocus::List,
                        };
                    }
                } else if self.view == View::Tracks && !self.queue.is_empty() {
                    self.set_view(View::Queue);
                    self.queue_idx = self.queue_idx.min(self.queue.len() - 1);
                } else if !self.tracks.is_empty() {
                    self.set_view(View::Tracks);
                    self.selected = self.selected.min(self.tracks.len() - 1);
                    self.scroll = 0;
                } else if !self.queue.is_empty() {
                    self.set_view(View::Queue);
                    self.queue_idx = self.queue_idx.min(self.queue.len() - 1);
                } else {
                    self.set_view(View::Playlists);
                    self.playlist_focus = PlaylistFocus::List;
                }
            }
            KeyCode::Char('e') => {
                if let Some(target) = self.selected_context_track() {
                    self.enqueue_track(target, false);
                } else {
                    self.status_msg = "Select a track first to add to the queue".to_string();
                }
            }
            KeyCode::Char('E') => {
                if let Some(target) = self.selected_context_track() {
                    self.enqueue_track(target, true);
                } else {
                    self.status_msg = "Select a track first to play next".to_string();
                }
            }
            KeyCode::Char('c') if self.view == View::Playlists => {
                self.prompt_mode = Some(PromptMode::CreatePlaylist);
                self.prompt_text.clear();
            }
            KeyCode::Char('C') if self.view == View::Queue => {
                self.clear_upcoming_queue();
            }
            KeyCode::Char('S') => {
                if !self.queue.is_empty() || !self.tracks.is_empty() {
                    self.prompt_mode = Some(PromptMode::SaveQueue);
                    self.prompt_text.clear();
                } else {
                    self.status_msg = "No active tracks in queue to save".to_string();
                }
            }
            KeyCode::Char('a') => {
                if let Some(target) = self.selected_context_track() {
                    self.add_target = Some(target);
                    self.add_picker_idx = 0;
                    self.add_picker_open = true;
                } else {
                    self.status_msg =
                        "Select or play a track first to add to a playlist".to_string();
                }
            }
            KeyCode::Char('d') | KeyCode::Delete if self.view == View::Queue => {
                self.remove_queue_item();
            }
            KeyCode::Char('d') if self.view == View::Playlists => {
                if let Some(pl) = self.current_playlist() {
                    if self.playlist_focus == PlaylistFocus::Tracks
                        && self.playlist_track_idx < pl.tracks.len()
                    {
                        let removed_t = &pl.tracks[self.playlist_track_idx];
                        let removed =
                            self.store.remove_from_playlist(&pl.name, &removed_t.id);
                        if removed {
                            let remaining_len = pl.tracks.len().saturating_sub(1);
                            self.playlist_track_idx = if remaining_len == 0 {
                                0
                            } else {
                                self.playlist_track_idx.min(remaining_len - 1)
                            };
                            self.status_msg =
                                format!("Removed from {}: {}", pl.name, removed_t.title);
                        }
                    } else if self.playlist_focus == PlaylistFocus::List {
                        let name = pl.name;
                        if self.store.delete_playlist(&name) {
                            if self.active_playlist_name.as_deref() == Some(&name) {
                                self.active_playlist_name = None;
                            }
                            let count = self.store.playlists().len();
                            self.playlist_idx = if count == 0 {
                                0
                            } else {
                                self.playlist_idx.min(count - 1)
                            };
                            self.playlist_track_idx = 0;
                            self.status_msg = format!("Deleted playlist: {name}");
                        }
                    }
                }
            }
            KeyCode::Esc
                if self.view == View::Playlists && self.playlist_focus == PlaylistFocus::Tracks =>
            {
                self.playlist_focus = PlaylistFocus::List;
            }
            KeyCode::Char('b') => {
                if let Some(target) = self.selected_context_track() {
                    let saved = self.store.toggle_saved(target.clone());
                    self.status_msg = format!(
                        "{}: {}",
                        if saved { "Saved" } else { "Removed" },
                        target.title
                    );
                }
            }
            KeyCode::Down
                if self.view == View::Queue && key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.move_queue_item(1);
            }
            KeyCode::Up
                if self.view == View::Queue && key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.move_queue_item(-1);
            }
            KeyCode::Char('J') | KeyCode::Char(']') if self.view == View::Queue => {
                self.move_queue_item(1);
            }
            KeyCode::Char('K') | KeyCode::Char('[') if self.view == View::Queue => {
                self.move_queue_item(-1);
            }
            KeyCode::Down
                if self.view == View::Playlists
                    && self.playlist_focus == PlaylistFocus::Tracks
                    && key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.move_playlist_track(1);
            }
            KeyCode::Up
                if self.view == View::Playlists
                    && self.playlist_focus == PlaylistFocus::Tracks
                    && key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.move_playlist_track(-1);
            }
            KeyCode::Char('J') | KeyCode::Char(']')
                if self.view == View::Playlists && self.playlist_focus == PlaylistFocus::Tracks =>
            {
                self.move_playlist_track(1);
            }
            KeyCode::Char('K') | KeyCode::Char('[')
                if self.view == View::Playlists && self.playlist_focus == PlaylistFocus::Tracks =>
            {
                self.move_playlist_track(-1);
            }
            KeyCode::Down | KeyCode::Char('j') => match self.view {
                View::Home => {
                    let max_idx = Self::home_nav_targets().len().saturating_sub(1);
                    self.home_nav_idx = (self.home_nav_idx + 1).min(max_idx);
                }
                View::Playlists => {
                    let playlists = self.store.playlists();
                    if self.playlist_focus == PlaylistFocus::List && !playlists.is_empty() {
                        self.playlist_idx = (self.playlist_idx + 1).min(playlists.len() - 1);
                        self.playlist_track_idx = 0;
                    } else if self.playlist_focus == PlaylistFocus::Tracks {
                        if let Some(pl) = self.current_playlist() {
                            if !pl.tracks.is_empty() {
                                self.playlist_track_idx = self.navigate_visible_row(
                                    self.playlist_track_idx,
                                    1,
                                    pl.tracks.len(),
                                );
                            }
                        }
                    }
                }
                View::Tracks => match self.search_tab {
                    SearchTab::Songs => {
                        self.selected =
                            self.navigate_visible_row(self.selected, 1, self.tracks.len());
                    }
                    SearchTab::Artists if !self.artists.is_empty() => {
                        self.selected = (self.selected + 1).min(self.artists.len() - 1);
                    }
                    SearchTab::Albums if !self.albums.is_empty() => {
                        self.selected = (self.selected + 1).min(self.albums.len() - 1);
                    }
                    _ => {}
                },
                View::Queue => {
                    if !self.queue.is_empty() {
                        self.queue_idx =
                            self.navigate_visible_row(self.queue_idx, 1, self.queue.len());
                    }
                }
                View::Lyrics => self.scroll_lyrics(1),
            },
            KeyCode::Up | KeyCode::Char('k') => match self.view {
                View::Home => {
                    self.home_nav_idx = self.home_nav_idx.saturating_sub(1);
                }
                View::Playlists => {
                    let playlists = self.store.playlists();
                    if self.playlist_focus == PlaylistFocus::List && !playlists.is_empty() {
                        self.playlist_idx = self
                            .playlist_idx
                            .min(playlists.len() - 1)
                            .saturating_sub(1);
                        self.playlist_track_idx = 0;
                    } else if self.playlist_focus == PlaylistFocus::Tracks {
                        if let Some(pl) = self.current_playlist() {
                            if !pl.tracks.is_empty() {
                                self.playlist_track_idx = self.navigate_visible_row(
                                    self.playlist_track_idx,
                                    -1,
                                    pl.tracks.len(),
                                );
                            }
                        }
                    }
                }
                View::Tracks => match self.search_tab {
                    SearchTab::Songs => {
                        self.selected =
                            self.navigate_visible_row(self.selected, -1, self.tracks.len());
                    }
                    SearchTab::Artists | SearchTab::Albums => {
                        self.selected = self.selected.saturating_sub(1);
                    }
                },
                View::Queue => {
                    if !self.queue.is_empty() {
                        self.queue_idx =
                            self.navigate_visible_row(self.queue_idx, -1, self.queue.len());
                    }
                }
                View::Lyrics => self.scroll_lyrics(-1),
            },
            KeyCode::Char(c @ '1'..='5') if self.view == View::Home => {
                let idx = (c as u8 - b'1') as usize;
                if let Some((_lbl, q)) = crate::model::QUICK_MIXES.get(idx) {
                    self.query = (*q).to_string();
                    self.start_search(q);
                }
            }
            KeyCode::Char('1') if self.view == View::Tracks => {
                self.search_tab = SearchTab::Songs;
                self.selected = 0;
                self.scroll = 0;
                self.list_filter.clear();
                self.filter_mode = false;
            }
            KeyCode::Char('2') if self.view == View::Tracks => {
                self.search_tab = SearchTab::Artists;
                self.selected = 0;
                self.scroll = 0;
                self.list_filter.clear();
                self.filter_mode = false;
            }
            KeyCode::Char('3') if self.view == View::Tracks => {
                self.search_tab = SearchTab::Albums;
                self.selected = 0;
                self.scroll = 0;
                self.list_filter.clear();
                self.filter_mode = false;
            }
            KeyCode::Enter => match self.view {
                View::Home => {
                    let targets = Self::home_nav_targets();
                    let idx = self.home_nav_idx.min(targets.len() - 1);
                    let target = targets[idx];
                    if target != "home" {
                        self.open_sidebar_target(target);
                    }
                }
                View::Playlists => {
                    if let Some(pl) = self.current_playlist() {
                        let idx = if self.playlist_focus == PlaylistFocus::Tracks {
                            self.playlist_track_idx
                        } else {
                            0
                        };
                        self.activate_playlist(&pl, idx);
                        if !pl.tracks.is_empty() {
                            self.playlist_focus = PlaylistFocus::Tracks;
                        }
                    }
                }
                View::Tracks => match self.search_tab {
                    SearchTab::Songs => {
                        if !self.tracks.is_empty() {
                            let sel = self.selected.min(self.tracks.len() - 1);
                            self.play_from_tracks(sel);
                        }
                    }
                    SearchTab::Artists => {
                        if let Some(artist) = self.artists.get(self.selected).cloned() {
                            self.searching = true;
                            self.status_msg = format!("Loading artist: {}...", artist.name);
                            self.emit(Effect::BrowseCollection {
                                name: artist.name,
                                browse_id: artist.browse_id,
                            });
                        }
                    }
                    SearchTab::Albums => {
                        if let Some(album) = self.albums.get(self.selected).cloned() {
                            self.searching = true;
                            self.status_msg = format!("Loading album: {}...", album.name);
                            self.emit(Effect::BrowseCollection {
                                name: album.name,
                                browse_id: album.browse_id,
                            });
                        }
                    }
                },
                View::Queue => {
                    if !self.queue.is_empty() {
                        let sel = self.queue_idx.min(self.queue.len() - 1);
                        self.play_index(sel);
                    }
                }
                View::Lyrics => {
                    let target_time = match &self.lyrics_data {
                        Some(LyricsData::Synced(items)) => {
                            self.lyrics_sel_idx.and_then(|i| items.get(i).map(|l| l.time_s))
                        }
                        _ => None,
                    };
                    if let Some(t) = target_time {
                        self.lyrics_sel_idx = None;
                        self.seek_absolute(t);
                    }
                }
            },
            KeyCode::Char(' ') => self.toggle_play_pause(),
            KeyCode::Char('n') => self.play_next(),
            KeyCode::Char('p') => self.play_prev(),
            KeyCode::Char('0') => self.replay_current(),
            KeyCode::Right => self.seek_relative(5),
            KeyCode::Left => self.seek_relative(-5),
            KeyCode::Char('+') | KeyCode::Char('=') => self.adjust_volume(5),
            KeyCode::Char('-') | KeyCode::Char('_') => self.adjust_volume(-5),
            _ => {}
        }
        true
    }

    fn delete_selected_search_history(&mut self, matches: &[String]) {
        if let Some(removed) = matches.get(self.history_idx) {
            self.store.remove_search_history(removed);
            let remaining = self.store.filter_search_history(&self.history_filter);
            self.history_idx = if remaining.is_empty() {
                0
            } else {
                self.history_idx.min(remaining.len() - 1)
            };
            self.status_msg = format!("Removed query: {removed}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::MouseEvent;
    use tempfile::TempDir;

    fn make_app() -> (TempDir, App, mpsc::UnboundedReceiver<Effect>) {
        let dir = TempDir::new().unwrap();
        let store = LibraryStore::new(Some(dir.path().to_path_buf()));
        let (tx, rx) = mpsc::unbounded_channel();
        let app = App::new(store, tx);
        (dir, app, rx)
    }

    fn make_track(id: &str) -> Track {
        Track::new(id, format!("Title {id}"), "Artist", format!("https://youtu.be/{id}"), Some(180))
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        }
    }

    #[test]
    fn trim_queue_noop_within_limit() {
        let (_dir, mut app, _rx) = make_app();
        app.queue = (0..MAX_QUEUE_LEN).map(|i| make_track(&i.to_string())).collect();
        app.current_index = Some(10);
        app.queue_idx = 20;
        app.pending_next_idx = Some(15);

        let dropped = app.trim_queue();
        assert_eq!(dropped, 0);
        assert_eq!(app.queue.len(), MAX_QUEUE_LEN);
        assert_eq!(app.current_index, Some(10));
        assert_eq!(app.queue_idx, 20);
        assert_eq!(app.pending_next_idx, Some(15));
    }

    #[test]
    fn trim_queue_overflow_lte_current_drains_front_and_shifts() {
        let (_dir, mut app, _rx) = make_app();
        app.queue = (0..(MAX_QUEUE_LEN + 5))
            .map(|i| make_track(&i.to_string()))
            .collect();
        app.current_index = Some(10);
        app.queue_idx = 20;
        app.pending_next_idx = Some(3);

        let dropped = app.trim_queue();
        assert_eq!(dropped, 5);
        assert_eq!(app.queue.len(), MAX_QUEUE_LEN);
        assert_eq!(app.queue[0].id, "5");
        assert_eq!(app.current_index, Some(5));
        assert_eq!(app.queue_idx, 15);
        assert_eq!(app.pending_next_idx, None);
    }

    #[test]
    fn trim_queue_overflow_gt_current_drains_front_and_truncates_tail() {
        let (_dir, mut app, _rx) = make_app();
        app.queue = (0..(MAX_QUEUE_LEN + 10))
            .map(|i| make_track(&i.to_string()))
            .collect();
        app.current_index = Some(4);
        app.queue_idx = MAX_QUEUE_LEN + 8;
        app.pending_next_idx = Some(MAX_QUEUE_LEN + 7);

        let dropped = app.trim_queue();
        assert_eq!(dropped, 4);
        assert_eq!(app.queue.len(), MAX_QUEUE_LEN);
        assert_eq!(app.queue[0].id, "4");
        assert_eq!(app.current_index, Some(0));
        assert_eq!(app.queue_idx, MAX_QUEUE_LEN - 1);
        assert_eq!(app.pending_next_idx, None);
    }

    #[test]
    fn trim_queue_current_none_drains_front() {
        let (_dir, mut app, _rx) = make_app();
        app.queue = (0..(MAX_QUEUE_LEN + 3))
            .map(|i| make_track(&i.to_string()))
            .collect();
        app.current_index = None;
        app.queue_idx = 5;
        app.pending_next_idx = Some(2);

        let dropped = app.trim_queue();
        assert_eq!(dropped, 3);
        assert_eq!(app.queue.len(), MAX_QUEUE_LEN);
        assert_eq!(app.queue[0].id, "3");
        assert_eq!(app.current_index, None);
        assert_eq!(app.queue_idx, 2);
        assert_eq!(app.pending_next_idx, None);
    }

    #[test]
    fn play_from_home_and_enqueue_preserve_new_track_when_full_at_zero() {
        let (_dir, mut app, _rx) = make_app();
        app.queue = (0..MAX_QUEUE_LEN).map(|i| make_track(&i.to_string())).collect();
        app.current_index = Some(0);

        let new_home = make_track("home-new");
        app.play_from_home(new_home.clone());
        assert_eq!(app.queue.len(), MAX_QUEUE_LEN);
        assert_eq!(app.queue[0].id, "0");
        assert_eq!(app.current_track.as_ref().map(|t| t.id.as_str()), Some("home-new"));
        let idx = app.current_index.unwrap();
        assert_eq!(app.queue[idx].id, "home-new");

        app.current_index = Some(0);
        let new_enq = make_track("enq-new");
        app.enqueue_track(new_enq.clone(), false);
        assert_eq!(app.queue.len(), MAX_QUEUE_LEN);
        assert_eq!(app.queue[0].id, "0");
        assert!(app.queue.iter().any(|t| t.id == "enq-new"));
        assert!(app.status_msg.contains("Queued: Title enq-new"));
    }

    #[test]
    fn modal_mouse_swallow_and_scrolled_playlist_click() {
        let (_dir, mut app, _rx) = make_app();
        app.view = View::Tracks;
        app.tracks = vec![make_track("1"), make_track("2")];
        app.selected = 0;
        app.table_rows_bounds = Some(Rect::new(0, 0, 40, 10));
        app.visible_row_indices = vec![0, 1];

        // show_help scrolls and closes on left-click without touching underlying table
        app.show_help = true;
        app.help_scroll = 0;
        app.handle_mouse(mouse(MouseEventKind::ScrollDown, 5, 1));
        assert_eq!(app.help_scroll, 2);
        app.handle_mouse(mouse(MouseEventKind::ScrollUp, 5, 1));
        assert_eq!(app.help_scroll, 0);
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 5, 1));
        assert!(!app.show_help);
        assert_eq!(app.selected, 0);

        // devices_modal_open closes on left-click
        app.devices_modal_open = true;
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 5, 1));
        assert!(!app.devices_modal_open);
        assert_eq!(app.selected, 0);

        // Other modals swallow click & scroll without changing state
        app.history_modal_open = true;
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 5, 1));
        app.handle_mouse(mouse(MouseEventKind::ScrollDown, 5, 1));
        assert!(app.history_modal_open);
        assert_eq!(app.selected, 0);
        app.history_modal_open = false;

        app.add_picker_open = true;
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 5, 1));
        assert!(app.add_picker_open);
        assert_eq!(app.selected, 0);
        app.add_picker_open = false;

        app.prompt_mode = Some(PromptMode::CreatePlaylist);
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 5, 1));
        assert!(app.prompt_mode.is_some());
        assert_eq!(app.selected, 0);
        app.prompt_mode = None;

        // Scrolled playlist click selects scroll + row offset
        for i in 0..5 {
            let _ = app.store.create_playlist(&format!("PL {i}"), vec![make_track(&format!("t{i}"))]);
        }
        app.view = View::Playlists;
        app.playlist_focus = PlaylistFocus::List;
        app.playlist_idx = 0;
        app.playlist_list_bounds = Some(Rect::new(0, 0, 30, 10));
        app.table_rows_bounds = None;
        app.playlist_list_scroll = 2;
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 5, 4));
        assert_eq!(app.playlist_idx, 3); // scroll(2) + (row(4) - (y(0) + 3)) = 3

        // Dual-pane playlist tracks click while focus is List switches focus to Tracks & selects row
        app.playlist_focus = PlaylistFocus::List;
        app.table_rows_bounds = Some(Rect::new(30, 0, 40, 10));
        app.visible_row_indices = vec![0];
        app.table_scroll = 0;
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 35, 0));
        assert_eq!(app.playlist_focus, PlaylistFocus::Tracks);
    }

    #[test]
    fn consecutive_errors_cap_and_reset_on_manual_play() {
        let (_dir, mut app, _rx) = make_app();
        app.queue = vec![make_track("1"), make_track("2"), make_track("3")];
        app.current_index = Some(0);
        app.current_track = Some(app.queue[0].clone());
        app.play_gen = 1;
        app.retried_current = true;
        app.consecutive_errors = 0;

        // First error after retry auto-skips once and preserves consecutive_errors = 1
        app.handle_bg_event(BgEvent::PlayError {
            gen: 1,
            error: "fail 1".to_string(),
        });
        assert_eq!(app.consecutive_errors, 1);
        assert_eq!(app.current_index, Some(1));

        // Second error after retry does NOT cascade further
        app.retried_current = true;
        let gen2 = app.play_gen;
        app.handle_bg_event(BgEvent::PlayError {
            gen: gen2,
            error: "fail 2".to_string(),
        });
        assert_eq!(app.consecutive_errors, 2);
        assert_eq!(app.current_index, Some(1));

        // Manual play_track resets consecutive_errors to 0
        app.play_track(app.queue[2].clone(), Some(2));
        assert_eq!(app.consecutive_errors, 0);
    }

    #[test]
    fn toggle_sort_is_view_only_and_preserves_track_order() {
        let (_dir, mut app, _rx) = make_app();
        app.tracks = vec![
            Track::new("1", "Zebra", "B Artist", "https://youtu.be/1", Some(300)),
            Track::new("2", "Alpha", "C Artist", "https://youtu.be/2", Some(100)),
            Track::new("3", "Middle", "A Artist", "https://youtu.be/3", Some(200)),
        ];
        let original = app.tracks.clone();

        app.toggle_sort(crate::model::SortColumn::Title);
        assert_eq!(app.sort_col, crate::model::SortColumn::Title);
        assert_eq!(app.sort_order, crate::model::SortOrder::Asc);
        assert_eq!(app.tracks, original);

        app.toggle_sort(crate::model::SortColumn::Title);
        assert_eq!(app.sort_col, crate::model::SortColumn::Title);
        assert_eq!(app.sort_order, crate::model::SortOrder::Desc);
        assert_eq!(app.tracks, original);

        app.toggle_sort(crate::model::SortColumn::Index);
        assert_eq!(app.sort_col, crate::model::SortColumn::Index);
        assert_eq!(app.sort_order, crate::model::SortOrder::Asc);
        assert_eq!(app.tracks, original);
    }
}
