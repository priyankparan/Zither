use crate::app::{App, HomeRow, HomeRowKind, PlaylistFocus, PromptMode, View};
use crate::lyrics::{active_lyric_index, LyricsData};
use crate::model::{format_time, mix_subtitle, pad_right, sanitize_text, truncate, Track, QUICK_MIXES};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

fn box_block<'a>(title: String, active: bool) -> Block<'a> {
    let border_style = if active {
        Style::default().fg(Color::Reset)
    } else {
        Style::default().add_modifier(Modifier::DIM)
    };
    let title_style = if active {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::BOLD | Modifier::DIM)
    };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style);
    if !title.is_empty() {
        block = block.title(Span::styled(format!(" {title} "), title_style));
    }
    block
}

fn format_volume_slider(volume: u8, muted: bool, volume_mode: bool, bar_w: usize) -> String {
    let vol = volume.min(100);
    let prefix = if volume_mode { "▸ " } else { "" };
    if muted {
        let track = "░".repeat(bar_w);
        return format!("{prefix}MUTE [{track}] {vol:>3}%");
    }
    let track = if vol == 0 {
        "─".repeat(bar_w)
    } else {
        let pos = ((vol as f64 / 100.0) * (bar_w.saturating_sub(1) as f64))
            .round()
            .clamp(0.0, bar_w.saturating_sub(1) as f64) as usize;
        format!(
            "{}●{}",
            "━".repeat(pos),
            "─".repeat(bar_w.saturating_sub(pos + 1))
        )
    };
    format!("{prefix}VOL [{track}] {vol:>3}%")
}

pub fn render(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    if area.height < 10 || area.width < 40 {
        frame.render_widget(
            Paragraph::new("Terminal too small").style(Style::default().add_modifier(Modifier::DIM)),
            area,
        );
        return;
    }

    let footer_h = if area.height >= 11 { 1 } else { 0 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Min(2),
            Constraint::Length(4),
            Constraint::Length(footer_h),
        ])
        .split(area);

    render_header(frame, app, chunks[0]);
    render_search_box(frame, app, chunks[1]);

    app.list_bounds = Some(chunks[2]);
    match app.view {
        View::Home => render_home(frame, app, chunks[2]),
        View::Tracks => render_tracks(frame, app, chunks[2]),
        View::Playlists => render_playlists(frame, app, chunks[2]),
        View::Queue => render_queue(frame, app, chunks[2]),
        View::Lyrics => render_lyrics(frame, app, chunks[2]),
    }

    render_now_playing(frame, app, chunks[3]);
    if footer_h > 0 {
        render_footer(frame, app, chunks[4]);
    }

    if app.show_help {
        render_help_modal(frame, app, area);
    } else if app.oauth_modal_open {
        render_oauth_modal(frame, app, area);
    } else if app.history_modal_open {
        render_history_modal(frame, app, area);
    } else if app.add_picker_open {
        render_add_picker_modal(frame, app, area);
    } else if app.prompt_mode.is_some() {
        render_prompt_modal(frame, app, area);
    }
}

fn footer_hints(app: &App) -> Vec<(&'static str, &'static str)> {
    if app.show_help {
        return vec![("j/k", "scroll"), ("?", "close"), ("Esc", "close")];
    }
    if app.oauth_modal_open {
        if !app.oauth_error.is_empty() {
            return vec![
                ("r", "retry"),
                ("c", "credentials"),
                ("Esc", "close"),
            ];
        }
        if app.oauth_info.is_some() {
            return vec![
                ("b", "browser"),
                ("Enter", "check"),
                ("Esc", "cancel"),
            ];
        }
        if app.oauth_authenticated {
            return vec![
                ("y", "sync"),
                ("l", "re-auth"),
                ("x", "disconnect"),
                ("Esc", "close"),
            ];
        }
        return vec![("Esc", "cancel")];
    }
    if app.history_modal_open {
        return vec![
            ("Enter", "run"),
            ("↑/↓", "select"),
            ("Ctrl+D", "delete"),
            ("Esc", "close"),
        ];
    }
    if app.add_picker_open {
        return vec![("j/k", "move"), ("Enter", "add"), ("Esc", "cancel")];
    }
    if app.prompt_mode.is_some() {
        return vec![("Enter", "confirm"), ("Ctrl+U", "clear"), ("Esc", "cancel")];
    }
    if app.input_mode {
        return vec![
            ("Enter", "search"),
            ("↑/↓", "history"),
            ("Ctrl+R", "query log"),
            ("Ctrl+U", "clear"),
            ("Esc", "cancel"),
        ];
    }
    if app.volume_mode {
        return vec![
            ("←/→", "vol ±5%"),
            ("0-9", "preset"),
            ("m", "mute"),
            ("Space", "play/pause"),
            ("Esc", "done"),
        ];
    }

    match app.view {
        View::Home => vec![
            ("?", "help"),
            ("/", "search"),
            ("Enter", "play"),
            ("1-5", "mix"),
            ("b", "save"),
            ("e", "queue"),
            ("R", "history"),
            ("Q", "queue"),
            ("P", "playlists"),
            ("q", "quit"),
        ],
        View::Tracks => vec![
            ("?", "help"),
            ("/", "search"),
            ("Enter", "play"),
            ("e/E", "queue/next"),
            ("b", "save"),
            ("a", "add playlist"),
            ("Q", "queue"),
            ("P", "playlists"),
            ("H", "home"),
            ("q", "quit"),
        ],
        View::Queue => vec![
            ("?", "help"),
            ("/", "search"),
            ("d", "delete"),
            ("K/J", "reorder"),
            ("C", "clear"),
            ("Enter", "play"),
            ("S", "save"),
            ("t", "tracks"),
            ("H", "home"),
            ("q", "quit"),
        ],
        View::Playlists => vec![
            ("?", "help"),
            ("/", "search"),
            ("d", "delete"),
            ("c", "create"),
            ("Enter", "play"),
            ("Tab", "pane"),
            ("a", "add"),
            ("Q", "queue"),
            ("H", "home"),
            ("q", "quit"),
        ],
        View::Lyrics => vec![
            ("?", "help"),
            ("Space", "pause"),
            ("n/p", "next/prev"),
            ("←/→", "seek"),
            ("A", "radio"),
            ("L", "close"),
            ("H", "home"),
            ("q", "quit"),
        ],
    }
}

