use crossterm::event::{DisableMouseCapture, EnableMouseCapture, Event, EventStream};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use futures_util::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use zither::app::{App, BgEvent, Effect};
use zither::cache::{CacheGuard, CacheManager};
use zither::discord::DiscordRpc;
use zither::lyrics::fetch_lyrics_for_track;
use zither::model::Track;
use zither::mpris::{loop_status_from_flags, MprisCommand, MprisService};
use zither::player::MpvController;
use zither::store::LibraryStore;
use zither::ui;
use zither::ytmusic::{search_tracks, YTMusicClient};

fn has_bin_in_path(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(bin).is_file())
}

fn restore_terminal_best_effort() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(stdout, LeaveAlternateScreen, DisableMouseCapture);
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cache = CacheManager::new(None);
    let _cache_guard = CacheGuard::new(cache.clone());
    let store = LibraryStore::new(None);
    let ytm = YTMusicClient::new();

    if args.get(1).is_some_and(|a| a == "--help" || a == "-h") {
        println!("Zither - Terminal YouTube Music player\n\nUsage:\n  zither                 Launch TUI\n  zither <query|url>     Launch and search/load playlist immediately\n  zither --search <q>    Launch and search YouTube Music");
        return;
    }

    let initial_query: Option<String> = match args.get(1).map(String::as_str) {
        Some("--search" | "-s" | "--url") => {
            let joined = args[2..].join(" ").trim().to_string();
            (!joined.is_empty()).then_some(joined)
        }
        Some(_) => {
            let joined = args[1..].join(" ").trim().to_string();
            (!joined.is_empty()).then_some(joined)
        }
        None => None,
    };

    let panic_cache = cache.clone();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal_best_effort();
        panic_cache.clear_all();
        default_hook(info);
    }));

    if let Err(err) = run_tui(cache.clone(), store, ytm, initial_query).await {
        restore_terminal_best_effort();
        cache.clear_all();
        eprintln!("Zither error: {err}");
        std::process::exit(1);
    }

    cache.clear_all();
}

#[derive(Clone, Default)]
struct MprisUpdate {
    track: Option<Track>,
    paused: bool,
    idle: bool,
    position_s: f64,
    duration_s: f64,
    loop_status: &'static str,
    shuffle: bool,
    volume: f64,
}

