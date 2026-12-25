use crate::lyrics::LyricsData;
use crate::model::{CollectionItem, Playlist, Track};
use crate::player::PlaybackState;
use crate::store::{AppSettings, LibraryStore};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use rand::Rng;
use ratatui::layout::Rect;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    Tracks,
    Playlists,
    Queue,
    Lyrics,
}

impl View {
    pub fn as_upper(self) -> &'static str {
        match self {
            View::Home => "HOME",
            View::Tracks => "TRACKS",
            View::Playlists => "PLAYLISTS",
            View::Queue => "QUEUE",
            View::Lyrics => "LYRICS",
        }
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptMode {
    CreatePlaylist,
    SaveQueue,
    AddNewPlaylist,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeRowKind {
    Header,
    Playlist,
    Track,
}

#[derive(Debug, Clone)]
pub struct HomeRow {
    pub kind: HomeRowKind,
    pub label: String,
    pub section: &'static str,
    pub playlist_name: String,
    pub playlist_count: usize,
    pub track: Option<Track>,
}

/// Side-effect commands emitted synchronously by `App` and executed asynchronously by the runtime loop.
#[derive(Debug, Clone)]
pub enum Effect {
    Search(String),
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
    FetchSuggestions(String),
    FetchLyrics(Track),
    TogglePause,
    Stop,
    Seek(i64),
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
        muted: Option<bool>,
    },
    MuteUpdated(bool),
    PlaybackTick(PlaybackState),
    MprisPlayPause,
    MprisNext,
    MprisPrevious,
    MprisStop,
    MprisSeek(i64),
    RadioLoaded {
        seed_id: String,
        auto_play: bool,
        result: Result<Vec<Track>, String>,
    },
    SuggestionsLoaded {
        seed_id: String,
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
    pub suggestions: Vec<Track>,
    pub suggestions_loading: bool,
    pub suggestions_seed_id: Option<String>,
    pub queue: Vec<Track>,
    pub queue_idx: usize,
    pub queue_scroll: usize,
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
    pub ctx_open: bool,
    pub ctx_idx: usize,
    pub ctx_track: Option<Track>,
    pub radio: bool,
    pub radio_loading: bool,
    pub normalize: bool,

    pub lyrics_track_id: Option<String>,
    pub lyrics_data: Option<LyricsData>,
    pub lyrics_loading: bool,
    pub lyrics_error: Option<String>,

    pub active_playlist_name: Option<String>,
    pub playlist_idx: usize,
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
    pub help_btn_bounds: Option<Rect>,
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
    pub list_bounds: Option<Rect>,
    pub progress_bounds: Option<Rect>,
    pub play_btn_bounds: Option<Rect>,
    pub prev_btn_bounds: Option<Rect>,
    pub replay_btn_bounds: Option<Rect>,
    pub next_btn_bounds: Option<Rect>,
    pub repeat_btn_bounds: Option<Rect>,
    pub shuffle_btn_bounds: Option<Rect>,
    pub playlist_list_bounds: Option<Rect>,
    pub playlist_tracks_bounds: Option<Rect>,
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
            suggestions: Vec::new(),
            suggestions_loading: false,
            suggestions_seed_id: None,
            queue: Vec::new(),
            queue_idx: 0,
            queue_scroll: 0,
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
            ctx_open: false,
            ctx_idx: 0,
            ctx_track: None,
            radio: settings.radio,
            radio_loading: false,
            normalize: settings.normalize,
            lyrics_track_id: None,
            lyrics_data: None,
            lyrics_loading: false,
            lyrics_error: None,
            active_playlist_name: None,
            playlist_idx: 0,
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
            help_btn_bounds: None,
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
            list_bounds: None,
            progress_bounds: None,
            play_btn_bounds: None,
            prev_btn_bounds: None,
            replay_btn_bounds: None,
            next_btn_bounds: None,
            repeat_btn_bounds: None,
            shuffle_btn_bounds: None,
            playlist_list_bounds: None,
            playlist_tracks_bounds: None,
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

    fn emit(&self, eff: Effect) {
        let _ = self.effect_tx.send(eff);
    }

    pub fn home_rows(&self) -> Vec<HomeRow> {
        let mut rows = Vec::new();
        if !self.suggestions.is_empty() {
            rows.push(HomeRow {
                kind: HomeRowKind::Header,
                label: "Suggestions".to_string(),
                section: "suggestions",
                playlist_name: String::new(),
                playlist_count: 0,
                track: None,
            });
            for t in self.suggestions.iter().take(12) {
                rows.push(HomeRow {
                    kind: HomeRowKind::Track,
                    label: t.title.clone(),
                    section: "suggestions",
                    playlist_name: String::new(),
                    playlist_count: 0,
                    track: Some(t.clone()),
                });
            }
        }
        let playlists = self.store.playlists();
        if !playlists.is_empty() {
            rows.push(HomeRow {
                kind: HomeRowKind::Header,
                label: "Playlists".to_string(),
                section: "playlists",
                playlist_name: String::new(),
                playlist_count: 0,
                track: None,
            });
            for pl in playlists {
                rows.push(HomeRow {
                    kind: HomeRowKind::Playlist,
                    label: pl.name.clone(),
                    section: "playlists",
                    playlist_name: pl.name,
                    playlist_count: pl.tracks.len(),
                    track: None,
                });
            }
        }
        let saved = self.store.saved();
        if !saved.is_empty() {
            rows.push(HomeRow {
                kind: HomeRowKind::Header,
                label: "Saved Tracks".to_string(),
                section: "saved",
                playlist_name: String::new(),
                playlist_count: 0,
                track: None,
            });
            for t in saved.into_iter().take(10) {
                rows.push(HomeRow {
                    kind: HomeRowKind::Track,
                    label: t.title.clone(),
                    section: "saved",
                    playlist_name: String::new(),
                    playlist_count: 0,
                    track: Some(t),
                });
            }
        }
        let history = self.store.history();
        if !history.is_empty() {
            rows.push(HomeRow {
                kind: HomeRowKind::Header,
                label: "Recently Played".to_string(),
                section: "history",
                playlist_name: String::new(),
                playlist_count: 0,
                track: None,
            });
            for t in history.into_iter().take(10) {
                rows.push(HomeRow {
                    kind: HomeRowKind::Track,
                    label: t.title.clone(),
                    section: "history",
                    playlist_name: String::new(),
                    playlist_count: 0,
                    track: Some(t),
                });
            }
        }
        rows
    }

    pub fn snap_home_selection(&mut self, rows: &[HomeRow]) {
        if rows.is_empty() {
            self.selected = 0;
            return;
        }
        self.selected = self.selected.min(rows.len() - 1);
        if rows[self.selected].kind != HomeRowKind::Header {
            return;
        }
        for i in (0..self.selected).rev() {
            if rows[i].kind != HomeRowKind::Header {
                self.selected = i;
                return;
            }
        }
        for (i, row) in rows.iter().enumerate().skip(self.selected + 1) {
            if row.kind != HomeRowKind::Header {
                self.selected = i;
                return;
            }
        }
    }

    fn move_home_selection(&mut self, delta: isize) {
        let rows = self.home_rows();
        let mut seen = std::collections::HashSet::new();
        let mut track_indices: Vec<usize> = Vec::new();
        for section in ["suggestions", "history", "saved"] {
            for (i, r) in rows.iter().enumerate() {
                if r.kind == HomeRowKind::Track && r.section == section {
                    if let Some(t) = r.track.as_ref() {
                        if seen.insert(t.id.clone()) {
                            track_indices.push(i);
                        }
                    }
                }
            }
        }
        if track_indices.is_empty() {
            return;
        }
        let len = track_indices.len() as isize;
        let cur_pos = track_indices
            .iter()
            .position(|&i| i == self.selected)
            .map(|p| p as isize);
        let next_pos = match cur_pos {
            Some(p) => (p + delta).rem_euclid(len),
            None => {
                if delta >= 0 { 0 } else { len - 1 }
            }
        };
        self.selected = track_indices[next_pos as usize];
    }

    pub fn start_search(&mut self, query: &str) {
        let q = query.trim().to_string();
        self.input_mode = false;
        self.search_hist_idx = -1;
        if q.is_empty() || self.searching {
            return;
        }
        if self.offline_mode {
            self.status_msg = "Offline mode — search unavailable".to_string();
            return;
        }
        self.store.record_search(&q, 50);
        self.searching = true;
        self.status_msg = format!("Searching: {q}");
        self.emit(Effect::Search(q));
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
        self.loading_ticks = 0;
        self.state.idle = true;
        self.state.position = 0.0;
        self.state.duration = 0.0;
        self.status_msg = format!("Loading: {}", track.title);
        self.store.record_play(track.clone(), 25);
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
        self.request_suggestions(&track.id);
    }

    pub fn request_suggestions(&mut self, seed_id: &str) {
        if self.offline_mode {
            return;
        }
        if self.suggestions_seed_id.as_deref() == Some(seed_id)
            && (self.suggestions_loading || !self.suggestions.is_empty())
        {
            return;
        }
        self.suggestions_seed_id = Some(seed_id.to_string());
        self.suggestions_loading = true;
        self.emit(Effect::FetchSuggestions(seed_id.to_string()));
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
        let asc = self.sort_order == crate::model::SortOrder::Asc;
        match self.sort_col {
            crate::model::SortColumn::Index => {}
            crate::model::SortColumn::Title => {
                self.tracks.sort_by(|a, b| {
                    let cmp = a.title.to_lowercase().cmp(&b.title.to_lowercase());
                    if asc { cmp } else { cmp.reverse() }
                });
            }
            crate::model::SortColumn::Artist => {
                self.tracks.sort_by(|a, b| {
                    let cmp = a.artist.to_lowercase().cmp(&b.artist.to_lowercase());
                    if asc { cmp } else { cmp.reverse() }
                });
            }
            crate::model::SortColumn::Time => {
                self.tracks.sort_by(|a, b| {
                    let cmp = a.duration.unwrap_or(0).cmp(&b.duration.unwrap_or(0));
                    if asc { cmp } else { cmp.reverse() }
                });
            }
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
                self.queue_scroll = 0;
                self.play_index(idx);
            } else {
                // Playing from search results: queue only the chosen track so
                // Radio ("Up Next") populates a unique continuation instead of
                // stepping through the remaining search results.
                self.queue = vec![track];
                self.queue_idx = 0;
                self.queue_scroll = 0;
                self.play_index(0);
            }
        }
    }

    pub fn play_from_home(&mut self, track: Track) {
        self.pending_next_idx = None;
        if let Some(pos) = self.queue.iter().position(|t| t.id == track.id) {
            self.queue_idx = pos;
            self.play_track(track, Some(pos));
        } else {
            self.queue.push(track.clone());
            let pos = self.queue.len() - 1;
            self.queue_idx = pos;
            self.play_track(track, Some(pos));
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
            self.status_msg = format!("Playing next: {title}");
        } else {
            let title = track.title.clone();
            self.queue.push(track);
            let count = self.queue.len();
            self.status_msg = format!("Queued: {title} (#{count})");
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
            self.queue_scroll = 0;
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
                self.queue_scroll = 0;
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
        } else if self.repeat && self.repeat_one && self.current_index.is_some() {
            self.current_index.unwrap().min(self.queue.len() - 1)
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
        self.queue_scroll = 0;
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
            View::Lyrics => self.current_track.clone(),
            View::Home => {
                let rows = self.home_rows();
                rows.get(self.selected).and_then(|r| r.track.clone())
            }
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
        }
    }

    pub fn handle_bg_event(&mut self, ev: BgEvent) {
        match ev {
            BgEvent::SearchFinished {
                query: _,
                result,
                artists,
                albums,
            } => {
                self.searching = false;
                self.artists = artists;
                self.albums = albums;
                self.search_tab = SearchTab::Songs;
                match result {
                    Ok(results) => {
                        let count = results.len();
                        let ac = self.artists.len();
                        let alc = self.albums.len();
                        self.tracks = results;
                        self.active_playlist_name = None;
                        self.view = View::Tracks;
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
                match result {
                    Ok(results) => {
                        let count = results.len();
                        self.tracks = results;
                        self.active_playlist_name = Some(name.clone());
                        self.search_tab = SearchTab::Songs;
                        self.view = View::Tracks;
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
                    self.play_next();
                }
            }
            BgEvent::VolumeUpdated { volume, muted } => {
                self.state.volume = volume;
                if let Some(m) = muted {
                    self.state.muted = m;
                }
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
                    self.play_next();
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
                                    self.play_next();
                                }
                            }
                        }
                    }
                }
            }
            BgEvent::MprisPlayPause => self.emit(Effect::TogglePause),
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
            BgEvent::MprisSeek(secs) => self.emit(Effect::Seek(secs)),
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
                        if auto_play {
                            if added > 0 {
                                self.play_index(start_idx);
                            } else if !self.queue.is_empty() {
                                self.play_index(0);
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
                            self.status_msg = format!("Radio error: {e}");
                            if !self.queue.is_empty() {
                                self.play_index(0);
                            }
                        }
                    }
                }
            }
            BgEvent::SuggestionsLoaded { seed_id, result } => {
                if self.suggestions_seed_id.as_deref() == Some(&seed_id) {
                    self.suggestions_loading = false;
                    if let Ok(mut items) = result {
                        items.retain(|t| t.id != seed_id);
                        self.suggestions = items;
                    }
                }
            }
            BgEvent::LyricsLoaded { track_id, result } => {
                if self.lyrics_track_id.as_deref() == Some(&track_id) {
                    self.lyrics_loading = false;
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

    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> bool {
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                if self.show_help {
                    self.help_scroll = self.help_scroll.saturating_add(2);
                } else {
                    match self.view {
                        View::Home => self.move_home_selection(1),
                        View::Tracks if !self.tracks.is_empty() => {
                            self.selected = (self.selected + 1).min(self.tracks.len() - 1);
                        }
                        View::Queue if !self.queue.is_empty() => {
                            self.queue_idx = (self.queue_idx + 1).min(self.queue.len() - 1);
                        }
                        View::Playlists => {
                            let playlists = self.store.playlists();
                            if !playlists.is_empty() {
                                if self.playlist_focus == PlaylistFocus::List {
                                    self.playlist_idx = (self.playlist_idx + 1).min(playlists.len() - 1);
                                    self.playlist_track_idx = 0;
                                } else if let Some(pl) = self.current_playlist() {
                                    if !pl.tracks.is_empty() {
                                        self.playlist_track_idx =
                                            (self.playlist_track_idx + 1).min(pl.tracks.len() - 1);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            MouseEventKind::ScrollUp => {
                if self.show_help {
                    self.help_scroll = self.help_scroll.saturating_sub(2);
                } else {
                    match self.view {
                        View::Home => self.move_home_selection(-1),
                        View::Tracks => self.selected = self.selected.saturating_sub(1),
                        View::Queue => self.queue_idx = self.queue_idx.saturating_sub(1),
                        View::Playlists => {
                            if self.playlist_focus == PlaylistFocus::List {
                                self.playlist_idx = self.playlist_idx.saturating_sub(1);
                                self.playlist_track_idx = 0;
                            } else {
                                self.playlist_track_idx = self.playlist_track_idx.saturating_sub(1);
                            }
                        }
                        _ => {}
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if self.devices_modal_open {
                    self.devices_modal_open = false;
                    return true;
                }
                if let Some(b) = self.logo_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.view = View::Home;
                        self.list_filter.clear();
                        self.filter_mode = false;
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
                for (b, col) in self.col_header_bounds.clone() {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.toggle_sort(col);
                        return true;
                    }
                }
                for (b, target) in self.sidebar_item_bounds.clone() {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        match target.as_str() {
                            "home" => { self.view = View::Home; self.active_playlist_name = None; }
                            "search" => { self.input_mode = true; self.search_hist_idx = -1; self.search_draft = self.query.clone(); }
                            "liked" => {
                                self.active_playlist_name = Some("liked songs".to_string());
                                let saved = self.store.saved();
                                self.tracks = if !saved.is_empty() {
                                    saved
                                } else {
                                    self.store.history()
                                };
                                self.view = View::Tracks;
                                self.selected = 0;
                                self.scroll = 0;
                            }
                            "history" => {
                                self.active_playlist_name = Some("history".to_string());
                                self.tracks = self.store.history();
                                self.view = View::Tracks;
                                self.selected = 0;
                                self.scroll = 0;
                            }
                            "devices" => { self.open_devices_modal(); }
                            s if s.starts_with("playlist:") => {
                                let name = s.trim_start_matches("playlist:");
                                if let Some(pl) = self.store.playlists().iter().find(|p| p.name == name).cloned() {
                                    self.active_playlist_name = Some(pl.name);
                                    self.tracks = pl.tracks;
                                    self.view = View::Tracks;
                                    self.selected = 0;
                                    self.scroll = 0;
                                }
                            }
                            _ => {}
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
                        self.view = View::Queue;
                        if let Some(i) = self.current_index { self.queue_idx = i; }
                        return true;
                    }
                }
                if let Some(bounds) = self.help_btn_bounds {
                    if mouse.row == bounds.y
                        && mouse.column >= bounds.x
                        && mouse.column < bounds.x.saturating_add(bounds.width)
                    {
                        if self.show_help {
                            self.show_help = false;
                        } else {
                            self.help_scroll = 0;
                            self.show_help = true;
                        }
                        return true;
                    }
                }
                if self.show_help {
                    self.show_help = false;
                    return true;
                }
                if let Some(b) = self.prev_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.play_prev();
                        return true;
                    }
                }
                if let Some(b) = self.replay_btn_bounds {
                    if mouse.row == b.y && mouse.column >= b.x && mouse.column < b.x.saturating_add(b.width) {
                        self.replay_current();
                        return true;
                    }
                }
                if let Some(pbb) = self.play_btn_bounds {
                    if mouse.row == pbb.y
                        && mouse.column >= pbb.x
                        && mouse.column < pbb.x.saturating_add(pbb.width)
                    {
                        self.emit(Effect::TogglePause);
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
                        && self.state.duration > 0.0
                    {
                        let ratio = (mouse.column - pb.x) as f64 / (pb.width.max(1) as f64);
                        let target = (ratio * self.state.duration).clamp(0.0, self.state.duration);
                        let delta = (target - self.state.position).round() as i64;
                        self.emit(Effect::Seek(delta));
                        return true;
                    }
                }
                if let Some(lb) = self.list_bounds {
                    if lb.height >= 3
                        && mouse.column > lb.x
                        && mouse.column < lb.x.saturating_add(lb.width).saturating_sub(1)
                        && mouse.row > lb.y
                        && mouse.row < lb.y.saturating_add(lb.height).saturating_sub(1)
                    {
                        let row_off = (mouse.row - (lb.y + 1)) as usize;
                        match self.view {
                            View::Tracks => {
                                let idx = self.scroll + row_off;
                                if idx < self.tracks.len() {
                                    if self.selected == idx {
                                        self.play_from_tracks(idx);
                                    } else {
                                        self.selected = idx;
                                    }
                                }
                            }
                            View::Queue => {
                                let idx = self.queue_scroll + row_off;
                                if idx < self.queue.len() {
                                    if self.queue_idx == idx {
                                        self.play_index(idx);
                                    } else {
                                        self.queue_idx = idx;
                                    }
                                }
                            }
                            View::Home => {
                                let idx = self.scroll + row_off;
                                let rows = self.home_rows();
                                if let Some(row) = rows.get(idx).cloned() {
                                    if row.kind != HomeRowKind::Header {
                                        if self.selected == idx {
                                            if row.kind == HomeRowKind::Playlist {
                                                if let Some(pl) = self
                                                    .store
                                                    .playlists()
                                                    .into_iter()
                                                    .find(|p| p.name == row.playlist_name)
                                                {
                                                    self.activate_playlist(&pl, 0);
                                                }
                                            } else if let Some(track) = row.track {
                                                self.play_from_home(track);
                                            }
                                        } else {
                                            self.selected = idx;
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                        if self.view == View::Playlists {
                            if let Some(pb) = self.playlist_list_bounds {
                                if pb.height >= 3
                                    && mouse.column > pb.x
                                    && mouse.column < pb.x.saturating_add(pb.width).saturating_sub(1)
                                    && mouse.row > pb.y
                                    && mouse.row < pb.y.saturating_add(pb.height).saturating_sub(1)
                                {
                                    self.playlist_focus = PlaylistFocus::List;
                                    let idx = (mouse.row - (pb.y + 1)) as usize;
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
                            if let Some(tb) = self.playlist_tracks_bounds {
                                if tb.height >= 3
                                    && mouse.column > tb.x
                                    && mouse.column < tb.x.saturating_add(tb.width).saturating_sub(1)
                                    && mouse.row > tb.y
                                    && mouse.row < tb.y.saturating_add(tb.height).saturating_sub(1)
                                {
                                    self.playlist_focus = PlaylistFocus::Tracks;
                                    let idx = (mouse.row - (tb.y + 1)) as usize;
                                    if let Some(pl) = self.current_playlist() {
                                        if idx < pl.tracks.len() {
                                            if self.playlist_track_idx == idx {
                                                self.activate_playlist(&pl, idx);
                                            } else {
                                                self.playlist_track_idx = idx;
                                            }
                                        }
                                    }
                                    return true;
                                }
                            }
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
                            let (added, _rid) = self.store.add_to_playlist(&pl.name, target.clone());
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
                KeyCode::Char(' ') => self.emit(Effect::TogglePause),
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
            KeyCode::Char('s') => {
                self.shuffle = !self.shuffle;
                self.status_msg = format!("Shuffle: {}", if self.shuffle { "On" } else { "Off" });
                self.save_settings();
            }
            KeyCode::Char('r') => self.cycle_repeat(),
            KeyCode::Char('v') => self.volume_mode = true,
            KeyCode::Char('m') => self.toggle_mute(),
            KeyCode::Char('h') | KeyCode::Char('H') => {
                self.view = View::Home;
                self.selected = 1;
                self.scroll = 0;
            }
            KeyCode::Char('P') => {
                self.view = View::Playlists;
                self.playlist_focus = PlaylistFocus::List;
            }
            KeyCode::Char('Q') => {
                self.view = View::Queue;
                if !self.queue.is_empty() {
                    self.queue_idx = self.queue_idx.min(self.queue.len() - 1);
                } else {
                    self.queue_idx = 0;
                    self.queue_scroll = 0;
                }
            }
            KeyCode::Char('t') => {
                if !self.tracks.is_empty() {
                    self.view = View::Tracks;
                    self.selected = self.selected.min(self.tracks.len() - 1);
                    self.scroll = 0;
                }
            }
            KeyCode::Char('L') => {
                if self.view == View::Lyrics {
                    self.view = View::Home;
                } else {
                    self.view = View::Lyrics;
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
                    self.view = View::Queue;
                    self.queue_idx = self.queue_idx.min(self.queue.len() - 1);
                } else if !self.tracks.is_empty() {
                    self.view = View::Tracks;
                    self.selected = self.selected.min(self.tracks.len() - 1);
                    self.scroll = 0;
                } else if !self.queue.is_empty() {
                    self.view = View::Queue;
                    self.queue_idx = self.queue_idx.min(self.queue.len() - 1);
                } else {
                    self.view = View::Playlists;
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
                        let (removed, rid) =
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
                            let _ = rid;
                        }
                    } else if self.playlist_focus == PlaylistFocus::List {
                        let name = pl.name;
                        if let Some(_remote_opt) = self.store.delete_playlist(&name) {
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
                    if self.view == View::Home {
                        let rows = self.home_rows();
                        self.snap_home_selection(&rows);
                    }
                }
            }
            KeyCode::Down if self.view == View::Queue && key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.move_queue_item(1);
            }
            KeyCode::Up if self.view == View::Queue && key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.move_queue_item(-1);
            }
            KeyCode::Char('J') | KeyCode::Char(']') if self.view == View::Queue => {
                self.move_queue_item(1);
            }
            KeyCode::Char('K') | KeyCode::Char('[') if self.view == View::Queue => {
                self.move_queue_item(-1);
            }
            KeyCode::Down | KeyCode::Char('j') => match self.view {
                View::Home => self.move_home_selection(1),
                View::Playlists => {
                    let playlists = self.store.playlists();
                    if self.playlist_focus == PlaylistFocus::List && !playlists.is_empty() {
                        self.playlist_idx = (self.playlist_idx + 1).min(playlists.len() - 1);
                        self.playlist_track_idx = 0;
                    } else if self.playlist_focus == PlaylistFocus::Tracks {
                        if let Some(pl) = self.current_playlist() {
                            if !pl.tracks.is_empty() {
                                self.playlist_track_idx =
                                    (self.playlist_track_idx + 1).min(pl.tracks.len() - 1);
                            }
                        }
                    }
                }
                View::Tracks => {
                    let len = match self.search_tab {
                        SearchTab::Songs => self.tracks.len(),
                        SearchTab::Artists => self.artists.len(),
                        SearchTab::Albums => self.albums.len(),
                    };
                    if len > 0 {
                        self.selected = (self.selected + 1).min(len - 1);
                    }
                }
                View::Queue => {
                    if !self.queue.is_empty() {
                        self.queue_idx = (self.queue_idx + 1).min(self.queue.len() - 1);
                    }
                }
                View::Lyrics => {}
            },
            KeyCode::Up | KeyCode::Char('k') => match self.view {
                View::Home => self.move_home_selection(-1),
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
                                self.playlist_track_idx = self
                                    .playlist_track_idx
                                    .min(pl.tracks.len() - 1)
                                    .saturating_sub(1);
                            }
                        }
                    }
                }
                View::Tracks => {
                    let len = match self.search_tab {
                        SearchTab::Songs => self.tracks.len(),
                        SearchTab::Artists => self.artists.len(),
                        SearchTab::Albums => self.albums.len(),
                    };
                    if len > 0 {
                        self.selected = self.selected.min(len - 1).saturating_sub(1);
                    }
                }
                View::Queue => {
                    if !self.queue.is_empty() {
                        self.queue_idx = self
                            .queue_idx
                            .min(self.queue.len() - 1)
                            .saturating_sub(1);
                    }
                }
                View::Lyrics => {}
            },
            KeyCode::Char('1') if self.view == View::Tracks => {
                self.search_tab = SearchTab::Songs;
                self.selected = 0;
                self.scroll = 0;
            }
            KeyCode::Char('2') if self.view == View::Tracks => {
                self.search_tab = SearchTab::Artists;
                self.selected = 0;
                self.scroll = 0;
            }
            KeyCode::Char('3') if self.view == View::Tracks => {
                self.search_tab = SearchTab::Albums;
                self.selected = 0;
                self.scroll = 0;
            }
            KeyCode::Enter => match self.view {
                View::Home => {
                    let rows = self.home_rows();
                    if let Some(row) = rows.get(self.selected).cloned() {
                        if row.kind == HomeRowKind::Playlist {
                            if let Some(pl) = self
                                .store
                                .playlists()
                                .into_iter()
                                .find(|p| p.name == row.playlist_name)
                            {
                                self.activate_playlist(&pl, 0);
                            }
                        } else if let Some(track) = row.track {
                            self.play_from_home(track);
                        }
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
                View::Lyrics => {}
            },
            KeyCode::Char(' ') => self.emit(Effect::TogglePause),
            KeyCode::Char('n') => self.play_next(),
            KeyCode::Char('p') => self.play_prev(),
            KeyCode::Char('0') => self.replay_current(),
            KeyCode::Right => self.emit(Effect::Seek(5)),
            KeyCode::Left => self.emit(Effect::Seek(-5)),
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
