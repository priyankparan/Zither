use crossterm::event::{DisableMouseCapture, EnableMouseCapture, Event, EventStream};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use futures_util::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util_cancel::CancelHandle;
use zither::app::{App, BgEvent, Effect};
use zither::cache::{CacheGuard, CacheManager};
use zither::lyrics::fetch_lyrics;
use zither::mpris::{MprisCommand, MprisService};
use zither::player::MpvController;
use zither::store::LibraryStore;
use zither::ui;
use zither::ytmusic::{open_browser_url, search_tracks, YTMusicClient};

mod tokio_util_cancel {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[derive(Clone, Default)]
    pub struct CancelHandle(Arc<AtomicBool>);

    impl CancelHandle {
        pub fn cancel(&self) {
            self.0.store(true, Ordering::SeqCst);
        }

        pub fn is_cancelled(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
    }
}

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
    let ytm = YTMusicClient::new(store.clone());

    if args.get(1).is_some_and(|a| a == "--help" || a == "-h") {
        println!("Zither - Terminal YouTube Music player\n\nUsage:\n  zither                 Launch TUI\n  zither <query|url>     Launch and search/load playlist immediately\n  zither --search <q>    Launch and search YouTube Music\n  zither auth            Run YouTube Music OAuth setup");
        return;
    }