async fn run_tui(
    cache: CacheManager,
    store: LibraryStore,
    ytm: YTMusicClient,
    initial_query: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    // Register signal handlers before entering raw mode so startup signals are caught cleanly.
    let mut sig_int = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let mut sig_term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut sig_hup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let (eff_tx, mut eff_rx) = mpsc::unbounded_channel::<Effect>();
    let (bg_tx, mut bg_rx) = mpsc::unbounded_channel::<BgEvent>();
    let (mpris_tx, mut mpris_rx) = mpsc::unbounded_channel::<MprisCommand>();
    let poll_notify = Arc::new(tokio::sync::Notify::new());

    let player = Arc::new(MpvController::new(cache.clone(), None, None));
    let mut app = App::new(store.clone(), eff_tx.clone());
    if app.normalize {
        player.set_normalize(true);
    }
    if let Some(q) = initial_query {
        app.query = q.clone();
        app.start_search(&q);
    } else {
        app.restore_session();
        if let Some(seed) = store
            .history()
            .into_iter()
            .next()
            .or_else(|| store.saved().into_iter().next())
        {
            app.request_suggestions(&seed.id);
        }
    }

    if let Err(err) = {
        let p = player.clone();
        tokio::task::spawn_blocking(move || p.start())
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
    } {
        app.status_msg = format!("{err} (browse/search only)");
    } else if !has_bin_in_path("yt-dlp") {
        app.status_msg =
            "Missing yt-dlp in PATH — install yt-dlp for audio stream resolution".to_string();
    }

    let mut discord = DiscordRpc::new();
    let mpris = MprisService::start(mpris_tx).await;
    let (mpris_watch_tx, mut mpris_watch_rx) = watch::channel(MprisUpdate {
        idle: true,
        loop_status: "None",
        volume: 1.0,
        ..MprisUpdate::default()
    });
    let mpris_updater = tokio::spawn(async move {
        while mpris_watch_rx.changed().await.is_ok() {
            let snap = mpris_watch_rx.borrow_and_update().clone();
            mpris
                .update(
                    snap.track.as_ref(),
                    snap.paused,
                    snap.idle,
                    snap.position_s,
                    snap.duration_s,
                    snap.loop_status,
                    snap.shuffle,
                    snap.volume,
                )
                .await;
        }
        mpris.stop().await;
    });

    // Spawn effect executor loop
    let fx_player = player.clone();
    let fx_ytm = ytm.clone();
    let fx_bg_tx = bg_tx.clone();
    let fx_poll_notify = poll_notify.clone();
    let fx_handle = tokio::spawn(async move {
        let mut active_play_task: Option<tokio::task::JoinHandle<()>> = None;
        let mut active_prefetch_task: Option<tokio::task::JoinHandle<()>> = None;
        while let Some(eff) = eff_rx.recv().await {
            match eff {
                Effect::Search { gen, query } => {
                    let ytm_c = fx_ytm.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let is_url = query.starts_with("http://") || query.starts_with("https://");
                        if is_url {
                            let res = search_tracks(&query, 25, Some(&ytm_c)).await;
                            let _ = tx.send(BgEvent::SearchFinished {
                                gen,
                                query,
                                result: res,
                                artists: Vec::new(),
                                albums: Vec::new(),
                            });
                        } else {
                            let (songs, artists, albums) = tokio::join!(
                                search_tracks(&query, 25, Some(&ytm_c)),
                                ytm_c.search_artists(&query, 15),
                                ytm_c.search_albums(&query, 15),
                            );
                            let _ = tx.send(BgEvent::SearchFinished {
                                gen,
                                query,
                                result: songs,
                                artists: artists.unwrap_or_default(),
                                albums: albums.unwrap_or_default(),
                            });
                        }
                    });
                }
                Effect::BrowseCollection { name, browse_id } => {
                    let ytm_c = fx_ytm.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let res = ytm_c.get_browse_tracks(&browse_id, 50).await;
                        let _ = tx.send(BgEvent::CollectionLoaded { name, result: res });
                    });
                }
                eff @ (Effect::PlayTrack { .. } | Effect::RetryTrack { .. }) => {
                    let (gen, track, fresh) = match eff {
                        Effect::PlayTrack { gen, track } => (gen, track, false),
                        Effect::RetryTrack { gen, track } => (gen, track, true),
                        _ => unreachable!(),
                    };
                    // Top priority: immediately abort & kill any previous play/prefetch yt-dlp
                    if let Some(prev) = active_play_task.take() {
                        prev.abort();
                    }
                    if let Some(prev) = active_prefetch_task.take() {
                        prev.abort();
                    }
                    let p = fx_player.clone();
                    let tx = fx_bg_tx.clone();
                    let notify = fx_poll_notify.clone();
                    p.set_active_gen(gen);
                    if fresh {
                        p.invalidate_stream_cache(&track.id);
                    }
                    active_play_task = Some(tokio::spawn(async move {
                        let info = match p.resolve_stream_info_async(&track).await {
                            Ok(info) => info,
                            Err(error) => {
                                if p.is_active_gen(gen) {
                                    let _ = tx.send(BgEvent::PlayError { gen, error });
                                }
                                return;
                            }
                        };
                        if !p.is_active_gen(gen) {
                            return;
                        }
                        let p2 = p.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            p2.load_stream_for_gen(gen, &track, info)
                        })
                        .await;
                        match res {
                            Ok(Ok(true)) => {
                                let _ = tx.send(BgEvent::PlayStarted { gen });
                                notify.notify_one();
                            }
                            Ok(Ok(false)) => {}
                            Ok(Err(error)) => {
                                if p.is_active_gen(gen) {
                                    let _ = tx.send(BgEvent::PlayError { gen, error });
                                }
                            }
                            Err(e) => {
                                if p.is_active_gen(gen) {
                                    let _ = tx.send(BgEvent::PlayError {
                                        gen,
                                        error: e.to_string(),
                                    });
                                }
                            }
                        }
                    }));
                }
                Effect::PrefetchTrack(track) => {
                    // Never compete with an active track load
                    if active_play_task.as_ref().is_some_and(|h| !h.is_finished()) {
                        continue;
                    }
                    if let Some(prev) = active_prefetch_task.take() {
                        prev.abort();
                    }
                    let p = fx_player.clone();
                    active_prefetch_task = Some(tokio::spawn(async move {
                        let _ = p.resolve_stream_info_async(&track).await;
                    }));
                }
                Effect::FetchRadio { seed_id, auto_play } => {
                    let ytm_c = fx_ytm.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let res = ytm_c.get_radio_tracks(&seed_id, 15).await;
                        let _ = tx.send(BgEvent::RadioLoaded {
                            seed_id,
                            auto_play,
                            result: res,
                        });
                    });
                }
                Effect::FetchSuggestions(seed_id) => {
                    let ytm_c = fx_ytm.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let res = ytm_c.get_radio_tracks(&seed_id, 12).await;
                        let _ = tx.send(BgEvent::SuggestionsLoaded {
                            seed_id,
                            result: res,
                        });
                    });
                }
                Effect::FetchLyrics(track) => {
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let res = fetch_lyrics_for_track(
                            &track.id,
                            &track.artist,
                            &track.title,
                            track.duration,
                        )
                        .await;
                        let _ = tx.send(BgEvent::LyricsLoaded {
                            track_id: track.id,
                            result: res,
                        });
                    });
                }
                Effect::TogglePause => {
                    let p = fx_player.clone();
                    let notify = fx_poll_notify.clone();
                    tokio::task::spawn_blocking(move || {
                        p.toggle_pause();
                        notify.notify_one();
                    });
                }
                Effect::Stop => {
                    if let Some(prev) = active_play_task.take() {
                        prev.abort();
                    }
                    if let Some(prev) = active_prefetch_task.take() {
                        prev.abort();
                    }
                    let p = fx_player.clone();
                    let notify = fx_poll_notify.clone();
                    tokio::task::spawn_blocking(move || {
                        p.stop_playback();
                        notify.notify_one();
                    });
                }
                Effect::Seek(secs) => {
                    let p = fx_player.clone();
                    tokio::task::spawn_blocking(move || p.seek(secs));
                }
                Effect::SeekAbsolute(pos_s) => {
                    let p = fx_player.clone();
                    tokio::task::spawn_blocking(move || p.seek_absolute(pos_s));
                }
                Effect::Replay => {
                    let p = fx_player.clone();
                    tokio::task::spawn_blocking(move || p.seek_start());
                }
                Effect::SetQuality(q) => {
                    fx_player.set_quality(q);
                }
                Effect::ListDevices => {
                    let p = fx_player.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        let devices = p.list_audio_devices();
                        let _ = tx.send(BgEvent::DevicesListed(devices));
                    });
                }
                Effect::SelectDevice(name) => {
                    let p = fx_player.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        let ok = p.set_audio_device(&name);
                        let devices = p.list_audio_devices();
                        let _ = tx.send(BgEvent::DevicesListed(devices));
                        let _ = ok;
                    });
                }
                Effect::SetVolume(val) => {
                    let p = fx_player.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        let v = p.set_volume(val);
                        let _ = tx.send(BgEvent::VolumeUpdated {
                            volume: v,
                            muted: None,
                        });
                    });
                }
                Effect::AddVolume(delta) => {
                    let p = fx_player.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        let v = p.add_volume(delta);
                        let _ = tx.send(BgEvent::VolumeUpdated {
                            volume: v,
                            muted: None,
                        });
                    });
                }
                Effect::ToggleMute => {
                    let p = fx_player.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        let m = p.toggle_mute();
                        let _ = tx.send(BgEvent::MuteUpdated(m));
                    });
                }
                Effect::SetNormalize(enabled) => {
                    let p = fx_player.clone();
                    tokio::task::spawn_blocking(move || p.set_normalize(enabled));
                }
            }
        }
    });

    // Forward MPRIS commands to main loop
    let mpris_bg_tx = bg_tx.clone();
    let mpris_fwd = tokio::spawn(async move {
        while let Some(cmd) = mpris_rx.recv().await {
            let ev = match cmd {
                MprisCommand::PlayPause => BgEvent::MprisPlayPause,
                MprisCommand::Next => BgEvent::MprisNext,
                MprisCommand::Previous => BgEvent::MprisPrevious,
                MprisCommand::Stop => BgEvent::MprisStop,
                MprisCommand::Seek(secs) => BgEvent::MprisSeek(secs),
                MprisCommand::SetPosition(pos_s) => BgEvent::MprisSetPosition(pos_s),
                MprisCommand::SetLoopStatus(status) => BgEvent::MprisSetLoopStatus(status),
                MprisCommand::SetShuffle(shuffle) => BgEvent::MprisSetShuffle(shuffle),
                MprisCommand::SetVolume(vol) => BgEvent::MprisSetVolume(vol),
            };
            let _ = mpris_bg_tx.send(ev);
        }
    });

    // Adaptive mpv/system volume polling (250ms playing, 1s idle/paused)
    let poll_player = player.clone();
    let poll_bg_tx = bg_tx.clone();
    let poll_waiter = poll_notify.clone();
    let poll_handle = tokio::spawn(async move {
        loop {
            let p = poll_player.clone();
            let delay = match tokio::task::spawn_blocking(move || p.get_state()).await {
                Ok(st) => {
                    let d = if !st.idle && !st.paused {
                        Duration::from_millis(250)
                    } else {
                        Duration::from_millis(1000)
                    };
                    if poll_bg_tx.send(BgEvent::PlaybackTick(st)).is_err() {
                        break;
                    }
                    d
                }
                Err(_) => Duration::from_millis(1000),
            };
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = poll_waiter.notified() => {}
            }
        }
    });

    let mut term_events = EventStream::new();
    let mut render_tick = tokio::time::interval(Duration::from_millis(120));

    loop {
        terminal.draw(|f| ui::render(f, &mut app))?;

        tokio::select! {
            _ = sig_int.recv() => break,
            _ = sig_term.recv() => break,
            _ = sig_hup.recv() => break,
            _ = render_tick.tick() => {
                app.tick = app.tick.wrapping_add(1);
                app.check_sleep_timer();
                let effective_idle = app.state.idle && (app.current_track.is_none() || app.was_playing);
                let _ = mpris_watch_tx.send(MprisUpdate {
                    track: app.current_track.clone(),
                    paused: app.state.paused,
                    idle: effective_idle,
                    position_s: app.state.position,
                    duration_s: app.state.duration,
                    loop_status: loop_status_from_flags(app.repeat, app.repeat_one),
                    shuffle: app.shuffle,
                    volume: app.state.volume as f64 / 100.0,
                });
                discord.update(
                    app.current_track.as_ref(),
                    app.state.paused,
                    effective_idle,
                    app.state.position,
                    app.state.duration,
                );
            }
            Some(bg) = bg_rx.recv() => {
                app.handle_bg_event(bg);
            }
            maybe_ev = term_events.next() => {
                match maybe_ev {
                    Some(Ok(Event::Key(k))) => {
                        if !app.handle_key(k) {
                            break;
                        }
                    }
                    Some(Ok(Event::Mouse(m))) => {
                        if !app.handle_mouse(m) {
                            break;
                        }
                    }
                    Some(Ok(Event::Resize(_, _))) => {}
                    Some(Err(_)) | None => break,
                    _ => {}
                }
            }
        }
    }

    app.save_session();
    poll_handle.abort();
    mpris_fwd.abort();
    fx_handle.abort();
    discord.clear();
    drop(mpris_watch_tx);
    let _ = tokio::time::timeout(Duration::from_millis(500), mpris_updater).await;

    let stop_player = player.clone();
    let _ = tokio::task::spawn_blocking(move || stop_player.stop()).await;

    let _ = terminal.show_cursor();
    restore_terminal_best_effort();
    cache.clear_all();
    Ok(())
}
