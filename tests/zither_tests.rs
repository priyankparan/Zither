use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::fs;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::mpsc;
use zither::app::{App, BgEvent, Effect, HomeRowKind, PlaylistFocus, PromptMode, View};
use zither::cache::{CacheGuard, CacheManager};
use zither::model::{
    format_time, parse_artist_title, sanitize_text, truncate, Track,
};
use zither::player::{parse_amixer_output, parse_pct_volume, parse_wpctl_output, MpvController};
use zither::store::LibraryStore;
use zither::ui;
use zither::ytmusic::{parse_innertube_responsive_item, parse_ytdlp_json_str};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::from(code)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn test_parse_artist_title_and_duration() {
    let (artist, title) = parse_artist_title(
        "John Mayer - Slow Dancing in a Burning Room (Official Audio)",
        "John Mayer - Topic",
    );
    assert_eq!(artist, "John Mayer");
    assert_eq!(title, "Slow Dancing in a Burning Room");

    let (artist2, title2) = parse_artist_title("Gravity (Live)", "John Mayer - Topic");
    assert_eq!(artist2, "John Mayer");
    assert_eq!(title2, "Gravity (Live)");

    let t = Track::new("abc", "Song", "Artist", "https://youtu.be/abc", Some(185));
    assert_eq!(t.duration_str(), "03:05");
    assert_eq!(Track::new("x", "y", "z", "u", None).duration_str(), "--:--");
}

#[test]
fn test_format_time_truncate_and_sanitize() {
    assert_eq!(format_time(65.0), "01:05");
    assert_eq!(format_time(3661.0), "1:01:01");
    assert_eq!(format_time(f64::NAN), "00:00");
    assert_eq!(format_time(f64::INFINITY), "00:00");
    assert_eq!(format_time(-5.0), "00:00");

    assert_eq!(truncate("Hello World", 5), "Hell…");
    assert_eq!(truncate("♪ Zither — Test", 4), "♪ Z…");

    let clean = sanitize_text("Bad\nTitle\x1b[31mRed\x07\r\tEnd");
    assert!(!clean.contains('\x1b'));
    assert!(!clean.contains('\n'));
    assert!(!clean.contains('\x07'));
    assert_eq!(clean, "Bad TitleRed  End");
}

#[test]
fn test_parse_ytdlp_and_innertube_json() {
    let raw = serde_json::json!({
        "entries": [
            null,
            {
                "id": "vid1",
                "title": "Daft Punk - Instant Crush (Official Video)",
                "channel": "Daft Punk",
                "duration": 337
            },
            {
                "id": "",
                "title": "Missing"
            }
        ]
    })
    .to_string();
    let tracks = parse_ytdlp_json_str(&raw).unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].artist, "Daft Punk");
    assert_eq!(tracks[0].title, "Instant Crush");
    assert_eq!(tracks[0].url, "https://www.youtube.com/watch?v=vid1");
    assert_eq!(tracks[0].duration, Some(337));

    let innertube_item = serde_json::json!({
        "playlistItemData": { "videoId": "ytm1", "playlistSetVideoId": "SET1" },
        "flexColumns": [
            {
                "musicResponsiveListItemFlexColumnRenderer": {
                    "text": { "runs": [{ "text": "Midnight" }] }
                }
            },
            {
                "musicResponsiveListItemFlexColumnRenderer": {
                    "text": {
                        "runs": [
                            { "text": "M83", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC1" } } },
                            { "text": " & " },
                            { "text": "Anthony", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC2" } } },
                            { "text": " • " },
                            { "text": "3:45" }
                        ]
                    }
                }
            }
        ]
    });
    let (ytm_track, set_id) = parse_innertube_responsive_item(&innertube_item).unwrap();
    assert_eq!(ytm_track.id, "ytm1");
    assert_eq!(ytm_track.title, "Midnight");
    assert_eq!(ytm_track.artist, "M83, Anthony");
    assert_eq!(ytm_track.duration, Some(225));
    assert_eq!(set_id.as_deref(), Some("SET1"));
}

#[test]
fn test_corrupted_library_preserves_valid_records() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("saved.json"),
        serde_json::json!([
            {"id": "ok1", "title": "Valid", "artist": "Artist", "url": "https://youtu.be/ok1", "duration": 120},
            {"id": 999, "title": "BadId"},
            "not a dict",
            {"id": "nan1", "title": "NaNTrack", "artist": "A", "url": "https://youtu.be/nan1", "duration": null}
        ])
        .to_string(),
    )
    .unwrap();
    fs::write(
        dir.path().join("playlists.json"),
        serde_json::json!([
            "bad-entry",
            {"name": "Mix", "tracks": [{"id": "t1", "title": "T", "artist": "A", "url": "u", "duration": 90}, {"bad": true}]},
            {"name": "   ", "tracks": []}
        ])
        .to_string(),
    )
    .unwrap();

    let store = LibraryStore::new(Some(dir.path().to_path_buf()));
    let saved_ids: Vec<String> = store.saved().into_iter().map(|t| t.id).collect();
    assert_eq!(saved_ids, vec!["ok1", "nan1"]);
    assert_eq!(store.saved()[1].duration, None);
    let pls = store.playlists();
    assert_eq!(pls.len(), 1);
    assert_eq!(pls[0].name, "Mix");
    assert_eq!(pls[0].tracks.len(), 1);
    assert_eq!(pls[0].tracks[0].id, "t1");
}