    if args
        .get(1)
        .is_some_and(|a| a == "auth" || a == "--auth" || a == "login")
    {
        if let Err(err) = ytm.run_cli_oauth().await {
            eprintln!("OAuth error: {err}");
            cache.clear_all();
            std::process::exit(1);
        }
        cache.clear_all();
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
    let mut app = App::new(store.clone(), ytm.is_authenticated(), eff_tx.clone());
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
        app.suggestions_loading = true;
        let _ = eff_tx.send(Effect::FetchSuggestions(seed.id));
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
    if ytm.is_authenticated() {
        app.handle_bg_event(BgEvent::OAuthStatus(String::new()));
        let _ = app.handle_key(crossterm::event::KeyEvent::from(
            crossterm::event::KeyCode::Char('y'),
        ));
        app.status_msg = "Ready — press / to search or ? for help".to_string();
    }

    let oauth_cancel: Arc<Mutex<CancelHandle>> = Arc::new(Mutex::new(CancelHandle::default()));

    // Spawn effect executor loop
    let fx_player = player.clone();
    let fx_store = store.clone();
    let fx_ytm = ytm.clone();
    let fx_bg_tx = bg_tx.clone();
    let fx_cancel = oauth_cancel.clone();
    let fx_handle = tokio::spawn(async move {
        while let Some(eff) = eff_rx.recv().await {
            match eff {
                Effect::Search(query) => {
                    let ytm_c = fx_ytm.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let res = search_tracks(&query, 25, Some(&ytm_c)).await;
                        let _ = tx.send(BgEvent::SearchFinished { query, result: res });
                    });
                }
                Effect::PlayTrack(track) => {
                    let p = fx_player.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        if let Err(e) = p.play_track(&track) {
                            let _ = tx.send(BgEvent::PlayError(e));
                        }
                    });
                }
                Effect::RetryTrack(track) => {
                    let p = fx_player.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        if let Err(e) = p.play_track_fresh(&track) {
                            let _ = tx.send(BgEvent::PlayError(e));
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
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let url = format!("https://www.youtube.com/watch?v={seed_id}&list=RD{seed_id}");
                        let res = search_tracks(&url, 15, None).await;
                        let _ = tx.send(BgEvent::RadioLoaded {
                            seed_id,
                            auto_play,
                            result: res,
                        });
                    });
                }
                Effect::FetchSuggestions(seed_id) => {
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let url = format!("https://www.youtube.com/watch?v={seed_id}&list=RD{seed_id}");
                        let res = search_tracks(&url, 12, None).await;
                        let _ = tx.send(BgEvent::SuggestionsLoaded(res));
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
                Effect::CancelOAuth => {
                    if let Ok(g) = fx_cancel.lock() {
                        g.cancel();
                    }
                }
                Effect::StartOAuth => {
                    let new_cancel = CancelHandle::default();
                    if let Ok(mut g) = fx_cancel.lock() {
                        g.cancel();
                        *g = new_cancel.clone();
                    }
                    let ytm_c = fx_ytm.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let info = match ytm_c.begin_browser_oauth().await {
                            Ok(i) => i,
                            Err(err) => {
                                let lower = err.to_lowercase();
                                if lower.contains("unauthorized_client")
                                    || lower.contains("not enabled")
                                    || lower.contains("invalid")
                                {
                                    let _ = tx.send(BgEvent::OAuthStatus(
                                        "Opening browser for Desktop OAuth...".to_string(),
                                    ));
                                    match ytm_c.run_loopback_oauth().await {
                                        Ok(()) => {
                                            if !new_cancel.is_cancelled() {
                                                let _ = tx.send(BgEvent::OAuthSuccess);
                                            }
                                        }
                                        Err(lerr) => {
                                            if !new_cancel.is_cancelled() {
                                                let _ = tx.send(BgEvent::OAuthError(lerr));
                                            }
                                        }
                                    }
                                    return;
                                }
                                if !new_cancel.is_cancelled() {
                                    let _ = tx.send(BgEvent::OAuthError(err));
                                }
                                return;
                            }
                        };
                        if new_cancel.is_cancelled() {
                            return;
                        }
                        let interval = info.interval;
                        let expires = info.expires_in;
                        let device_code = info.device_code.clone();
                        let _ = tx.send(BgEvent::OAuthCodeReady(info));

                        let deadline =
                            tokio::time::Instant::now() + Duration::from_secs(expires);
                        while !new_cancel.is_cancelled() && tokio::time::Instant::now() < deadline {
                            tokio::time::sleep(Duration::from_secs(interval)).await;
                            if new_cancel.is_cancelled() {
                                return;
                            }
                            match ytm_c.complete_browser_oauth(&device_code).await {
                                Ok(true) => {
                                    let _ = tx.send(BgEvent::OAuthSuccess);
                                    return;
                                }
                                Ok(false) => {}
                                Err(err) => {
                                    if !new_cancel.is_cancelled() {
                                        let _ = tx.send(BgEvent::OAuthError(err));
                                    }
                                    return;
                                }
                            }
                        }
                        if !new_cancel.is_cancelled() {
                            let _ = tx.send(BgEvent::OAuthError(
                                "OAuth code expired — press r to try again".to_string(),
                            ));
                        }
                    });
                }
                Effect::CheckOAuthNow(device_code) => {
                    let ytm_c = fx_ytm.clone();
                    let tx = fx_bg_tx.clone();
                    let cancel_ref = fx_cancel.clone();
                    tokio::spawn(async move {
                        match ytm_c.complete_browser_oauth(&device_code).await {
                            Ok(true) => {
                                if let Ok(g) = cancel_ref.lock() {
                                    g.cancel();
                                }
                                let _ = tx.send(BgEvent::OAuthSuccess);
                            }
                            Ok(false) => {
                                let _ = tx.send(BgEvent::OAuthStatus(
                                    "Still waiting for browser approval...".to_string(),
                                ));
                            }
                            Err(err) => {
                                if let Ok(g) = cancel_ref.lock() {
                                    g.cancel();
                                }
                                let _ = tx.send(BgEvent::OAuthError(err));
                            }
                        }
                    });
                }
                Effect::OpenUrl(url) => {
                    tokio::task::spawn_blocking(move || {
                        open_browser_url(&url);
                    });
                }
                Effect::DisconnectOAuth => {
                    fx_ytm.disconnect();
                }
                Effect::SyncYTMusic { quiet } => {
                    let ytm_c = fx_ytm.clone();
                    let st = fx_store.clone();
                    let tx = fx_bg_tx.clone();
                    tokio::spawn(async move {
                        let res = match ytm_c.sync_all().await {
                            Ok((liked, hist, pls)) => {
                                let lc = liked.len();
                                let hc = hist.len();
                                let pc = pls.len();
                                st.merge_ytmusic_sync(liked, hist, pls);
                                Ok(format!(
                                    "Synced YTMusic: {lc} liked, {hc} history, {pc} playlists"
                                ))
                            }
                            Err(e) => Err(e),
                        };
                        let _ = tx.send(BgEvent::SyncFinished { quiet, result: res });
                    });
                }
                Effect::PushLike { video_id, like } => {
                    let ytm_c = fx_ytm.clone();
                    tokio::spawn(async move {
                        let _ = ytm_c.rate_song(&video_id, like).await;
                    });
                }
                Effect::PushHistory { video_id } => {
                    let ytm_c = fx_ytm.clone();
                    tokio::spawn(async move {
                        let _ = ytm_c.record_history_item(&video_id).await;
                    });
                }
                Effect::RemoteCreatePlaylist { name, desc, tracks } => {
                    let ytm_c = fx_ytm.clone();
                    let st = fx_store.clone();
                    tokio::spawn(async move {
                        let vids: Vec<String> = tracks.into_iter().map(|t| t.id).collect();
                        if let Ok(Some(rid)) = ytm_c.create_playlist(&name, &desc, &vids).await {
                            st.set_playlist_remote_id(&name, &rid);
                        }
                    });
                }
                Effect::RemoteSyncSavedPlaylist {
                    name,
                    remote_id,
                    tracks,
                } => {
                    let ytm_c = fx_ytm.clone();
                    let st = fx_store.clone();
                    tokio::spawn(async move {
                        let vids: Vec<String> = tracks.into_iter().map(|t| t.id).collect();
                        match remote_id {
                            None => {
                                if let Ok(Some(rid)) = ytm_c
                                    .create_playlist(&name, "Saved from Zither", &vids)
                                    .await
                                {
                                    st.set_playlist_remote_id(&name, &rid);
                                }
                            }
                            Some(rid) if !vids.is_empty() => {
                                if let Ok(remote_items) = ytm_c.get_playlist_tracks(&rid, 100).await {
                                    let remote_ids: std::collections::HashSet<String> =
                                        remote_items.into_iter().map(|(t, _)| t.id).collect();
                                    let to_add: Vec<String> =
                                        vids.into_iter().filter(|v| !remote_ids.contains(v)).collect();
                                    if !to_add.is_empty() {
                                        let _ = ytm_c.add_playlist_items(&rid, &to_add).await;
                                    }
                                }
                            }
                            _ => {}
                        }
                    });
                }
                Effect::RemoteDeletePlaylist { remote_id } => {
                    let ytm_c = fx_ytm.clone();
                    tokio::spawn(async move {
                        let _ = ytm_c.delete_playlist(&remote_id).await;
                    });
                }
                Effect::RemoteAddToPlaylist { remote_id, video_ids } => {
                    let ytm_c = fx_ytm.clone();
                    tokio::spawn(async move {
                        let _ = ytm_c.add_playlist_items(&remote_id, &video_ids).await;
                    });
                }
                Effect::RemoteRemoveFromPlaylist {
                    remote_id,
                    video_id,
                } => {
                    let ytm_c = fx_ytm.clone();
                    tokio::spawn(async move {
                        let _ = ytm_c.remove_playlist_item(&remote_id, &video_id).await;
                    });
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

    if let Ok(g) = oauth_cancel.lock() {
        g.cancel();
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