fn render_footer(frame: &mut Frame, app: &App, area: Rect) {
    let max_w = area.width as usize;
    if max_w < 10 {
        return;
    }

    let hints = footer_hints(app);
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1usize;

    for (idx, (key, label)) in hints.into_iter().enumerate() {
        let sep = if idx == 0 { "" } else { " · " };
        let needed = sep.chars().count() + key.chars().count() + 1 + label.chars().count();
        if used + needed > max_w.saturating_sub(1) {
            break;
        }
        if !sep.is_empty() {
            spans.push(Span::styled(sep, Style::default().add_modifier(Modifier::DIM)));
        }
        spans.push(Span::styled(
            key,
            Style::default().add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {label}"),
            Style::default().add_modifier(Modifier::DIM),
        ));
        used += needed;
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_header(frame: &mut Frame, app: &mut App, area: Rect) {
    let spinner = if app.searching {
        SPINNER[app.tick % SPINNER.len()]
    } else {
        "♪"
    };
    let mut left_hdr = format!(" {spinner}  Zither");
    if let Some(pl_name) = &app.active_playlist_name {
        left_hdr.push_str(&format!("  [{}]", sanitize_text(pl_name)));
    }

    let mut flags = vec![app.view.as_upper()];
    if app.shuffle {
        flags.push("SHUF");
    }
    if app.repeat {
        flags.push("REP");
    }
    if app.radio {
        flags.push("RADIO");
    }
    if app.normalize {
        flags.push("NORM");
    }
    if app.state.muted {
        flags.push("MUTE");
    }
    if app.state.system_synced {
        flags.push("SYS");
    }
    if app.volume_mode {
        flags.push("VOL");
    }
    if app.syncing {
        flags.push("SYNC");
    } else if app.oauth_authenticated {
        flags.push("YTM");
    }

    let help_btn = "[ ? Help ]";
    let status_s = format!("[{}] ", flags.join(" · "));

    let w = area.width as usize;
    let btn_w = help_btn.chars().count();
    let btn_x = w.saturating_sub(btn_w + 1);
    let status_w = status_s.chars().count();
    let status_x = btn_x.saturating_sub(status_w);

    app.help_btn_bounds = Some(Rect {
        x: area.x + btn_x as u16,
        y: area.y,
        width: btn_w as u16,
        height: 1,
    });

    let left_clipped = truncate(&left_hdr, status_x.saturating_sub(1));
    let mut spans = vec![Span::styled(
        left_clipped.clone(),
        Style::default().add_modifier(Modifier::BOLD),
    )];

    let used_left = left_clipped.chars().count();
    if status_x > used_left {
        spans.push(Span::raw(" ".repeat(status_x - used_left)));
        spans.push(Span::styled(
            status_s,
            Style::default().add_modifier(Modifier::DIM),
        ));
    } else {
        let gap = btn_x.saturating_sub(used_left);
        if gap > 0 {
            spans.push(Span::raw(" ".repeat(gap)));
        }
    }

    let btn_style = if app.show_help {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::BOLD)
    };
    spans.push(Span::styled(help_btn, btn_style));

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_search_box(frame: &mut Frame, app: &App, area: Rect) {
    let block = box_block("Search".to_string(), app.input_mode);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let clean_query = sanitize_text(&app.query);
    let (prompt, style) = if app.input_mode {
        (
            format!(" ›  {clean_query}▏"),
            Style::default().fg(Color::Reset),
        )
    } else if clean_query.is_empty() {
        (
            " ›  Search YouTube Music or paste URL...".to_string(),
            Style::default().add_modifier(Modifier::DIM),
        )
    } else {
        (
            format!(" ›  {clean_query}"),
            Style::default().add_modifier(Modifier::DIM),
        )
    };
    frame.render_widget(
        Paragraph::new(truncate(&prompt, inner.width as usize)).style(style),
        inner,
    );
}

fn render_lyrics(frame: &mut Frame, app: &App, area: Rect) {
    let title = match &app.current_track {
        Some(t) => format!(
            "Lyrics · {} — {}",
            truncate(&t.title, 28),
            truncate(&t.artist, 20)
        ),
        None => "Lyrics".to_string(),
    };
    let block = box_block(title, true);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width < 10 {
        return;
    }

    let mut lines: Vec<Line> = Vec::new();
    if app.current_track.is_none() {
        lines.push(Line::from(Span::styled(
            "  Play a track to load synced lyrics.",
            Style::default().add_modifier(Modifier::DIM),
        )));
    } else if app.lyrics_loading {
        lines.push(Line::from(Span::styled(
            "  Fetching lyrics...",
            Style::default().add_modifier(Modifier::DIM),
        )));
    } else if let Some(err) = &app.lyrics_error {
        lines.push(Line::from(Span::styled(
            format!("  {err}"),
            Style::default().add_modifier(Modifier::DIM),
        )));
    } else {
        match &app.lyrics_data {
            Some(LyricsData::Synced(items)) => {
                let active = active_lyric_index(items, app.state.position);
                let h = inner.height as usize;
                let center = active.unwrap_or(0);
                let start = center.saturating_sub(h / 2);
                let end = (start + h).min(items.len());
                for (i, item) in items[start..end].iter().enumerate() {
                    let real_idx = start + i;
                    let is_cur = active == Some(real_idx);
                    let text = if item.text.is_empty() { "♪" } else { &item.text };
                    let prefix = if is_cur { "▸ " } else { "  " };
                    let style = if is_cur {
                        Style::default().add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().add_modifier(Modifier::DIM)
                    };
                    lines.push(Line::from(Span::styled(
                        truncate(&format!("{prefix}{text}"), inner.width as usize),
                        style,
                    )));
                }
            }
            Some(LyricsData::Plain(items)) => {
                for item in items.iter().take(inner.height as usize) {
                    lines.push(Line::from(Span::raw(truncate(
                        &format!("  {item}"),
                        inner.width as usize,
                    ))));
                }
            }
            Some(LyricsData::NotFound) | None => {
                lines.push(Line::from(Span::styled(
                    "  No lyrics found for this track.",
                    Style::default().add_modifier(Modifier::DIM),
                )));
            }
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_home(frame: &mut Frame, app: &mut App, area: Rect) {
    let mut rows = app.home_rows();
    app.snap_home_selection(&rows);

    if area.width >= 74 && area.height >= 12 {
        render_home_wide(frame, app, area, &rows);
        return;
    }

    let block = box_block("Home".to_string(), true);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let inner_h = inner.height as usize;
    let inner_w = inner.width.saturating_sub(2) as usize;
    if inner_h == 0 {
        return;
    }

    if app.selected < app.scroll {
        app.scroll = app.selected;
    } else if app.selected >= app.scroll + inner_h {
        app.scroll = app.selected + 1 - inner_h;
    }

    let mut lines = Vec::with_capacity(inner_h);
    for (idx, row) in rows.drain(..).enumerate().skip(app.scroll).take(inner_h) {
        let is_sel = idx == app.selected;
        match row.kind {
            HomeRowKind::Header => {
                lines.push(Line::from(Span::styled(
                    truncate(&format!(" ── {}", row.label), inner_w),
                    Style::default().add_modifier(Modifier::BOLD | Modifier::DIM),
                )));
            }
            HomeRowKind::Mix => {
                let prefix = if is_sel { " ▸ " } else { "   " };
                let style = if is_sel {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                lines.push(Line::from(Span::styled(
                    truncate(&format!("{prefix}{idx}. {}", sanitize_text(&row.label)), inner_w),
                    style,
                )));
            }
            HomeRowKind::Track => {
                if let Some(t) = row.track {
                    let line = format_track_line(
                        &t,
                        is_sel,
                        false,
                        app.store.is_saved(&t.id),
                        false,
                        inner_w,
                    );
                    let style = if is_sel {
                        Style::default().add_modifier(Modifier::REVERSED)
                    } else {
                        Style::default()
                    };
                    lines.push(Line::from(Span::styled(format!(" {line}"), style)));
                }
            }
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_home_wide(frame: &mut Frame, app: &App, area: Rect, rows: &[HomeRow]) {
    let left_w = ((area.width as usize * 42) / 100).clamp(32, 46) as u16;
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(left_w),
            Constraint::Length(1),
            Constraint::Min(10),
        ])
        .split(area);

    let left_area = cols[0];
    let right_area = cols[2];

    let hero_h = if area.height >= 14 { 4 } else { 0 };
    let left_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(hero_h), Constraint::Min(4)])
        .split(left_area);

    if hero_h > 0 {
        let block = box_block("Home".to_string(), false);
        let inner = block.inner(left_rows[0]);
        frame.render_widget(block, left_rows[0]);
        let iw = inner.width.saturating_sub(2) as usize;
        let badge = if app.oauth_authenticated {
            "YTM Connected"
        } else {
            "Local"
        };
        let mut line1_spans = vec![Span::styled(
            format!(" {}", truncate("♪ Zither", iw)),
            Style::default().add_modifier(Modifier::BOLD),
        )];
        if iw > badge.len() + 12 {
            let pad = iw.saturating_sub("♪ Zither".chars().count() + badge.len());
            line1_spans.push(Span::raw(" ".repeat(pad)));
            line1_spans.push(Span::styled(
                badge,
                Style::default().add_modifier(Modifier::DIM),
            ));
        }
        let (saved_cnt, pl_cnt, hist_cnt) = app.store.counts();
        let stats = format!(" {saved_cnt} saved  ·  {pl_cnt} playlists  ·  {hist_cnt} played");
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(line1_spans),
                Line::from(Span::styled(
                    truncate(&stats, iw + 1),
                    Style::default().add_modifier(Modifier::DIM),
                )),
            ]),
            inner,
        );
    }

    let mix_items: Vec<(usize, &HomeRow)> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.kind == HomeRowKind::Mix)
        .collect();
    let mix_focused = mix_items.iter().any(|(idx, _)| *idx == app.selected);
    let mix_block = box_block("Quick Mixes".to_string(), mix_focused);
    let mix_inner = mix_block.inner(left_rows[1]);
    frame.render_widget(mix_block, left_rows[1]);
    let two_line = (mix_inner.height as usize) >= mix_items.len() * 2;
    let mw = mix_inner.width.saturating_sub(2) as usize;
    let mut mix_lines = Vec::new();
    for (num, (idx, row)) in mix_items.iter().enumerate() {
        let is_sel = *idx == app.selected;
        let prefix = if is_sel { " ▸ " } else { "   " };
        let style = if is_sel {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        };
        mix_lines.push(Line::from(Span::styled(
            truncate(&format!("{prefix}{}. {}", num + 1, row.label), mw + 1),
            style,
        )));
        if two_line {
            let sub = mix_subtitle(&row.label);
            let sub_text = if sub.is_empty() { &row.mix_query } else { sub };
            mix_lines.push(Line::from(Span::styled(
                truncate(&format!("      {sub_text}"), mw + 1),
                Style::default().add_modifier(Modifier::DIM),
            )));
        }
    }
    frame.render_widget(Paragraph::new(mix_lines), mix_inner);

    let saved_count = app.store.saved().len();
    let hist_count = app.store.history().len();
    let saved_limit = saved_count.min(10);
    let saved_start = 1 + QUICK_MIXES.len() + if saved_count > 0 { 1 } else { 0 };
    let saved_items: Vec<(usize, &Track)> = (0..saved_limit)
        .filter_map(|off| {
            let idx = saved_start + off;
            rows.get(idx).and_then(|r| r.track.as_ref().map(|t| (idx, t)))
        })
        .collect();

    let hist_start = saved_start + saved_limit + if hist_count > 0 { 1 } else { 0 };
    let hist_items: Vec<(usize, &Track)> = (0..hist_count.min(10))
        .filter_map(|off| {
            let idx = hist_start + off;
            rows.get(idx).and_then(|r| r.track.as_ref().map(|t| (idx, t)))
        })
        .collect();

    let saved_h = (right_area.height / 2).max(5);
    let right_panes = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(saved_h), Constraint::Min(4)])
        .split(right_area);

    render_home_track_panel(
        frame,
        app,
        right_panes[0],
        format!("★ Saved ({saved_count})"),
        &saved_items,
        "No saved tracks",
        "Press b on a track to save it",
        true,
    );
    render_home_track_panel(
        frame,
        app,
        right_panes[1],
        format!("↻ Recent ({hist_count})"),
        &hist_items,
        "No recent tracks",
        "Pick a mix or search to start listening",
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_home_track_panel(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    title: String,
    items: &[(usize, &Track)],
    empty_title: &str,
    empty_hint: &str,
    is_saved_panel: bool,
) {
    let has_focus = items.iter().any(|(idx, _)| *idx == app.selected);
    let block = box_block(title, has_focus);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let inner_h = inner.height as usize;
    let inner_w = inner.width.saturating_sub(2) as usize;
    if inner_h == 0 || inner_w < 6 {
        return;
    }

    if items.is_empty() {
        let pad_top = inner_h.saturating_sub(2) / 2;
        let mut lines = vec![Line::raw(""); pad_top];
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate(empty_title, inner_w)),
            Style::default().add_modifier(Modifier::DIM | Modifier::BOLD),
        )));
        if inner_h >= 2 {
            lines.push(Line::from(Span::styled(
                format!(" {}", truncate(empty_hint, inner_w)),
                Style::default().add_modifier(Modifier::DIM),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    }

    let sel_pos = items
        .iter()
        .position(|(idx, _)| *idx == app.selected)
        .unwrap_or(0);
    let scroll = if sel_pos >= inner_h {
        sel_pos + 1 - inner_h
    } else {
        0
    };

    let mut lines = Vec::with_capacity(inner_h);
    for (idx, t) in items.iter().skip(scroll).take(inner_h) {
        let is_sel = *idx == app.selected;
        let is_cur = app.current_track.as_ref().is_some_and(|c| c.id == t.id);
        let star = is_saved_panel || app.store.is_saved(&t.id);
        let line = format_track_line(t, is_sel, is_cur, star, true, inner_w);
        let style = if is_sel {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else if is_cur {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        lines.push(Line::from(Span::styled(format!(" {line}"), style)));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_tracks(frame: &mut Frame, app: &mut App, area: Rect) {
    let block = box_block("Tracks".to_string(), false);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let inner_h = inner.height as usize;
    let inner_w = inner.width.saturating_sub(2) as usize;
    if inner_h == 0 {
        return;
    }

    if app.tracks.is_empty() {
        app.selected = 0;
        app.scroll = 0;
        let hint = if app.searching {
            "Searching..."
        } else {
            &app.status_msg
        };
        frame.render_widget(
            Paragraph::new(format!(" {}", truncate(&sanitize_text(hint), inner_w)))
                .style(Style::default().add_modifier(Modifier::DIM)),
            inner,
        );
        return;
    }

    app.selected = app.selected.min(app.tracks.len() - 1);
    if app.selected < app.scroll {
        app.scroll = app.selected;
    } else if app.selected >= app.scroll + inner_h {
        app.scroll = app.selected + 1 - inner_h;
    }

    let mut lines = Vec::with_capacity(inner_h);
    for (idx, t) in app.tracks.iter().enumerate().skip(app.scroll).take(inner_h) {
        let is_sel = idx == app.selected;
        let is_cur = app.current_track.as_ref().is_some_and(|c| c.id == t.id);
        let star = app.store.is_saved(&t.id);
        let line = format_track_line(t, is_sel, is_cur, star, false, inner_w);
        let style = if is_sel {
            Style::default().add_modifier(Modifier::REVERSED)
        } else if is_cur {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        lines.push(Line::from(Span::styled(format!(" {line}"), style)));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_queue(frame: &mut Frame, app: &mut App, area: Rect) {
    let title = if app.queue.is_empty() {
        "Track Queue".to_string()
    } else {
        format!(
            "Track Queue ({} tracks · {} upcoming)",
            app.queue.len(),
            app.upcoming_count()
        )
    };
    let block = box_block(title, true);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let inner_h = inner.height as usize;
    let inner_w = inner.width.saturating_sub(2) as usize;
    if inner_h == 0 || inner_w < 8 {
        return;
    }

    if app.queue.is_empty() {
        app.queue_idx = 0;
        app.queue_scroll = 0;
        let pad_top = inner_h.saturating_sub(2) / 2;
        let mut lines = vec![Line::raw(""); pad_top];
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate("Playback queue is empty", inner_w)),
            Style::default().add_modifier(Modifier::BOLD | Modifier::DIM),
        )));
        if inner_h >= 2 {
            lines.push(Line::from(Span::styled(
                format!(
                    " {}",
                    truncate("Press e on any track to queue it, or Enter to play", inner_w)
                ),
                Style::default().add_modifier(Modifier::DIM),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    }

    app.queue_idx = app.queue_idx.min(app.queue.len() - 1);
    let show_footer = inner_h >= 4;
    let list_h = if show_footer { inner_h - 1 } else { inner_h };

    if app.queue_idx < app.queue_scroll {
        app.queue_scroll = app.queue_idx;
    } else if app.queue_idx >= app.queue_scroll + list_h {
        app.queue_scroll = app.queue_idx + 1 - list_h;
    }

    let mut lines = Vec::with_capacity(inner_h);
    let num_w = app.queue.len().to_string().len().max(2);
    for (idx, t) in app.queue.iter().enumerate().skip(app.queue_scroll).take(list_h) {
        let is_sel = idx == app.queue_idx;
        let is_cur = app.current_index == Some(idx);
        let is_past = app.current_index.is_some_and(|cur| idx < cur);
        let star = if app.store.is_saved(&t.id) { "★ " } else { "  " };
        let prefix = if is_cur {
            "▶ "
        } else if is_sel {
            "▸ "
        } else {
            "  "
        };
        let slot_tag = if is_cur { "NOW " } else { "    " };
        let dur_w = 7;
        let art_w = (inner_w / 4).clamp(10, 22);
        let meta_prefix_w = 2 + num_w + 2 + slot_tag.len() + 2;
        let title_w = inner_w.saturating_sub(meta_prefix_w + dur_w + art_w + 4).max(8);
        let dur_str = t.duration_str();
        let clean_title = sanitize_text(&t.title);
        let clean_artist = sanitize_text(&t.artist);
        let row_text = truncate(
            &format!(
                "{prefix}{:>num_w$}. {slot_tag}{star}{}  {}  {:>5}",
                idx + 1,
                pad_right(&clean_title, title_w),
                pad_right(&clean_artist, art_w),
                dur_str
            ),
            inner_w,
        );
        let style = if is_sel {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else if is_cur {
            Style::default().add_modifier(Modifier::BOLD)
        } else if is_past {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default()
        };
        lines.push(Line::from(Span::styled(format!(" {row_text}"), style)));
    }

    if show_footer {
        while lines.len() < list_h {
            lines.push(Line::raw(""));
        }
        lines.push(Line::from(Span::styled(
            format!(
                " {}",
                truncate(
                    "K/J reorder · d remove · C clear upcoming · Enter play · S save",
                    inner_w
                )
            ),
            Style::default().add_modifier(Modifier::DIM),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_playlists(frame: &mut Frame, app: &mut App, area: Rect) {
    let current_pl = app.current_playlist();
    app.playlist_list_bounds = None;
    app.playlist_tracks_bounds = None;
    if area.width >= 70 {
        let left_w = ((area.width as usize * 36) / 100).clamp(26, 38) as u16;
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(left_w),
                Constraint::Length(1),
                Constraint::Min(10),
            ])
            .split(area);
        app.playlist_list_bounds = Some(cols[0]);
        app.playlist_tracks_bounds = Some(cols[2]);
        render_playlists_list_pane(
            frame,
            app,
            cols[0],
            app.playlist_focus == PlaylistFocus::List,
        );
        render_playlist_tracks_pane(
            frame,
            app,
            cols[2],
            current_pl.as_ref(),
            app.playlist_focus == PlaylistFocus::Tracks,
        );
    } else if app.playlist_focus == PlaylistFocus::Tracks && current_pl.is_some() {
        app.playlist_tracks_bounds = Some(area);
        render_playlist_tracks_pane(frame, app, area, current_pl.as_ref(), true);
    } else {
        app.playlist_list_bounds = Some(area);
        render_playlists_list_pane(frame, app, area, true);
    }
}

fn render_playlists_list_pane(frame: &mut Frame, app: &mut App, area: Rect, active: bool) {
    let playlists = app.store.playlists();
    let block = box_block(format!("Playlists ({})", playlists.len()), active);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let inner_h = inner.height as usize;
    let inner_w = inner.width.saturating_sub(2) as usize;
    if inner_h == 0 {
        return;
    }

    if playlists.is_empty() {
        let pad_top = inner_h.saturating_sub(2) / 2;
        let mut lines = vec![Line::raw(""); pad_top];
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate("No playlists yet", inner_w)),
            Style::default().add_modifier(Modifier::BOLD | Modifier::DIM),
        )));
        if inner_h >= 2 {
            lines.push(Line::from(Span::styled(
                format!(" {}", truncate("Press c to create one", inner_w)),
                Style::default().add_modifier(Modifier::DIM),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    }

    app.playlist_idx = app.playlist_idx.min(playlists.len() - 1);
    let scroll = if app.playlist_idx >= inner_h {
        app.playlist_idx + 1 - inner_h
    } else {
        0
    };

    let mut lines = Vec::with_capacity(inner_h);
    for (idx, pl) in playlists.iter().enumerate().skip(scroll).take(inner_h) {
        let is_sel = idx == app.playlist_idx;
        let is_active = app.active_playlist_name.as_deref() == Some(&pl.name);
        let prefix = if is_sel { "▸ " } else { "  " };
        let badge = if is_active { "● " } else { "  " };
        let count_s = format!("({})", pl.tracks.len());
        let name_w = inner_w.saturating_sub(count_s.len() + 5).max(6);
        let line = format!(
            " {prefix}{badge}{} {count_s}",
            pad_right(&sanitize_text(&pl.name), name_w)
        );
        let style = if is_sel && active {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else if is_sel || is_active {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        lines.push(Line::from(Span::styled(truncate(&line, inner_w + 1), style)));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_playlist_tracks_pane(
    frame: &mut Frame,
    app: &mut App,
    area: Rect,
    pl: Option<&crate::model::Playlist>,
    active: bool,
) {
    let Some(pl) = pl else {
        let block = box_block("Playlist Tracks".to_string(), active);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new(" No playlist selected").style(Style::default().add_modifier(Modifier::DIM)),
            inner,
        );
        return;
    };

    let block = box_block(
        format!("{} ({})", sanitize_text(&pl.name), pl.tracks.len()),
        active,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let inner_h = inner.height as usize;
    let inner_w = inner.width.saturating_sub(2) as usize;
    if inner_h == 0 {
        return;
    }

    if pl.tracks.is_empty() {
        let pad_top = inner_h.saturating_sub(2) / 2;
        let mut lines = vec![Line::raw(""); pad_top];
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate("Playlist is empty", inner_w)),
            Style::default().add_modifier(Modifier::BOLD | Modifier::DIM),
        )));
        if inner_h >= 2 {
            lines.push(Line::from(Span::styled(
                format!(" {}", truncate("Press a on any track to add it here", inner_w)),
                Style::default().add_modifier(Modifier::DIM),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    }

    app.playlist_track_idx = app.playlist_track_idx.min(pl.tracks.len() - 1);
    let scroll = if app.playlist_track_idx >= inner_h {
        app.playlist_track_idx + 1 - inner_h
    } else {
        0
    };

    let mut lines = Vec::with_capacity(inner_h);
    for (idx, t) in pl.tracks.iter().enumerate().skip(scroll).take(inner_h) {
        let is_sel = idx == app.playlist_track_idx;
        let is_cur = app.current_track.as_ref().is_some_and(|c| c.id == t.id);
        let star = app.store.is_saved(&t.id);
        let line = format_track_line(t, is_sel, is_cur, star, false, inner_w);
        let style = if is_sel && active {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else if is_cur || is_sel {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        lines.push(Line::from(Span::styled(format!(" {line}"), style)));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn format_track_line(
    track: &Track,
    is_sel: bool,
    is_cur: bool,
    is_saved: bool,
    compact: bool,
    inner_w: usize,
) -> String {
    let dur_w = if compact { 6 } else { 7 };
    let art_w = if compact {
        (inner_w / 4).clamp(8, 20)
    } else {
        (inner_w / 4).clamp(12, 24)
    };
    let title_w = inner_w.saturating_sub(dur_w + art_w + 8).max(8);
    let star = if is_saved { "★ " } else { "  " };
    let prefix = if is_cur {
        "▶ "
    } else if is_sel {
        "▸ "
    } else {
        "  "
    };
    let dur_str = track.duration_str();
    let pad_dur = dur_w.saturating_sub(if compact { 1 } else { 2 });
    let clean_title = sanitize_text(&track.title);
    let clean_artist = sanitize_text(&track.artist);
    truncate(
        &format!(
            "{prefix}{star}{}  {}  {:>pad_dur$}",
            pad_right(&clean_title, title_w),
            pad_right(&clean_artist, art_w),
            dur_str
        ),
        inner_w,
    )
}

fn render_now_playing(frame: &mut Frame, app: &mut App, area: Rect) {
    let title = if app.volume_mode {
        "Now Playing · Volume"
    } else {
        "Now Playing"
    };
    let block = box_block(
        title.to_string(),
        app.current_track.is_some() || app.volume_mode,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.progress_bounds = None;

    let iw = inner.width.saturating_sub(2) as usize;
    let vol_s = format_volume_slider(
        app.state.volume,
        app.state.muted,
        app.volume_mode,
        if area.width >= 68 { 10 } else { 6 },
    );
    let vol_style = if app.volume_mode {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else if app.state.muted {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };

    if let Some(track) = &app.current_track {
        let icon = if app.state.paused { "⏸" } else { "▶" };
        let np_line = format!(
            " {icon} {} — {}",
            sanitize_text(&track.title),
            sanitize_text(&track.artist)
        );
        let pos_s = format_time(app.state.position);
        let total_dur = if app.state.duration > 0.0 {
            app.state.duration
        } else {
            track.duration.unwrap_or(0) as f64
        };
        let dur_s = format_time(total_dur);
        let vol_len = vol_s.chars().count();
        let bar_w = iw
            .saturating_sub(pos_s.len() + dur_s.len() + vol_len + 8)
            .max(6);
        let ratio = if app.state.duration.is_finite()
            && app.state.position.is_finite()
            && app.state.duration > 0.0
        {
            (app.state.position / app.state.duration).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let filled = ((bar_w as f64) * ratio) as usize;
        let bar = format!("{}{}", "━".repeat(filled), "─".repeat(bar_w - filled));
        if inner.height >= 2 && bar_w > 0 {
            let bar_x = inner.x + (format!(" {pos_s} ").chars().count() as u16);
            app.progress_bounds = Some(Rect::new(bar_x, inner.y + 1, bar_w as u16, 1));
        }
        let prog_prefix = format!(" {pos_s} {bar} {dur_s}");
        let max_prog = iw.saturating_sub(vol_len + 2);
        let clipped_prog = truncate(&prog_prefix, max_prog);
        let gap = (iw + 1).saturating_sub(clipped_prog.chars().count() + vol_len);
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    truncate(&np_line, iw + 1),
                    Style::default().add_modifier(Modifier::BOLD),
                )),
                Line::from(vec![
                    Span::raw(clipped_prog),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(vol_s, vol_style),
                ]),
            ]),
            inner,
        );
    } else {
        let vol_len = vol_s.chars().count();
        let avail_status = iw.saturating_sub(vol_len + 3).max(10);
        let clipped_status = format!(" {}", truncate(&sanitize_text(&app.status_msg), avail_status));
        let gap = (iw + 1).saturating_sub(clipped_status.chars().count() + vol_len);
        let mut lines = vec![Line::from(vec![
            Span::styled(clipped_status, Style::default().add_modifier(Modifier::DIM)),
            Span::raw(" ".repeat(gap)),
            Span::styled(vol_s, vol_style),
        ])];
        if app.volume_mode {
            lines.push(Line::from(Span::styled(
                format!(
                    " {}",
                    truncate("←/→ adjust · 0-9 preset · m mute · Esc done", iw)
                ),
                Style::default().add_modifier(Modifier::DIM),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

fn centered_rect(mw: u16, mh: u16, area: Rect) -> Rect {
    let w = mw.min(area.width.saturating_sub(2));
    let h = mh.min(area.height.saturating_sub(2));
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

fn render_prompt_modal(frame: &mut Frame, app: &App, area: Rect) {
    let Some(mode) = app.prompt_mode else {
        return;
    };
    let q_len = if !app.queue.is_empty() {
        app.queue.len()
    } else {
        app.tracks.len()
    };
    let title = match mode {
        PromptMode::CreatePlaylist => "Create New Playlist".to_string(),
        PromptMode::SaveQueue => format!("Save Queue ({q_len} tracks) as Playlist"),
        PromptMode::AddNewPlaylist => "New Playlist Name".to_string(),
        PromptMode::OAuthClientId => "YouTube Music OAuth · Client ID".to_string(),
        PromptMode::OAuthClientSecret => "YouTube Music OAuth · Client Secret".to_string(),
    };
    let label = match mode {
        PromptMode::OAuthClientId => "Google Cloud OAuth Client ID (TVs & Limited Input):",
        PromptMode::OAuthClientSecret => "Google Cloud OAuth Client Secret:",
        _ => "Name:",
    };
    let is_secret = mode == PromptMode::OAuthClientSecret;
    let display_val = if is_secret {
        "•".repeat(app.prompt_text.chars().count())
    } else {
        sanitize_text(&app.prompt_text)
    };
    let mw = area.width.saturating_sub(6).clamp(36, 62);
    if area.height < 8 || mw < 28 {
        return;
    }
    let modal = centered_rect(mw, 6, area);
    frame.render_widget(Clear, modal);
    let block = box_block(title, true);
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    let iw = inner.width.saturating_sub(2) as usize;
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                format!(" {}", truncate(label, iw)),
                Style::default().add_modifier(Modifier::DIM),
            )),
            Line::from(Span::styled(
                format!(" {}", truncate(&format!("› {display_val}▏"), iw)),
                Style::default().add_modifier(Modifier::BOLD),
            )),
            Line::raw(""),
            Line::from(Span::styled(
                format!(
                    " {}",
                    truncate("Enter confirm · Ctrl+U clear · Esc cancel", iw)
                ),
                Style::default().add_modifier(Modifier::DIM),
            )),
        ]),
        inner,
    );
}

fn render_oauth_modal(frame: &mut Frame, app: &App, area: Rect) {
    let mw = area.width.saturating_sub(6).clamp(44, 66);
    let mh = area.height.saturating_sub(2).min(11);
    if mh < 8 || mw < 34 {
        return;
    }
    let modal = centered_rect(mw, mh, area);
    frame.render_widget(Clear, modal);
    let block = box_block("YouTube Music · OAuth & Sync".to_string(), true);
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    let iw = inner.width.saturating_sub(2) as usize;

    let mut lines = Vec::new();
    let footer;
    if !app.oauth_error.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate(&format!("Error: {}", sanitize_text(&app.oauth_error)), iw)),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate("Tip: Enable YouTube Data API v3 (TV & Limited Input client)", iw)),
            Style::default().add_modifier(Modifier::DIM),
        )));
        footer = "r retry · c edit credentials · Esc close";
    } else if let Some(info) = &app.oauth_info {
        let spinner = SPINNER[app.tick % SPINNER.len()];
        let headline = if info.browser_opened {
            "Browser opened — sign in & approve access:"
        } else {
            "Open this URL in your browser and sign in:"
        };
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate(headline, iw)),
            Style::default().add_modifier(Modifier::DIM),
        )));
        lines.push(Line::raw(""));
        lines.push(Line::from(format!(
            " {}",
            truncate(&format!("URL:   {}", info.verification_url), iw)
        )));
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate(&format!("Code:  {}", info.user_code), iw)),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate(&format!("{spinner} {}", app.oauth_status), iw)),
            Style::default().add_modifier(Modifier::DIM),
        )));
        footer = "b open browser · Enter check now · Esc cancel";
    } else if app.oauth_authenticated {
        let (saved_cnt, pl_cnt, hist_cnt) = app.store.counts();
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate("Status: Connected to YouTube Music (OAuth)", iw)),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::raw(""));
        lines.push(Line::from(format!(
            " {}",
            truncate(
                &format!("Synced: {saved_cnt} liked · {hist_cnt} history · {pl_cnt} playlists"),
                iw,
            )
        )));
        footer = "y sync now · l re-auth browser · x disconnect · Esc close";
    } else {
        if app.oauth_status.is_empty() {
            lines.push(Line::from(Span::styled(
                format!(" {}", truncate("Connect using your signed-in browser (local only):", iw)),
                Style::default().add_modifier(Modifier::DIM),
            )));
            lines.push(Line::raw(""));
            lines.push(Line::from(format!(" {}", truncate("1  Brave", iw))));
            lines.push(Line::from(format!(" {}", truncate("2  Firefox", iw))));
            lines.push(Line::from(format!(" {}", truncate("3  Chromium", iw))));
            lines.push(Line::from(Span::styled(
                format!(" {}", truncate("o  Google Cloud OAuth (Client ID)", iw)),
                Style::default().add_modifier(Modifier::DIM),
            )));
            footer = "1/2/3 import browser · o OAuth · Esc cancel";
        } else {
            let spinner = SPINNER[app.tick % SPINNER.len()];
            lines.push(Line::raw(""));
            lines.push(Line::raw(""));
            lines.push(Line::from(format!(
                " {}",
                truncate(&format!("{spinner} {}", app.oauth_status), iw)
            )));
            footer = "Esc cancel";
        }
    }

    while lines.len() < inner.height.saturating_sub(1) as usize {
        lines.push(Line::raw(""));
    }
    lines.truncate(inner.height.saturating_sub(1) as usize);
    lines.push(Line::from(Span::styled(
        format!(" {}", truncate(footer, iw)),
        Style::default().add_modifier(Modifier::DIM),
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_add_picker_modal(frame: &mut Frame, app: &mut App, area: Rect) {
    let playlists = app.store.playlists();
    let mut items: Vec<String> = playlists
        .iter()
        .map(|pl| format!("{} ({})", sanitize_text(&pl.name), pl.tracks.len()))
        .collect();
    items.push("+ Create new playlist...".to_string());

    let mw = area.width.saturating_sub(6).clamp(38, 58);
    let mh = (area.height.saturating_sub(2)).min((items.len() + 5) as u16);
    if mh < 7 || mw < 30 {
        return;
    }
    let modal = centered_rect(mw, mh, area);
    frame.render_widget(Clear, modal);
    let block = box_block("Add Track to Playlist".to_string(), true);
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    let iw = inner.width.saturating_sub(2) as usize;
    let track_label = app
        .add_target
        .as_ref()
        .map(|t| format!("♪ {}", sanitize_text(&t.title)))
        .unwrap_or_default();

    let list_h = inner.height.saturating_sub(2).max(1) as usize;
    app.add_picker_idx = app.add_picker_idx.min(items.len() - 1);
    let scroll = if app.add_picker_idx >= list_h {
        app.add_picker_idx + 1 - list_h
    } else {
        0
    };

    let mut lines = vec![Line::from(Span::styled(
        format!(" {}", truncate(&track_label, iw)),
        Style::default().add_modifier(Modifier::DIM),
    ))];
    for i in 0..list_h {
        let idx = scroll + i;
        if let Some(item) = items.get(idx) {
            let is_sel = idx == app.add_picker_idx;
            let prefix = if is_sel { "▸ " } else { "  " };
            let style = if is_sel {
                Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                Style::default()
            };
            lines.push(Line::from(Span::styled(
                format!(" {}", truncate(&format!("{prefix}{item}"), iw)),
                style,
            )));
        } else {
            lines.push(Line::raw(""));
        }
    }
    lines.push(Line::from(Span::styled(
        format!(" {}", truncate("j/k move · Enter add · Esc cancel", iw)),
        Style::default().add_modifier(Modifier::DIM),
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_history_modal(frame: &mut Frame, app: &mut App, area: Rect) {
    let matches = app.store.filter_search_history(&app.history_filter);
    let mw = area.width.saturating_sub(6).clamp(42, 64);
    let mh = area
        .height
        .saturating_sub(2)
        .min((matches.len() + 5).max(8) as u16);
    if mh < 7 || mw < 32 {
        return;
    }
    let modal = centered_rect(mw, mh, area);
    frame.render_widget(Clear, modal);
    let block = box_block(format!("Search History ({})", matches.len()), true);
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    let iw = inner.width.saturating_sub(2) as usize;

    let clean_filter = sanitize_text(&app.history_filter);
    let (filter_line, filter_style) = if clean_filter.is_empty() {
        (
            "› ▏ Filter past searches...".to_string(),
            Style::default().add_modifier(Modifier::DIM),
        )
    } else {
        (
            format!("› {clean_filter}▏"),
            Style::default().add_modifier(Modifier::BOLD),
        )
    };

    let list_h = inner.height.saturating_sub(2).max(1) as usize;
    let mut lines = vec![Line::from(Span::styled(
        format!(" {}", truncate(&filter_line, iw)),
        filter_style,
    ))];

    if matches.is_empty() {
        let empty_msg = if app.store.search_history().is_empty() {
            "No saved searches yet"
        } else {
            "No matching past searches"
        };
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate(empty_msg, iw)),
            Style::default().add_modifier(Modifier::DIM),
        )));
        while lines.len() <= list_h {
            lines.push(Line::raw(""));
        }
    } else {
        app.history_idx = app.history_idx.min(matches.len() - 1);
        let scroll = if app.history_idx >= list_h {
            app.history_idx + 1 - list_h
        } else {
            0
        };
        for i in 0..list_h {
            let idx = scroll + i;
            if let Some(q) = matches.get(idx) {
                let is_sel = idx == app.history_idx;
                let prefix = if is_sel { "▸ " } else { "  " };
                let style = if is_sel {
                    Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
                } else {
                    Style::default()
                };
                lines.push(Line::from(Span::styled(
                    format!(" {}", truncate(&format!("{prefix}{}", sanitize_text(q)), iw)),
                    style,
                )));
            } else {
                lines.push(Line::raw(""));
            }
        }
    }

    lines.push(Line::from(Span::styled(
        format!(
            " {}",
            truncate("↑/↓ select · Enter run · Ctrl+D delete · Esc close", iw)
        ),
        Style::default().add_modifier(Modifier::DIM),
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_help_modal(frame: &mut Frame, app: &mut App, area: Rect) {
    let entries: &[(&str, &str)] = &[
        ("SECTION", "Navigation & Views"),
        ("j / k  or  ↑ / ↓", "Move selection up / down"),
        ("Enter", "Play track / switch playlist / launch Mix"),
        ("1 – 5", "Open Quick Mix 1–5 from Home"),
        ("H / h", "Go to Home dashboard"),
        ("t", "Go to Tracks results view"),
        ("Q", "Open Track Queue manager"),
        ("P", "Open Playlists manager"),
        ("b", "Save / unsave selected or playing track"),
        ("SECTION", "Track Queue"),
        ("e / E", "Add track to queue / play next"),
        ("K / J  or  [ / ]", "Move queued track up / down"),
        ("d / Delete", "Remove selected track from queue"),
        ("C", "Clear upcoming tracks from queue"),
        ("SECTION", "Playlists"),
        ("c / S", "Create playlist / save queue as playlist"),
        ("a / d", "Add track to playlist / delete item"),
        ("Tab", "Switch focus or cycle Tracks / Queue"),
        ("SECTION", "Search & History"),
        ("/  or  s", "Search YouTube Music or playlist URL"),
        ("Ctrl+F", "Filter/jump within Tracks, Queue, or Playlists"),
        ("R  or  Ctrl+R", "Searchable query history (re-run searches)"),
        ("↑ / ↓ (in Search)", "Cycle matching past queries"),
        ("Ctrl+U  /  Esc", "Clear search text / cancel typing"),
        ("SECTION", "Playback & System Volume"),
        ("Space", "Play / Pause"),
        ("n / p", "Next / Previous track"),
        ("← / →", "Seek -5s / +5s"),
        ("v", "Focus interactive volume slider"),
        ("m", "Toggle mute / unmute (system-synced)"),
        ("+ / -", "Volume +5% / -5% (system-synced)"),
        ("r / l", "Toggle Shuffle / Repeat"),
        ("A / N", "Toggle Auto-Radio / Loudness Normalization"),
        ("L", "Toggle Live Synced Lyrics view"),
        ("Mouse", "Scroll lists · Click select/play · Click bar seek"),
        ("SECTION", "YouTube Music Sync"),
        ("O", "YouTube Music browser OAuth & status"),
        ("y", "Sync Liked Songs, History & Playlists"),
        ("SECTION", "General"),
        ("?", "Toggle this help modal"),
        ("q", "Quit Zither"),
    ];

    let mw = area.width.saturating_sub(6).clamp(44, 66);
    let mh = area.height.saturating_sub(2).min((entries.len() + 4) as u16);
    if mh < 8 || mw < 36 {
        return;
    }
    let modal = centered_rect(mw, mh, area);
    frame.render_widget(Clear, modal);
    let block = box_block("Help — Keyboard Shortcuts".to_string(), true);
    let inner = block.inner(modal);
    frame.render_widget(block, modal);

    let inner_h = inner.height.saturating_sub(1).max(1) as usize;
    let iw = inner.width.saturating_sub(2) as usize;
    let max_scroll = entries.len().saturating_sub(inner_h);
    app.help_scroll = app.help_scroll.min(max_scroll);

    let key_w = (iw / 3).clamp(12, 18);
    let desc_w = iw.saturating_sub(key_w + 2).max(10);

    let mut lines = Vec::with_capacity(inner_h + 1);
    for (key, desc) in entries.iter().skip(app.help_scroll).take(inner_h) {
        if *key == "SECTION" {
            lines.push(Line::from(Span::styled(
                format!(" {}", truncate(&format!("── {desc}"), iw)),
                Style::default().add_modifier(Modifier::BOLD | Modifier::DIM),
            )));
        } else {
            lines.push(Line::from(vec![
                Span::styled(
                    format!(" {}  ", pad_right(key, key_w)),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::raw(truncate(desc, desc_w)),
            ]));
        }
    }
    let footer = if max_scroll > 0 {
        "j/k scroll · ?, Esc, or Enter to close"
    } else {
        "Press ?, Esc, or Enter to close"
    };
    lines.push(Line::from(Span::styled(
        format!(" {}", truncate(footer, iw)),
        Style::default().add_modifier(Modifier::DIM),
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}