#[test]
fn test_cache_guard_wipes_caches_on_drop_without_touching_user_data() {
    let cache_dir = TempDir::new().unwrap();
    let data_dir = TempDir::new().unwrap();

    let store = LibraryStore::new(Some(data_dir.path().to_path_buf()));
    store.record_search("midnight city", 50);
    let _ = store.create_playlist("Night Drive", vec![Track::new("t1", "Midnight City", "M83", "u", Some(240))]);

    let cache_subdir = cache_dir.path().join("zither");
    let nested_cache = cache_subdir.join("streams").join("abc.part");
    fs::create_dir_all(nested_cache.parent().unwrap()).unwrap();
    fs::write(&nested_cache, b"ephemeral-stream-bytes").unwrap();

    let fake_sock = std::env::temp_dir().join(format!("zither-{}-test.sock", std::process::id()));
    fs::write(&fake_sock, b"sock").unwrap();

    {
        let mgr = CacheManager::new(Some(cache_subdir.clone()));
        mgr.register_temp_path(fake_sock.clone());
        mgr.put_stream_url("v1", "https://stream.example/1".to_string(), Duration::from_secs(60));
        assert_eq!(mgr.stream_cache_len(), 1);
        let _guard = CacheGuard::new(mgr);
    }

    // All temporary/stream/socket caches must be wiped after CacheGuard drops
    assert!(!cache_subdir.exists());
    assert!(!fake_sock.exists());

    // Persistent user data in XDG_DATA_HOME/zither must remain completely intact
    let reloaded = LibraryStore::new(Some(data_dir.path().to_path_buf()));
    assert_eq!(reloaded.search_history(), vec!["midnight city"]);
    assert_eq!(reloaded.playlists().len(), 1);
}

