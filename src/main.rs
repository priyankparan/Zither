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
use tokio::sync::mpsc;
use zither::app::{App, BgEvent, Effect};
use zither::cache::{CacheGuard, CacheManager};
use zither::lyrics::fetch_lyrics;
use zither::mpris::{MprisCommand, MprisService};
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

async fn run_tui(
    cache: CacheManager,
    store: LibraryStore,
    ytm: YTMusicClient,
    initial_query: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let (eff_tx, mut eff_rx) = mpsc::unbounded_channel::<Effect>();
    let (bg_tx, mut bg_rx) = mpsc::unbounded_channel::<BgEvent>();
    let (mpris_tx, mut mpris_rx) = mpsc::unbounded_channel::<MprisCommand>();

    let player = Arc::new(MpvController::new(cache.clone(), None, None));
    let mut app = App::new(store.clone(), eff_tx.clone());
    if app.normalize {
        player.set_normalize(true);
    }
    if let Some(q) = initial_query {
        app.query = q.clone();
        app.start_search(&q);
    } else if let Some(seed) = store
        .history()
        .into_iter()
        .next()
        .or_else(|| store.saved().into_iter().next())
    {
        app.request_suggestions(&seed.id);
    }

    if let Err(err) = {
        let p = player.clone();
        tokio::task::spawn_blocking(move || p.start())
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
    } {
        app.status_msg = format!("{err} (browse/search only)");
    } else if !has_bin_in_path("yt-dlp") {
        app.status_msg = "Missing yt-dlp in PATH — install yt-dlp for audio playback".to_string();
    }

    let mpris = MprisService::start(mpris_tx).await;

    // Spawn effect executor loop
    let fx_player = player.clone();
    let fx_ytm = ytm.clone();
    let fx_bg_tx = bg_tx.clone();
    let fx_handle = tokio::spawn(async move {
        while let Some(eff) = eff_rx.recv().await {
            match eff {
                Effect::Search(query) => {
                    let ytm_c = fx_ytm.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let is_url = query.starts_with("http://") || query.starts_with("https://");
                        if is_url {
                            let res = search_tracks(&query, 25, Some(&ytm_c)).await;
                            let _ = tx.send(BgEvent::SearchFinished {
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
                Effect::PlayTrack { gen, track } => {
                    let p = fx_player.clone();
                    let tx = fx_bg_tx.clone();
                    p.set_active_gen(gen);
                    tokio::task::spawn_blocking(move || match p.play_track_for_gen(gen, &track, false) {
                        Ok(true) => {
                            let _ = tx.send(BgEvent::PlayStarted { gen });
                        }
                        Ok(false) => {}
                        Err(error) => {
                            let _ = tx.send(BgEvent::PlayError { gen, error });
                        }
                    });
                }
                Effect::RetryTrack { gen, track } => {
                    let p = fx_player.clone();
                    let tx = fx_bg_tx.clone();
                    p.set_active_gen(gen);
                    tokio::task::spawn_blocking(move || match p.play_track_for_gen(gen, &track, true) {
                        Ok(true) => {
                            let _ = tx.send(BgEvent::PlayStarted { gen });
                        }
                        Ok(false) => {}
                        Err(error) => {
                            let _ = tx.send(BgEvent::PlayError { gen, error });
                        }
                    });
                }
                Effect::PrefetchTrack(track) => {
                    let p = fx_player.clone();
                    tokio::task::spawn_blocking(move || {
                        let _ = p.resolve_stream_info(&track);
                    });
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
                        let res = fetch_lyrics(&track.artist, &track.title, track.duration).await;
                        let _ = tx.send(BgEvent::LyricsLoaded {
                            track_id: track.id,
                            result: res,
                        });
                    });
                }
                Effect::TogglePause => {
                    let p = fx_player.clone();
                    tokio::task::spawn_blocking(move || p.toggle_pause());
                }
                Effect::Seek(secs) => {
                    let p = fx_player.clone();
                    tokio::task::spawn_blocking(move || p.seek(secs));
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
            };
            let _ = mpris_bg_tx.send(ev);
        }
    });

    // Periodic mpv/system volume polling (120ms)
    let poll_player = player.clone();
    let poll_bg_tx = bg_tx.clone();
    let poll_handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(120));
        loop {
            interval.tick().await;
            let p = poll_player.clone();
            if let Ok(st) = tokio::task::spawn_blocking(move || p.get_state()).await {
                if poll_bg_tx.send(BgEvent::PlaybackTick(st)).is_err() {
                    break;
                }
            }
        }
    });

    let mut term_events = EventStream::new();
    let mut render_tick = tokio::time::interval(Duration::from_millis(120));

    let mut sig_int = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let mut sig_term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut sig_hup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;

    loop {
        terminal.draw(|f| ui::render(f, &mut app))?;

        tokio::select! {
            _ = sig_int.recv() => break,
            _ = sig_term.recv() => break,
            _ = sig_hup.recv() => break,
            _ = render_tick.tick() => {
                app.tick = app.tick.wrapping_add(1);
                let effective_idle = app.state.idle && (app.current_track.is_none() || app.was_playing);
                mpris.update(
                    app.current_track.as_ref(),
                    app.state.paused,
                    effective_idle,
                    app.state.position,
                    app.state.duration,
                ).await;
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

    poll_handle.abort();
    mpris_fwd.abort();
    fx_handle.abort();
    mpris.stop().await;

    let stop_player = player.clone();
    let _ = tokio::task::spawn_blocking(move || stop_player.stop()).await;

    let _ = terminal.show_cursor();
    restore_terminal_best_effort();
    cache.clear_all();
    Ok(())
}