#[test]
fn test_navigation_play_save_and_help_modal() {
    let dir = TempDir::new().unwrap();
    let store = LibraryStore::new(Some(dir.path().to_path_buf()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = App::new(store.clone(), tx);

    app.view = View::Tracks;
    app.tracks = vec![
        Track::new("1", "One", "A", "https://youtu.be/1", Some(100)),
        Track::new("2", "Two", "B", "https://youtu.be/2", Some(200)),
    ];
    app.selected = 0;

    assert!(app.handle_key(key(KeyCode::Char('j'))));
    assert_eq!(app.selected, 1);
    assert!(app.handle_key(key(KeyCode::Enter)));

    assert_eq!(store.history()[0].id, "2");
    let mut saw_play = false;
    while let Ok(eff) = rx.try_recv() {
        if let Effect::PlayTrack { track: t, .. } = eff {
            assert_eq!(t.id, "2");
            saw_play = true;
        }
    }
    assert!(saw_play);

    assert!(app.handle_key(key(KeyCode::Char('b'))));
    assert!(store.is_saved("2"));

    // Help modal & click test
    assert!(app.handle_key(key(KeyCode::Char('?'))));
    assert!(app.show_help);
    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.help_scroll, 1);
    // Pressing q closes help instead of quitting
    assert!(app.handle_key(key(KeyCode::Char('q'))));
    assert!(!app.show_help);
    // Now q quits
    assert!(!app.handle_key(key(KeyCode::Char('q'))));
}

#[test]
fn test_searchable_query_history_modal_and_inline_recall() {
    let dir = TempDir::new().unwrap();
    let store = LibraryStore::new(Some(dir.path().to_path_buf()));
    store.record_search("lofi hip hop", 50);
    store.record_search("synthwave night", 50);
    store.record_search("lofi chill beats", 50);

    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = App::new(store.clone(), tx);

    // '/' opens inline list filter_mode; Esc closes it
    app.handle_key(key(KeyCode::Char('/')));
    assert!(app.filter_mode);
    app.handle_key(key(KeyCode::Esc));
    assert!(!app.filter_mode);

    // Ctrl+F opens Search bar input_mode for inline Up/Down recall
    app.handle_key(ctrl('f'));
    assert!(app.input_mode);
    for c in "lofi".chars() {
        app.handle_key(key(KeyCode::Char(c)));
    }
    app.handle_key(key(KeyCode::Up));
    assert_eq!(app.query, "lofi chill beats");
    app.handle_key(key(KeyCode::Up));
    assert_eq!(app.query, "lofi hip hop");
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.query, "lofi chill beats");
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.query, "lofi");
    app.handle_key(key(KeyCode::Esc));

    // Modal search history filter, delete, and run
    app.handle_key(key(KeyCode::Char('R')));
    assert!(app.history_modal_open);
    for c in "synth".chars() {
        app.handle_key(key(KeyCode::Char(c)));
    }
    assert_eq!(
        store.filter_search_history(&app.history_filter),
        vec!["synthwave night"]
    );
    app.handle_key(key(KeyCode::Enter));
    assert!(!app.history_modal_open);
    assert_eq!(app.query, "synthwave night");

    let mut searched_q = None;
    while let Ok(eff) = rx.try_recv() {
        if let Effect::Search { query: q, .. } = eff {
            searched_q = Some(q);
        }
    }
    assert_eq!(searched_q.as_deref(), Some("synthwave night"));

    // Delete item with Ctrl+D in history modal
    app.handle_bg_event(BgEvent::SearchFinished {
        gen: app.search_gen,
        query: "synthwave night".to_string(),
        result: Ok(vec![]),
        artists: Vec::new(),
        albums: Vec::new(),
    });
    app.handle_key(ctrl('r'));
    assert!(app.history_modal_open);
    app.handle_key(ctrl('d'));
    assert!(!store.search_history().iter().any(|q| q == "synthwave night"));
}

#[test]
fn test_stale_play_error_and_loading_tick_do_not_skip() {
    let dir = TempDir::new().unwrap();
    let store = LibraryStore::new(Some(dir.path().to_path_buf()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = App::new(store, tx);

    let t1 = Track::new("s1", "Song 1", "A", "https://youtu.be/s1", Some(180));
    let t2 = Track::new("s2", "Song 2", "B", "https://youtu.be/s2", Some(200));
    app.queue = vec![t1.clone(), t2.clone()];

    app.play_index(0);
    let gen1 = app.play_gen;
    app.play_index(1);
    let gen2 = app.play_gen;
    assert_ne!(gen1, gen2);
    assert!(app.play_loading);
    while rx.try_recv().is_ok() {}

    // Stale error from gen1 must NOT retry or skip gen2
    app.handle_bg_event(BgEvent::PlayError {
        gen: gen1,
        error: "stale failure".to_string(),
    });
    assert_eq!(app.current_track.as_ref().unwrap().id, "s2");
    assert!(rx.try_recv().is_err());

    // Idle ticks while play_loading is true must NOT skip gen2
    for _ in 0..60 {
        app.handle_bg_event(BgEvent::PlaybackTick(zither::player::PlaybackState {
            idle: true,
            ..Default::default()
        }));
    }
    assert_eq!(app.current_track.as_ref().unwrap().id, "s2");
    assert!(rx.try_recv().is_err());

    // Once PlayStarted arrives for gen2, play_loading clears
    app.handle_bg_event(BgEvent::PlayStarted { gen: gen2 });
    assert!(!app.play_loading);
}

#[test]
fn test_search_artists_and_albums_tabs_and_browse() {
    let dir = TempDir::new().unwrap();
    let store = LibraryStore::new(Some(dir.path().to_path_buf()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = App::new(store, tx);

    app.handle_bg_event(BgEvent::SearchFinished {
        gen: app.search_gen,
        query: "linkin park".to_string(),
        result: Ok(vec![Track::new("t1", "Numb", "Linkin Park", "u", Some(187))]),
        artists: vec![zither::model::CollectionItem {
            kind: zither::model::CollectionKind::Artist,
            name: "Linkin Park".to_string(),
            subtitle: "Artist".to_string(),
            browse_id: "UCxgN32UVVztKAQd2HkXzBtw".to_string(),
        }],
        albums: vec![zither::model::CollectionItem {
            kind: zither::model::CollectionKind::Album,
            name: "Meteora".to_string(),
            subtitle: "Album • Linkin Park • 2003".to_string(),
            browse_id: "MPREb_DOhy8PyMH41".to_string(),
        }],
    });
    assert_eq!(app.search_tab, zither::app::SearchTab::Songs);

    app.handle_key(key(KeyCode::Char('2')));
    assert_eq!(app.search_tab, zither::app::SearchTab::Artists);
    app.handle_key(key(KeyCode::Enter));
    let mut saw_artist = false;
    while let Ok(eff) = rx.try_recv() {
        if let Effect::BrowseCollection { name, browse_id } = eff {
            assert_eq!(name, "Linkin Park");
            assert_eq!(browse_id, "UCxgN32UVVztKAQd2HkXzBtw");
            saw_artist = true;
        }
    }
    assert!(saw_artist);

    app.handle_key(key(KeyCode::Char('3')));
    assert_eq!(app.search_tab, zither::app::SearchTab::Albums);
    app.handle_key(key(KeyCode::Enter));
    let mut saw_album = false;
    while let Ok(eff) = rx.try_recv() {
        if let Effect::BrowseCollection { name, browse_id } = eff {
            assert_eq!(name, "Meteora");
            assert_eq!(browse_id, "MPREb_DOhy8PyMH41");
            saw_album = true;
        }
    }
    assert!(saw_album);
}

#[test]
fn test_playlist_management_and_tui_rendering_with_help_button_click() {
    let dir = TempDir::new().unwrap();
    let store = LibraryStore::new(Some(dir.path().to_path_buf()));
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut app = App::new(store.clone(), tx);

    let t1 = Track::new("t1", "Midnight City", "M83", "https://youtu.be/t1", Some(240));
    let t2 = Track::new("t2", "Resonance", "HOME", "https://youtu.be/t2", Some(210));

    // Create playlist
    app.handle_key(key(KeyCode::Char('P')));
    assert_eq!(app.view, View::Playlists);
    app.handle_key(key(KeyCode::Char('c')));
    assert_eq!(app.prompt_mode, Some(PromptMode::CreatePlaylist));
    for c in "Night Drive".chars() {
        app.handle_key(key(KeyCode::Char(c)));
    }
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(store.playlists().len(), 1);

    // Add track via 'a' picker
    app.tracks = vec![t1.clone(), t2.clone()];
    app.handle_key(key(KeyCode::Char('t')));
    app.handle_key(key(KeyCode::Char('k')));
    app.handle_key(key(KeyCode::Char('a')));
    assert!(app.add_picker_open);
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(store.playlists()[0].tracks.len(), 1);

    // Save queue via 'S'
    app.handle_key(key(KeyCode::Char('S')));
    for c in "Synthwave".chars() {
        app.handle_key(key(KeyCode::Char(c)));
    }
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(store.playlists().len(), 2);

    // Switch back to Night Drive in Playlists view and activate it
    app.handle_key(key(KeyCode::Char('P')));
    assert_eq!(app.view, View::Playlists);
    app.playlist_idx = 0;
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.active_playlist_name.as_deref(), Some("Night Drive"));
    assert_eq!(app.tracks.len(), 1);
    assert_eq!(app.tracks[0].id, "t1");

    // Render using ratatui TestBackend and verify mockup top bar, playlists, and ? help key
    let backend = TestBackend::new(110, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let screen = buffer_text(&terminal);
    assert!(screen.contains("zither"));
    assert!(screen.contains("? help"));
    assert!(screen.contains("playlists  2"));
    assert!(screen.contains("night drive"));

    app.handle_key(key(KeyCode::Char('?')));
    assert!(app.show_help);

    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let help_screen = buffer_text(&terminal);
    assert!(help_screen.contains("help — keyboard shortcuts"));

    // Press '?' again to close
    app.handle_key(key(KeyCode::Char('?')));
    assert!(!app.show_help);
}

#[test]
fn test_volume_mode_and_system_mixer_parsers() {
    assert_eq!(parse_wpctl_output("Volume: 0.45 [MUTED]\n"), Some((45, true)));
    assert_eq!(parse_wpctl_output("Volume: 1.00\n"), Some((100, false)));
    assert_eq!(parse_pct_volume("Volume: front-left: 65%"), Some(65));
    assert_eq!(parse_amixer_output("Mono: Playback 50 [78%] [off]"), Some((78, true)));

    let cache_dir = TempDir::new().unwrap();
    let mgr = CacheManager::new(Some(cache_dir.path().to_path_buf()));
    let ctrl = MpvController::new(
        mgr,
        Some(cache_dir.path().join("test-vol.sock")),
        None,
    );
    assert_eq!(ctrl.set_volume(150), 100);
    assert_eq!(ctrl.add_volume(-120), 0);
    assert!(ctrl.toggle_mute());
    let st = ctrl.get_state();
    assert_eq!(st.volume, 0);
    assert!(st.muted);
}

#[test]
fn test_home_header_snap_and_playlist_focus() {
    let dir = TempDir::new().unwrap();
    let store = LibraryStore::new(Some(dir.path().to_path_buf()));
    let bad_track = Track::new(
        "b1",
        "Bad\nTitle\x1b[31mRed\x07",
        "Art\r\tName",
        "https://youtu.be/b1",
        Some(100),
    );
    store.toggle_saved(bad_track);

    let (tx, _rx) = mpsc::unbounded_channel();
    let mut app = App::new(store.clone(), tx);
    let rows = app.home_rows();
    let saved_idx = rows
        .iter()
        .position(|r| r.kind == HomeRowKind::Track && r.track.as_ref().is_some_and(|t| t.id == "b1"))
        .unwrap();
    app.selected = saved_idx;
    app.handle_key(key(KeyCode::Char('b')));
    let after = app.home_rows();
    assert!(after.is_empty() || after[app.selected].kind != HomeRowKind::Header);

    let _ = store.create_playlist("Local Only", vec![]);
    assert!(store.get_playlist("Local Only").is_some());

    // Render playlists focus check
    app.handle_key(key(KeyCode::Char('P')));
    assert_eq!(app.playlist_focus, PlaylistFocus::List);
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(app.playlist_focus, PlaylistFocus::Tracks);
}

fn shift(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::SHIFT)
}

#[test]
fn test_track_queue_enqueue_reorder_remove_and_render() {
    let dir = TempDir::new().unwrap();
    let store = LibraryStore::new(Some(dir.path().to_path_buf()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = App::new(store.clone(), tx);

    let t1 = Track::new("q1", "First Song", "Artist A", "https://youtu.be/q1", Some(180));
    let t2 = Track::new("q2", "Second Song", "Artist B", "https://youtu.be/q2", Some(200));
    let t3 = Track::new("q3", "Third Song", "Artist C", "https://youtu.be/q3", Some(220));
    let t4 = Track::new("q4", "Fourth Song", "Artist D", "https://youtu.be/q4", Some(240));

    // Populate search tracks and start playing t1: only t1 is queued and Radio continuation is requested
    app.view = View::Tracks;
    app.tracks = vec![t1.clone(), t2.clone(), t3.clone()];
    app.selected = 0;
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.current_index, Some(0));
    assert_eq!(app.queue.len(), 1);
    let mut saw_radio = false;
    while let Ok(eff) = rx.try_recv() {
        if let Effect::FetchRadio { seed_id, auto_play } = eff {
            assert_eq!(seed_id, "q1");
            assert!(!auto_play);
            saw_radio = true;
        }
    }
    assert!(saw_radio);

    // Enqueue t2 and t3, then Play Next (E) inserts t4 right after current_index (index 1) without mutating search results
    app.selected = 1;
    app.handle_key(key(KeyCode::Char('e')));
    app.selected = 2;
    app.handle_key(key(KeyCode::Char('e')));
    assert_eq!(app.queue.len(), 3);
    app.tracks.push(t4.clone());
    app.selected = 3;
    app.handle_key(key(KeyCode::Char('E')));
    assert_eq!(
        app.queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["q1", "q4", "q2", "q3"]
    );
    assert_eq!(app.tracks.len(), 4);

    // SearchFinished replaces app.tracks without wiping app.queue
    app.handle_bg_event(BgEvent::SearchFinished {
        gen: app.search_gen,
        query: "ambient".to_string(),
        result: Ok(vec![t4.clone()]),
        artists: Vec::new(),
        albums: Vec::new(),
    });
    assert_eq!(app.tracks.len(), 1);
    assert_eq!(app.queue.len(), 4);

    // Enqueue (e) from Tracks appends to the end of the queue
    app.view = View::Tracks;
    app.selected = 0;
    app.handle_key(key(KeyCode::Char('e')));
    assert_eq!(app.queue.len(), 5);
    assert_eq!(app.queue[4].id, "q4");

    // Switch to Queue view via 'Q' and verify Tab toggles between Tracks and Queue
    app.handle_key(key(KeyCode::Char('Q')));
    assert_eq!(app.view, View::Queue);
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(app.view, View::Tracks);
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(app.view, View::Queue);

    // Reorder: move index 2 ("q2") up with 'K', verify new order and cursor tracking
    app.queue_idx = 2;
    app.handle_key(key(KeyCode::Char('K')));
    assert_eq!(app.queue_idx, 1);
    assert_eq!(
        app.queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["q1", "q2", "q4", "q3", "q4"]
    );

    // Move active track (index 0) down with 'J' and confirm current_index follows it to 1
    app.queue_idx = 0;
    app.handle_key(key(KeyCode::Char('J')));
    assert_eq!(app.queue_idx, 1);
    assert_eq!(app.current_index, Some(1));
    assert_eq!(
        app.queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["q2", "q1", "q4", "q3", "q4"]
    );

    // Also test '[', ']', Shift+Up, Shift+Down aliases
    app.handle_key(key(KeyCode::Char('[')));
    assert_eq!(app.queue_idx, 0);
    assert_eq!(app.current_index, Some(0));
    app.handle_key(shift(KeyCode::Down));
    assert_eq!(app.queue_idx, 1);
    assert_eq!(app.current_index, Some(1));
    app.handle_key(shift(KeyCode::Up));
    assert_eq!(app.queue_idx, 0);
    assert_eq!(app.current_index, Some(0));
    app.handle_key(key(KeyCode::Char(']')));
    assert_eq!(app.queue_idx, 1);
    assert_eq!(app.current_index, Some(1));

    // Remove the active item (index 1, "q1") and verify play_next advances to "q4" (now at index 1)
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.current_index, None);
    assert_eq!(
        app.queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["q2", "q4", "q3", "q4"]
    );
    app.handle_key(key(KeyCode::Char('n')));
    assert_eq!(app.current_index, Some(1));
    assert_eq!(app.current_track.as_ref().map(|t| t.id.as_str()), Some("q4"));

    // Clear upcoming ('C') keeps indices 0..=1 and drops indices 2..
    app.handle_key(key(KeyCode::Char('C')));
    assert_eq!(
        app.queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["q2", "q4"]
    );
    assert_eq!(app.upcoming_count(), 0);

    // Add one upcoming track via queue navigation + Delete removal
    app.enqueue_track(t3.clone(), false);
    assert_eq!(app.upcoming_count(), 1);
    app.queue_idx = 2;
    app.handle_key(key(KeyCode::Delete));
    assert_eq!(app.queue.len(), 2);

    // Render Queue view with TestBackend
    let backend = TestBackend::new(110, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let screen = buffer_text(&terminal);
    assert!(screen.contains("queue  2 tracks · 0 upcoming"));
    assert!(screen.contains("● "));
    assert!(screen.contains("Fourth Song"));
    assert!(screen.contains("K/J reorder"));

    // Verify Help modal lists Queue keybinds
    app.handle_key(key(KeyCode::Char('?')));
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let help_screen = buffer_text(&terminal);
    assert!(help_screen.contains("track queue"));
    assert!(help_screen.contains("move queued track up / down"));

    // Empty queue state renders helpful instructions
    app.show_help = false;
    app.queue.clear();
    app.current_index = None;
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let empty_screen = buffer_text(&terminal);
    assert!(empty_screen.contains("playback queue is empty"));
}

#[test]
fn test_footer_shortcut_hint_bar_across_views_and_modes() {
    let dir = TempDir::new().unwrap();
    let store = LibraryStore::new(Some(dir.path().to_path_buf()));
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut app = App::new(store, tx);

    let backend = TestBackend::new(110, 30);
    let mut terminal = Terminal::new(backend).unwrap();

    // Home view shows mockup footer hints on the bottom row (y = 29)
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let home_screen = buffer_text(&terminal);
    let home_footer = home_screen.lines().last().unwrap_or("");
    assert!(home_footer.contains("space pause"));
    assert!(home_footer.contains("n next"));
    assert!(home_footer.contains("p prev"));
    assert!(home_footer.contains("s shuffle"));
    assert!(home_footer.contains("r repeat"));
    assert!(home_footer.contains("/ filter"));
    assert!(home_footer.contains("v volume"));
    assert!(home_footer.contains("q quit"));
    assert!(home_footer.contains("? help"));

    // Queue view surfaces the unified mockup footer and panel reorder/remove hint
    app.view = View::Queue;
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let queue_screen = buffer_text(&terminal);
    let queue_footer = queue_screen.lines().last().unwrap_or("");
    assert!(queue_footer.contains("? help"));
    assert!(queue_footer.contains("/ filter"));
    assert!(queue_screen.contains("d remove"));

    // Playlists view keeps the unified mockup footer
    app.view = View::Playlists;
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let playlists_screen = buffer_text(&terminal);
    let playlists_footer = playlists_screen.lines().last().unwrap_or("");
    assert!(playlists_footer.contains("? help"));
    assert!(playlists_footer.contains("/ filter"));
    assert!(playlists_footer.contains("q quit"));

    // Tracks view keeps the unified mockup footer
    app.view = View::Tracks;
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let tracks_screen = buffer_text(&terminal);
    let tracks_footer = tracks_screen.lines().last().unwrap_or("");
    assert!(tracks_footer.contains("? help"));
    assert!(tracks_footer.contains("/ filter"));
    assert!(tracks_footer.contains("s shuffle"));

    // Search input mode switches footer to search hints
    app.input_mode = true;
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let input_screen = buffer_text(&terminal);
    let input_footer = input_screen.lines().last().unwrap_or("");
    assert!(input_footer.contains("enter search"));
    assert!(input_footer.contains("↑/↓ history"));
    assert!(input_footer.contains("esc cancel"));
    app.input_mode = false;

    // Filter mode switches footer to filter hints
    app.filter_mode = true;
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let filter_screen = buffer_text(&terminal);
    let filter_footer = filter_screen.lines().last().unwrap_or("");
    assert!(filter_footer.contains("type filter"));
    assert!(filter_footer.contains("esc clear"));
    assert!(filter_footer.contains("enter done"));
    app.filter_mode = false;

    // Volume mode switches footer to volume hints
    app.volume_mode = true;
    terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let vol_screen = buffer_text(&terminal);
    let vol_footer = vol_screen.lines().last().unwrap_or("");
    assert!(vol_footer.contains("↑/↓ vol ±5%"));
    assert!(vol_footer.contains("m mute"));
    assert!(vol_footer.contains("enter/esc done"));
    app.volume_mode = false;

    // Narrow 80x24 terminal renders the mockup footer cleanly on one row
    let narrow_backend = TestBackend::new(80, 24);
    let mut narrow_terminal = Terminal::new(narrow_backend).unwrap();
    app.view = View::Queue;
    narrow_terminal.draw(|f| ui::render(f, &mut app)).unwrap();
    let narrow_screen = buffer_text(&narrow_terminal);
    let narrow_footer = narrow_screen.lines().last().unwrap_or("");
    assert!(narrow_footer.contains("space pause · n next · p prev · s shuffle"));
    assert!(narrow_footer.contains("/ filter"));
}


