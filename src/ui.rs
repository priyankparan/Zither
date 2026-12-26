use crate::app::{App, PlaylistFocus, PromptMode, SearchTab, View};
use crate::lyrics::{active_lyric_index, LyricsData};
use crate::model::{
    format_time, pad_right, sanitize_text, truncate, SortColumn, SortOrder, Track,
};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

// Inherit Kitty's live theme background seamlessly (no color seam!)
const COL_BG: Color = Color::Reset;
const COL_PANEL: Color = Color::Reset;
const COL_ROW_ACTIVE: Color = Color::Rgb(34, 42, 48); // #222a30
const COL_BORDER: Color = Color::Rgb(58, 66, 76);
const COL_BORDER_DIM: Color = Color::Rgb(42, 48, 56);
const COL_TEXT: Color = Color::Reset;
const COL_MUTED: Color = Color::Rgb(126, 136, 146);
const COL_ACCENT: Color = Color::Rgb(134, 193, 179); // #86c1b3 sage-teal
const COL_DANGER: Color = Color::Rgb(235, 140, 140);

const VIZ_FRAMES: &[&str] = &["▁▂▃▂▅▃▂▁", "▂▅▃▅▂▆▃▂", "▃▂▆▃▅▂▅▃", "▁▃▅▆▃▅▂▁", "▂▆▂▃▆▃▅▂"];

fn box_block<'a>(title: String, active: bool) -> Block<'a> {
    let border_style = if active {
        Style::default().fg(COL_BORDER)
    } else {
        Style::default().fg(COL_BORDER_DIM)
    };
    let title_style = if active {
        Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(COL_MUTED).add_modifier(Modifier::BOLD)
    };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .style(Style::default().bg(COL_PANEL).fg(COL_TEXT));
    if !title.is_empty() {
        block = block.title(Span::styled(format!(" {title} "), title_style));
    }
    block
}

fn format_total_duration(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else if mins > 0 {
        format!("{mins}m {secs:02}s")
    } else {
        format!("{secs}s")
    }
}

fn format_count(n: usize) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn display_width(s: &str) -> usize {
    Span::raw(s).width()
}

fn track_total_seconds<'a>(tracks: impl IntoIterator<Item = &'a Track>) -> u64 {
    tracks.into_iter().filter_map(|t| t.duration).sum()
}

fn track_time_label(t: &Track) -> String {
    match t.duration {
        Some(d) if d > 0 => format_time(d as f64),
        _ => "--:--".to_string(),
    }
}

fn sort_tracks<T>(items: &mut Vec<(T, &Track)>, col: SortColumn, order: SortOrder) {
    match col {
        SortColumn::Index => {
            if order == SortOrder::Desc {
                items.reverse();
            }
        }
        SortColumn::Title => {
            items.sort_by_cached_key(|a| a.1.title.to_lowercase());
            if order == SortOrder::Desc {
                items.reverse();
            }
        }
        SortColumn::Artist => {
            items.sort_by_cached_key(|a| a.1.artist.to_lowercase());
            if order == SortOrder::Desc {
                items.reverse();
            }
        }
        SortColumn::Time => {
            items.sort_by_key(|a| a.1.duration.unwrap_or(0));
            if order == SortOrder::Desc {
                items.reverse();
            }
        }
    }
}

fn matches_filter(t: &Track, filter_lc: &str) -> bool {
    if filter_lc.is_empty() {
        return true;
    }
    t.title.to_lowercase().contains(filter_lc) || t.artist.to_lowercase().contains(filter_lc)
}

fn sort_arrow(active_col: SortColumn, col: SortColumn, order: SortOrder) -> &'static str {
    if active_col != col {
        ""
    } else if order == SortOrder::Asc {
        " ↑"
    } else {
        " ↓"
    }
}

pub fn render(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    frame.render_widget(
        Block::default().style(Style::default().bg(COL_BG).fg(COL_TEXT)),
        area,
    );
    if area.height < 10 || area.width < 40 {
        frame.render_widget(
            Paragraph::new("Terminal too small").style(Style::default().fg(COL_MUTED)),
            area,
        );
        return;
    }

    // Clear per-frame click bounds
    app.logo_btn_bounds = None;
    app.online_btn_bounds = None;
    app.quality_btn_bounds = None;
    app.device_btn_bounds = None;
    app.sidebar_item_bounds.clear();
    app.filter_bounds = None;
    app.col_header_bounds.clear();
    app.np_title_bounds = None;
    app.replay_btn_bounds = None;
    app.vol_btn_bounds = None;
    app.viz_btn_bounds = None;
    app.search_tab_bounds.clear();
    app.lyrics_line_bounds.clear();
    app.table_rows_bounds = None;
    app.visible_row_indices.clear();

    let footer_h = if area.height >= 11 { 1 } else { 0 };
    let v_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(4),
            Constraint::Length(4),
            Constraint::Length(footer_h),
        ])
        .split(area);

    render_top_bar(frame, app, v_chunks[0]);

    // Main horizontal split: Left Sidebar + Center Pane
    let show_sidebar = area.width >= 68;
    let main_area = if show_sidebar {
        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(23), Constraint::Min(24)])
            .split(v_chunks[1]);
        render_sidebar(frame, app, h_chunks[0]);
        h_chunks[1]
    } else {
        v_chunks[1]
    };

    // Optional inline search bar at top of center pane when typing search
    let center_body = if app.input_mode {
        let sc = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(2)])
            .split(main_area);
        render_search_box(frame, app, sc[0]);
        sc[1]
    } else {
        main_area
    };

    app.list_bounds = Some(center_body);
    match app.view {
        View::Home => render_home(frame, app, center_body),
        View::Tracks => render_tracks(frame, app, center_body),
        View::Playlists => render_playlists(frame, app, center_body),
        View::Queue => render_queue(frame, app, center_body),
        View::Lyrics => render_lyrics(frame, app, center_body),
    }

    render_mockup_now_playing(frame, app, v_chunks[2]);
    if footer_h > 0 {
        render_mockup_footer(frame, app, v_chunks[3]);
    }

    if app.devices_modal_open {
        render_devices_modal(frame, app, area);
    } else if app.show_help {
        render_help_modal(frame, app, area);
    } else if app.history_modal_open {
        render_history_modal(frame, app, area);
    } else if app.add_picker_open {
        render_add_picker_modal(frame, app, area);
    } else if app.prompt_mode.is_some() {
        render_prompt_modal(frame, app, area);
    }
}

fn render_top_bar(frame: &mut Frame, app: &mut App, area: Rect) {
    let logo_txt = " zither";
    let dots_txt = " ··:";
    let ver_txt = concat!(" v", env!("CARGO_PKG_VERSION"));
    let left_len = display_width(logo_txt) + display_width(dots_txt) + display_width(ver_txt);
    app.logo_btn_bounds = Some(Rect::new(area.x, area.y, (left_len as u16).min(area.width), 1));

    let net_label = if app.offline_mode {
        "[ offline ]"
    } else {
        "[ online ]"
    };
    let qual_label = format!("[ {} ]", app.quality.label());
    let dev_label = format!("[ {} ]", app.active_device_label());
    let sep = " · ";
    let net_w = display_width(net_label);
    let sep_w = display_width(sep);
    let qual_w = display_width(&qual_label);
    let dev_w = display_width(&dev_label);
    let right_len = net_w + sep_w + qual_w + sep_w + dev_w + 1;

    let area_right = area.right();
    let gap = (area.width as usize).saturating_sub(left_len + right_len);
    let mut rx = area.x.saturating_add((left_len + gap) as u16);
    if rx < area_right {
        app.online_btn_bounds = Some(Rect::new(rx, area.y, (net_w as u16).min(area_right - rx), 1));
    }
    rx = rx.saturating_add((net_w + sep_w) as u16);
    if rx < area_right {
        app.quality_btn_bounds = Some(Rect::new(rx, area.y, (qual_w as u16).min(area_right - rx), 1));
    }
    rx = rx.saturating_add((qual_w + sep_w) as u16);
    if rx < area_right {
        app.device_btn_bounds = Some(Rect::new(rx, area.y, (dev_w as u16).min(area_right - rx), 1));
    }

    let net_color = if app.offline_mode {
        COL_DANGER
    } else {
        COL_ACCENT
    };
    let line = Line::from(vec![
        Span::styled(
            logo_txt,
            Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            dots_txt,
            Style::default().fg(COL_ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(ver_txt, Style::default().fg(COL_MUTED)),
        Span::raw(" ".repeat(gap)),
        Span::styled(net_label, Style::default().fg(net_color)),
        Span::styled(sep, Style::default().fg(COL_MUTED)),
        Span::styled(qual_label, Style::default().fg(COL_TEXT)),
        Span::styled(sep, Style::default().fg(COL_MUTED)),
        Span::styled(dev_label, Style::default().fg(COL_TEXT)),
        Span::raw(" "),
    ]);
    frame.render_widget(
        Paragraph::new(line).style(Style::default().bg(COL_BG)),
        area,
    );
}

fn render_sidebar(frame: &mut Frame, app: &mut App, area: Rect) {
    let block = box_block(String::new(), true);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut rows: Vec<(String, Line)> = Vec::new();
    let active_pl = app.active_playlist_name.as_deref().unwrap_or("");

    let nav_line = |label: &str, active: bool| {
        if active {
            Line::from(vec![
                Span::styled("● ", Style::default().fg(COL_ACCENT)),
                Span::styled(
                    label.to_string(),
                    Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
                ),
            ])
        } else {
            Line::from(Span::styled(
                format!("  {label}"),
                Style::default().fg(COL_MUTED),
            ))
        }
    };

    rows.push(("home".to_string(), nav_line("home", app.view == View::Home)));
    rows.push(("search".to_string(), nav_line("search", app.input_mode)));
    rows.push((String::new(), Line::from("")));
    rows.push((
        String::new(),
        Line::from(Span::styled(
            "library",
            Style::default().fg(COL_MUTED).add_modifier(Modifier::DIM),
        )),
    ));
    rows.push((
        "liked".to_string(),
        nav_line(
            "liked songs",
            app.view == View::Tracks && active_pl.eq_ignore_ascii_case("liked songs"),
        ),
    ));
    rows.push((
        "history".to_string(),
        nav_line(
            "history",
            app.view == View::Tracks && active_pl.eq_ignore_ascii_case("history"),
        ),
    ));

    let playlists = app.store.playlists();
    if !playlists.is_empty() {
        rows.push((String::new(), Line::from("")));
        rows.push((
            String::new(),
            Line::from(Span::styled(
                "playlists",
                Style::default().fg(COL_MUTED).add_modifier(Modifier::DIM),
            )),
        ));
        for pl in playlists.iter().take(6) {
            let short = truncate(&pl.name.to_lowercase(), inner.width.saturating_sub(4) as usize);
            let is_act = app.view == View::Tracks && active_pl == pl.name;
            rows.push((format!("playlist:{}", pl.name), nav_line(&short, is_act)));
        }
    }

    rows.push((String::new(), Line::from("")));
    rows.push((
        String::new(),
        Line::from(Span::styled(
            "devices",
            Style::default().fg(COL_MUTED).add_modifier(Modifier::DIM),
        )),
    ));
    let dev_lbl = app.active_device_label();
    rows.push((
        "devices".to_string(),
        Line::from(vec![
            Span::styled("● ", Style::default().fg(COL_ACCENT)),
            Span::styled(
                truncate(&dev_lbl, inner.width.saturating_sub(4) as usize),
                Style::default().fg(COL_ACCENT),
            ),
        ]),
    ));

    let max_rows = inner.height as usize;
    let mut lines: Vec<Line> = Vec::new();
    for (idx, (target, line)) in rows.into_iter().take(max_rows).enumerate() {
        if !target.is_empty() {
            app.sidebar_item_bounds.push((
                Rect::new(inner.x, inner.y + idx as u16, inner.width, 1),
                target,
            ));
        }
        lines.push(line);
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
        inner,
    );
}

fn render_mockup_now_playing(frame: &mut Frame, app: &mut App, area: Rect) {
    let block = box_block(String::new(), true);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.progress_bounds = None;
    app.play_btn_bounds = None;
    app.prev_btn_bounds = None;
    app.replay_btn_bounds = None;
    app.next_btn_bounds = None;
    app.repeat_btn_bounds = None;
    app.shuffle_btn_bounds = None;

    let iw = inner.width as usize;
    let viz_str = if app.current_track.is_some() && !app.state.paused && !app.state.idle {
        VIZ_FRAMES[app.tick % VIZ_FRAMES.len()]
    } else {
        "········"
    };
    let viz_w = display_width(viz_str);

    // Line 1: Title — Artist (left) + sage-teal visualizer (right)
    let title_str = if let Some(t) = &app.current_track {
        format!(" {} — {}", sanitize_text(&t.title), sanitize_text(&t.artist))
    } else {
        format!(
            " {}",
            truncate(&sanitize_text(&app.status_msg), iw.saturating_sub(viz_w + 4))
        )
    };
    let max_t = iw.saturating_sub(viz_w + 3);
    let clipped_t = truncate(&title_str, max_t);
    let clipped_t_w = display_width(&clipped_t);
    let gap1 = iw.saturating_sub(clipped_t_w + viz_w + 1);
    app.np_title_bounds = Some(Rect::new(inner.x, inner.y, (clipped_t_w as u16).min(inner.width), 1));
    let viz_x = inner.x.saturating_add((clipped_t_w + gap1) as u16);
    if viz_x < inner.right() {
        app.viz_btn_bounds = Some(Rect::new(viz_x, inner.y, (viz_w as u16).min(inner.right() - viz_x), 1));
    }

    let line1 = Line::from(vec![
        Span::styled(
            clipped_t,
            Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" ".repeat(gap1)),
        Span::styled(
            viz_str,
            Style::default().fg(if app.state.paused {
                COL_MUTED
            } else {
                COL_ACCENT
            }),
        ),
        Span::raw(" "),
    ]);

    // Line 2: |◀  [▶]  ▶|  1:24 ────●──── 3:50   vol 78% · shuffle · repeat
    let b_prev = "|◀";
    let b_play = if app.state.paused || app.current_track.is_none() {
        "[▶]"
    } else {
        "[⏸]"
    };
    let b_next = "▶|";
    let pos_s = format_time(app.state.position);
    let total_dur = if app.state.duration > 0.0 {
        app.state.duration
    } else {
        app.current_track
            .as_ref()
            .and_then(|t| t.duration)
            .unwrap_or(0) as f64
    };
    let dur_s = format_time(total_dur);
    let vol_s = if app.state.muted {
        "vol 0% [m]".to_string()
    } else {
        format!("vol {}%", app.state.volume)
    };
    let shuf_s = "shuffle";
    let rpt_s = if app.repeat && app.repeat_one {
        "repeat¹"
    } else {
        "repeat"
    };
    let sleep_s = app.sleep_timer_label();
    let sleep_w = sleep_s.as_deref().map(|s| 3 + display_width(s)).unwrap_or(0);

    let b_prev_w = display_width(b_prev);
    let b_play_w = display_width(b_play);
    let b_next_w = display_width(b_next);
    let pos_w = display_width(&pos_s);
    let dur_w = display_width(&dur_s);
    let vol_w = display_width(&vol_s);
    let shuf_w = display_width(shuf_s);
    let rpt_w = display_width(rpt_s);

    let left_ctrl_w = 1 + b_prev_w + 2 + b_play_w + 2 + b_next_w + 2 + pos_w + 1;
    let right_ctrl_w = 1 + dur_w + 3 + vol_w + 3 + shuf_w + 3 + rpt_w + sleep_w + 1;
    let bar_w = iw.saturating_sub(left_ctrl_w + right_ctrl_w).max(4);

    let ratio = if total_dur > 0.0 && app.state.position.is_finite() {
        (app.state.position / total_dur).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let knob = ((bar_w.saturating_sub(1) as f64) * ratio).round() as usize;
    let filled_bar = "─".repeat(knob);
    let rest_bar = "─".repeat(bar_w.saturating_sub(knob + 1));

    let y2 = inner.y + 1;
    let ir = inner.right();
    let mut cx = inner.x + 1;
    if cx < ir {
        app.prev_btn_bounds = Some(Rect::new(cx, y2, (b_prev_w as u16).min(ir - cx), 1));
    }
    cx = cx.saturating_add((b_prev_w + 2) as u16);
    if cx < ir {
        app.play_btn_bounds = Some(Rect::new(cx, y2, (b_play_w as u16).min(ir - cx), 1));
    }
    cx = cx.saturating_add((b_play_w + 2) as u16);
    if cx < ir {
        app.next_btn_bounds = Some(Rect::new(cx, y2, (b_next_w as u16).min(ir - cx), 1));
    }
    let bar_x = inner.x.saturating_add(left_ctrl_w as u16);
    if bar_x < ir {
        app.progress_bounds = Some(Rect::new(bar_x, y2, (bar_w as u16).min(ir - bar_x), 1));
    }

    let mut rx = bar_x.saturating_add((bar_w + 1 + dur_w + 3) as u16);
    if rx < ir {
        app.vol_btn_bounds = Some(Rect::new(rx, y2, (vol_w as u16).min(ir - rx), 1));
    }
    rx = rx.saturating_add((vol_w + 3) as u16);
    if rx < ir {
        app.shuffle_btn_bounds = Some(Rect::new(rx, y2, (shuf_w as u16).min(ir - rx), 1));
    }
    rx = rx.saturating_add((shuf_w + 3) as u16);
    if rx < ir {
        app.repeat_btn_bounds = Some(Rect::new(rx, y2, (rpt_w as u16).min(ir - rx), 1));
    }

    let vol_style = if app.volume_mode {
        Style::default()
            .bg(COL_ROW_ACTIVE)
            .fg(COL_ACCENT)
            .add_modifier(Modifier::BOLD)
    } else if app.state.muted {
        Style::default().fg(COL_DANGER).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(COL_MUTED)
    };
    let mut line2_spans = vec![
        Span::styled(format!(" {b_prev}  "), Style::default().fg(COL_TEXT)),
        Span::styled(
            b_play,
            Style::default().fg(COL_ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("  {b_next}  "), Style::default().fg(COL_TEXT)),
        Span::styled(format!("{pos_s} "), Style::default().fg(COL_MUTED)),
        Span::styled(filled_bar, Style::default().fg(COL_ACCENT)),
        Span::styled(
            "●",
            Style::default().fg(COL_ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(rest_bar, Style::default().fg(COL_BORDER)),
        Span::styled(format!(" {dur_s}   "), Style::default().fg(COL_MUTED)),
        Span::styled(vol_s, vol_style),
        Span::styled(" · ", Style::default().fg(COL_BORDER)),
        Span::styled(
            shuf_s,
            Style::default().fg(if app.shuffle {
                COL_ACCENT
            } else {
                COL_MUTED
            }),
        ),
        Span::styled(" · ", Style::default().fg(COL_BORDER)),
        Span::styled(
            rpt_s,
            Style::default().fg(if app.repeat {
                COL_ACCENT
            } else {
                COL_MUTED
            }),
        ),
    ];
    if let Some(sl) = sleep_s {
        line2_spans.push(Span::styled(" · ", Style::default().fg(COL_BORDER)));
        line2_spans.push(Span::styled(sl, Style::default().fg(COL_ACCENT)));
    }
    line2_spans.push(Span::raw(" "));
    let line2 = Line::from(line2_spans);

    frame.render_widget(
        Paragraph::new(vec![line1, line2]).style(Style::default().bg(COL_PANEL)),
        inner,
    );
}

fn render_mockup_footer(frame: &mut Frame, app: &App, area: Rect) {
    let hints: &[(&str, &str)] = if app.input_mode {
        &[("enter", "search"), ("↑/↓", "history"), ("esc", "cancel")]
    } else if app.filter_mode {
        &[("type", "filter"), ("esc", "clear"), ("enter", "done")]
    } else if app.volume_mode {
        &[("↑/↓", "vol ±5%"), ("m", "mute"), ("enter/esc", "done")]
    } else {
        &[
            ("space", "pause"),
            ("n", "next"),
            ("p", "prev"),
            ("s", "shuffle"),
            ("r", "repeat"),
            ("/", "filter"),
            ("v", "volume"),
            ("q", "quit"),
            ("?", "help"),
        ]
    };
    let mut spans = vec![Span::raw("  ")];
    for (i, (k, v)) in hints.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" · ", Style::default().fg(COL_BORDER)));
        }
        spans.push(Span::styled(
            *k,
            Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {v}"),
            Style::default().fg(COL_MUTED),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(COL_BG)),
        area,
    );
}

fn render_search_box(frame: &mut Frame, app: &App, area: Rect) {
    let block = box_block("search".to_string(), app.input_mode);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let clean_query = sanitize_text(&app.query);
    let (prompt, style) = if app.input_mode {
        (
            format!(" ›  {clean_query}▏"),
            Style::default().fg(COL_TEXT),
        )
    } else if clean_query.is_empty() {
        (
            " ›  search youtube music or paste url...".to_string(),
            Style::default().fg(COL_MUTED),
        )
    } else {
        (
            format!(" ›  {clean_query}"),
            Style::default().fg(COL_MUTED),
        )
    };
    frame.render_widget(
        Paragraph::new(truncate(&prompt, inner.width as usize))
            .style(style.bg(COL_PANEL)),
        inner,
    );
}

/// Shared clean single-panel mockup table renderer used by Home, Tracks, Queue, and Playlist tracks.
#[allow(clippy::too_many_arguments)]
fn render_track_table_panel(
    frame: &mut Frame,
    app: &mut App,
    area: Rect,
    title: &str,
    stats_override: Option<String>,
    subtitle_line: Option<Line<'static>>,
    rows: &[(usize, &Track)],
    selected_key: Option<usize>,
    current_track_id: Option<&str>,
    current_key: Option<usize>,
    past_before_key: Option<usize>,
    empty_title: &str,
    empty_hint: &str,
    footer_hint: Option<&str>,
    panel_active: bool,
) {
    let block = box_block(String::new(), panel_active);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height < 2 || inner.width < 12 {
        return;
    }

    let pad_x: u16 = if inner.width >= 32 { 2 } else { 1 };
    let pad_s: &'static str = if pad_x == 2 { "  " } else { " " };
    let cw = inner.width.saturating_sub(pad_x * 2) as usize;
    let total_secs = track_total_seconds(rows.iter().map(|(_, t)| *t));
    let stats = stats_override.unwrap_or_else(|| {
        format!(
            "{} tracks · {}",
            format_count(rows.len()),
            format_total_duration(total_secs)
        )
    });

    let mut y = inner.y;
    let max_y = inner.y + inner.height;

    // Row 0: Bold title + muted stats (e.g. "home  12 tracks · 42m 15s")
    let title_clean = truncate(&sanitize_text(&title.to_lowercase()), cw.saturating_sub(8));
    let stats_budget = cw.saturating_sub(title_clean.chars().count() + 2);
    let stats_clean = truncate(&stats, stats_budget);
    let header_line = Line::from(vec![
        Span::raw(pad_s),
        Span::styled(
            title_clean,
            Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(stats_clean, Style::default().fg(COL_MUTED)),
    ]);
    frame.render_widget(
        Paragraph::new(header_line).style(Style::default().bg(COL_PANEL)),
        Rect::new(inner.x, y, inner.width, 1),
    );
    y += 1;

    // Row 1: Inline filter line: "filter [ <query or placeholder> ]"
    if y < max_y {
        let filter_clean = sanitize_text(&app.list_filter);
        let filter_text = if app.filter_mode {
            format!("{filter_clean}▏")
        } else if !filter_clean.is_empty() {
            filter_clean.clone()
        } else {
            "type to filter...".to_string()
        };
        let max_filter_w = cw.saturating_sub(11).max(6);
        let clipped_filter = truncate(&filter_text, max_filter_w);
        let val_style = if app.filter_mode {
            Style::default().fg(COL_TEXT)
        } else if !filter_clean.is_empty() {
            Style::default().fg(COL_ACCENT)
        } else {
            Style::default().fg(COL_MUTED)
        };
        let prefix = "filter [ ";
        let suffix = " ]";
        let full_w = prefix.chars().count() + clipped_filter.chars().count() + suffix.chars().count();
        app.filter_bounds = Some(Rect::new(
            inner.x + pad_x,
            y,
            (full_w as u16).min(cw as u16),
            1,
        ));
        let fline = Line::from(vec![
            Span::raw(pad_s),
            Span::styled(prefix, Style::default().fg(COL_MUTED)),
            Span::styled(clipped_filter, val_style),
            Span::styled(suffix, Style::default().fg(COL_MUTED)),
        ]);
        frame.render_widget(
            Paragraph::new(fline).style(Style::default().bg(COL_PANEL)),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 1;
    }

    // Optional subtitle / tab strip (e.g. songs / artists / albums on Tracks view)
    if let Some(sub) = subtitle_line {
        if y < max_y {
            frame.render_widget(
                Paragraph::new(sub).style(Style::default().bg(COL_PANEL)),
                Rect::new(inner.x, y, inner.width, 1),
            );
            y += 1;
        }
    } else if y < max_y {
        // Blank breathing room line just like the mockup
        y += 1;
    }

    // Column layout matching mockup: # | title | artist | time (hide artist when narrow)
    let idx_w: usize = 4; // "01  "
    let dot_w: usize = 2; // "● "
    let time_w: usize = 6; // right-aligned mm:ss
    let show_artist = cw >= 36;
    let gap_w: usize = if show_artist { 2 } else { 1 };
    let gap_s: &'static str = if gap_w == 2 { "  " } else { " " };
    let fixed_w = idx_w + dot_w + time_w + if show_artist { gap_w * 2 } else { gap_w };
    let body_w = cw.saturating_sub(fixed_w);
    let artist_w = if show_artist {
        (body_w * 34 / 100).clamp(10, 28)
    } else {
        0
    };
    let title_w = body_w.saturating_sub(artist_w).max(4);

    // Column header line: "#   title   artist   time"
    if y < max_y {
        let lbl_idx = format!("#{}", sort_arrow(app.sort_col, SortColumn::Index, app.sort_order));
        let lbl_title = format!(
            "title{}",
            sort_arrow(app.sort_col, SortColumn::Title, app.sort_order)
        );
        let lbl_artist = format!(
            "artist{}",
            sort_arrow(app.sort_col, SortColumn::Artist, app.sort_order)
        );
        let lbl_time = format!(
            "time{}",
            sort_arrow(app.sort_col, SortColumn::Time, app.sort_order)
        );

        let ir = inner.right();
        let x_idx = inner.x.saturating_add(pad_x);
        let x_title = x_idx.saturating_add((idx_w + dot_w) as u16);
        let x_artist = x_title.saturating_add((title_w + gap_w) as u16);
        let x_time = if show_artist {
            x_artist.saturating_add((artist_w + gap_w) as u16)
        } else {
            x_title.saturating_add((title_w + gap_w) as u16)
        };

        if x_idx < ir {
            app.col_header_bounds
                .push((Rect::new(x_idx, y, (idx_w as u16).min(ir - x_idx), 1), SortColumn::Index));
        }
        if x_title < ir {
            app.col_header_bounds.push((
                Rect::new(
                    x_title,
                    y,
                    (title_w.max(display_width(&lbl_title)) as u16).min(ir - x_title),
                    1,
                ),
                SortColumn::Title,
            ));
        }
        if show_artist && x_artist < ir {
            app.col_header_bounds.push((
                Rect::new(
                    x_artist,
                    y,
                    (artist_w.max(display_width(&lbl_artist)) as u16).min(ir - x_artist),
                    1,
                ),
                SortColumn::Artist,
            ));
        }
        if x_time < ir {
            app.col_header_bounds
                .push((Rect::new(x_time, y, (time_w as u16).min(ir - x_time), 1), SortColumn::Time));
        }

        let active_hdr = |col: SortColumn| {
            if app.sort_col == col {
                Style::default().fg(COL_TEXT)
            } else {
                Style::default().fg(COL_MUTED)
            }
        };
        let mut hdr_spans = vec![
            Span::raw(pad_s),
            Span::styled(pad_right(&lbl_idx, idx_w + dot_w), active_hdr(SortColumn::Index)),
            Span::styled(pad_right(&lbl_title, title_w), active_hdr(SortColumn::Title)),
        ];
        if show_artist {
            hdr_spans.push(Span::raw(gap_s));
            hdr_spans.push(Span::styled(
                pad_right(&lbl_artist, artist_w),
                active_hdr(SortColumn::Artist),
            ));
        }
        hdr_spans.push(Span::raw(gap_s));
        hdr_spans.push(Span::styled(
            format!("{lbl_time:>time_w$}"),
            active_hdr(SortColumn::Time),
        ));
        frame.render_widget(
            Paragraph::new(Line::from(hdr_spans)).style(Style::default().bg(COL_PANEL)),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 1;
    }

    // Thin horizontal divider under table header
    if y < max_y {
        let div = Line::from(vec![
            Span::raw(pad_s),
            Span::styled("─".repeat(cw), Style::default().fg(COL_BORDER)),
        ]);
        frame.render_widget(
            Paragraph::new(div).style(Style::default().bg(COL_PANEL)),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 1;
    }

    let reserve_footer = if footer_hint.is_some() && max_y.saturating_sub(y) >= 3 {
        1
    } else {
        0
    };
    let list_h = max_y.saturating_sub(y + reserve_footer) as usize;
    if list_h == 0 {
        return;
    }

    if panel_active {
        app.table_rows_bounds = Some(Rect::new(inner.x, y, inner.width, list_h as u16));
        app.visible_row_indices = rows.iter().map(|(k, _)| *k).collect();
    }

    if rows.is_empty() {
        if panel_active {
            app.table_scroll = 0;
        }
        let pad_top = list_h.saturating_sub(2) / 2;
        let mut lines = vec![Line::raw(""); pad_top];
        lines.push(Line::from(vec![
            Span::raw(pad_s),
            Span::styled(
                truncate(empty_title, cw),
                Style::default().fg(COL_MUTED).add_modifier(Modifier::BOLD),
            ),
        ]));
        if list_h >= 2 {
            lines.push(Line::from(vec![
                Span::raw(pad_s),
                Span::styled(truncate(empty_hint, cw), Style::default().fg(COL_MUTED)),
            ]));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
            Rect::new(inner.x, y, inner.width, list_h as u16),
        );
    } else {
        let sel_pos = selected_key
            .and_then(|sk| rows.iter().position(|(k, _)| *k == sk))
            .unwrap_or(0);
        let scroll = if sel_pos >= list_h {
            sel_pos + 1 - list_h
        } else {
            0
        };
        if panel_active {
            app.table_scroll = scroll;
        }

        let mut lines = Vec::with_capacity(list_h);
        for (disp_i, (row_key, t)) in rows.iter().enumerate().skip(scroll).take(list_h) {
            let is_sel = selected_key == Some(*row_key);
            let is_cur = current_key
                .map(|ck| ck == *row_key)
                .unwrap_or_else(|| current_track_id.is_some_and(|cid| cid == t.id));
            let is_past = past_before_key.is_some_and(|pk| *row_key < pk);

            let bg = if is_sel { COL_ROW_ACTIVE } else { COL_PANEL };
            let idx_str = format!("{:02}  ", disp_i + 1);
            let dot_str = if is_cur { "● " } else { "  " };
            let title_str = pad_right(&sanitize_text(&t.title), title_w);
            let time_str = format!("{:>time_w$}", track_time_label(t));

            let idx_style = Style::default().bg(bg).fg(COL_MUTED);
            let dot_style = Style::default()
                .bg(bg)
                .fg(if is_cur { COL_ACCENT } else { COL_MUTED });
            let title_style = if is_sel || is_cur {
                Style::default()
                    .bg(bg)
                    .fg(COL_TEXT)
                    .add_modifier(Modifier::BOLD)
            } else if is_past {
                Style::default().bg(bg).fg(COL_MUTED)
            } else {
                Style::default().bg(bg).fg(COL_TEXT)
            };
            let meta_style = if is_sel {
                Style::default().bg(bg).fg(COL_TEXT)
            } else {
                Style::default().bg(bg).fg(COL_MUTED)
            };

            let used_w = pad_x as usize + fixed_w + title_w + artist_w;
            let right_pad = (inner.width as usize).saturating_sub(used_w);

            let mut row_spans = Vec::with_capacity(if show_artist { 9 } else { 7 });
            row_spans.push(Span::styled(pad_s, Style::default().bg(bg)));
            row_spans.push(Span::styled(idx_str, idx_style));
            row_spans.push(Span::styled(dot_str, dot_style));
            row_spans.push(Span::styled(title_str, title_style));
            if show_artist {
                let artist_str = pad_right(&sanitize_text(&t.artist), artist_w);
                row_spans.push(Span::styled(gap_s, Style::default().bg(bg)));
                row_spans.push(Span::styled(artist_str, meta_style));
            }
            row_spans.push(Span::styled(gap_s, Style::default().bg(bg)));
            row_spans.push(Span::styled(time_str, meta_style));
            if right_pad > 0 {
                row_spans.push(Span::styled(" ".repeat(right_pad), Style::default().bg(bg)));
            }
            lines.push(Line::from(row_spans));
        }

        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
            Rect::new(inner.x, y, inner.width, list_h as u16),
        );
    }

    if reserve_footer > 0 {
        if let Some(hint) = footer_hint {
            let fy = inner.y + inner.height - 1;
            let fl = Line::from(vec![
                Span::raw(pad_s),
                Span::styled(truncate(hint, cw), Style::default().fg(COL_MUTED)),
            ]);
            frame.render_widget(
                Paragraph::new(fl).style(Style::default().bg(COL_PANEL)),
                Rect::new(inner.x, fy, inner.width, 1),
            );
        }
    }
}

fn render_home(frame: &mut Frame, app: &mut App, area: Rect) {
    let block = box_block(String::new(), true);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 3 || inner.width < 16 {
        return;
    }

    let pad_x: u16 = if inner.width >= 32 { 2 } else { 1 };
    let pad_s: &'static str = if pad_x == 2 { "  " } else { " " };
    let cw = inner.width.saturating_sub(pad_x * 2) as usize;
    let (saved_cnt, pl_cnt, hist_cnt) = app.store.counts();
    let dev_lbl = app.active_device_label();

    let mut y = inner.y;
    let max_y = inner.y + inner.height;

    // Header: bold title + muted subtitle
    let hdr = Line::from(vec![
        Span::raw(pad_s),
        Span::styled(
            "home",
            Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            truncate("zither command hub", cw.saturating_sub(6)),
            Style::default().fg(COL_MUTED),
        ),
    ]);
    frame.render_widget(
        Paragraph::new(hdr).style(Style::default().bg(COL_PANEL)),
        Rect::new(inner.x, y, inner.width, 1),
    );
    y += 1;

    // Divider
    if y < max_y {
        let div = Line::from(vec![
            Span::raw(pad_s),
            Span::styled("─".repeat(cw), Style::default().fg(COL_BORDER)),
        ]);
        frame.render_widget(
            Paragraph::new(div).style(Style::default().bg(COL_PANEL)),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 1;
    }

    // Breathing room
    if y < max_y {
        y += 1;
    }

    let reserve_footer = if max_y.saturating_sub(y) >= 4 { 1 } else { 0 };
    let body_h = max_y.saturating_sub(y + reserve_footer) as usize;
    if body_h == 0 {
        return;
    }

    let nav_items: Vec<(&str, &str, String)> = vec![
        ("home", "home", "command hub".to_string()),
        ("search", "search", "ctrl+f".to_string()),
        ("liked", "liked songs", format!("{saved_cnt} tracks")),
        ("history", "history", format!("{hist_cnt} played")),
        ("playlists", "playlists", format!("{pl_cnt} · P")),
        ("devices", "devices", dev_lbl),
    ];
    let sel_nav = app.home_nav_idx.min(nav_items.len() - 1);

    let keybinds: &[(&str, &str)] = &[
        ("ctrl+f", "search youtube music"),
        ("/", "filter current list"),
        ("space", "play / pause"),
        ("n / p", "next / previous track"),
        ("s / r", "shuffle / repeat"),
        ("z", "sleep timer"),
        ("D", "audio devices"),
        ("v", "volume mode"),
        ("?", "help modal"),
        ("q", "quit zither"),
    ];

    let two_col = cw >= 52;
    if two_col {
        let left_w = (cw * 44 / 100).clamp(22, 34);
        let right_x = inner.x + pad_x + left_w as u16 + 3;
        let right_w = cw.saturating_sub(left_w + 3);

        // Left column: navigation
        let left_hdr = Line::from(vec![
            Span::raw(pad_s),
            Span::styled(
                "navigation",
                Style::default().fg(COL_ACCENT).add_modifier(Modifier::BOLD),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(left_hdr).style(Style::default().bg(COL_PANEL)),
            Rect::new(inner.x, y, pad_x + left_w as u16, 1),
        );

        let nav_lbl_w = 13usize;
        let nav_meta_w = left_w.saturating_sub(nav_lbl_w + 4);
        for (i, (target, label, meta)) in nav_items.iter().enumerate() {
            let ry = y + 1 + i as u16;
            if ry >= y + body_h as u16 {
                break;
            }
            let active = i == sel_nav;
            let row_rect = Rect::new(inner.x + pad_x, ry, left_w as u16, 1);
            app.sidebar_item_bounds.push((row_rect, (*target).to_string()));
            let bg = if active { COL_ROW_ACTIVE } else { COL_PANEL };
            let dot = if active { "● " } else { "  " };
            let meta_clipped = truncate(meta, nav_meta_w);
            let used = 2 + nav_lbl_w + meta_clipped.chars().count();
            let tail = left_w.saturating_sub(used);
            let line = Line::from(vec![
                Span::styled(
                    dot,
                    Style::default()
                        .bg(bg)
                        .fg(if active { COL_ACCENT } else { COL_MUTED }),
                ),
                Span::styled(
                    pad_right(label, nav_lbl_w),
                    Style::default()
                        .bg(bg)
                        .fg(COL_TEXT)
                        .add_modifier(if active { Modifier::BOLD } else { Modifier::empty() }),
                ),
                Span::styled(meta_clipped, Style::default().bg(bg).fg(COL_MUTED)),
                Span::styled(" ".repeat(tail), Style::default().bg(bg)),
            ]);
            frame.render_widget(
                Paragraph::new(line).style(Style::default().bg(bg)),
                row_rect,
            );
        }

        // Quick Mixes (1-5) below navigation when space allows
        let mix_hdr_y = y + 1 + nav_items.len() as u16 + 1;
        if mix_hdr_y + 1 < y + body_h as u16 {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::raw(pad_s),
                    Span::styled(
                        "quick mixes (1–5)",
                        Style::default().fg(COL_ACCENT).add_modifier(Modifier::BOLD),
                    ),
                ]))
                .style(Style::default().bg(COL_PANEL)),
                Rect::new(inner.x, mix_hdr_y, pad_x + left_w as u16, 1),
            );
            for (i, (label, _q)) in crate::model::QUICK_MIXES.iter().enumerate() {
                let ry = mix_hdr_y + 1 + i as u16;
                if ry >= y + body_h as u16 {
                    break;
                }
                let row_rect = Rect::new(inner.x + pad_x, ry, left_w as u16, 1);
                app.sidebar_item_bounds.push((row_rect, format!("mix:{i}")));
                let line = Line::from(vec![
                    Span::styled(
                        format!("{} ", i + 1),
                        Style::default().fg(COL_ACCENT).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        truncate(label, left_w.saturating_sub(3)),
                        Style::default().fg(COL_MUTED),
                    ),
                ]);
                frame.render_widget(
                    Paragraph::new(line).style(Style::default().bg(COL_PANEL)),
                    row_rect,
                );
            }
        }

        // Right column: keybinds quick reference
        let right_hdr = Line::from(Span::styled(
            "keybinds",
            Style::default().fg(COL_ACCENT).add_modifier(Modifier::BOLD),
        ));
        frame.render_widget(
            Paragraph::new(right_hdr).style(Style::default().bg(COL_PANEL)),
            Rect::new(right_x, y, right_w as u16, 1),
        );

        let key_w = 8usize;
        let desc_w = right_w.saturating_sub(key_w + 2);
        for (i, (key, desc)) in keybinds.iter().enumerate() {
            let ry = y + 1 + i as u16;
            if ry >= y + body_h as u16 {
                break;
            }
            let line = Line::from(vec![
                Span::styled(
                    pad_right(key, key_w),
                    Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(truncate(desc, desc_w), Style::default().fg(COL_MUTED)),
            ]);
            frame.render_widget(
                Paragraph::new(line).style(Style::default().bg(COL_PANEL)),
                Rect::new(right_x, ry, right_w as u16, 1),
            );
        }
    } else {
        // Compact single-column fallback
        let mut cur_y = y;
        let end_y = y + body_h as u16;
        if cur_y < end_y {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::raw(pad_s),
                    Span::styled(
                        "navigation",
                        Style::default().fg(COL_ACCENT).add_modifier(Modifier::BOLD),
                    ),
                ]))
                .style(Style::default().bg(COL_PANEL)),
                Rect::new(inner.x, cur_y, inner.width, 1),
            );
            cur_y += 1;
        }
        for (i, (target, label, meta)) in nav_items.iter().enumerate() {
            if cur_y >= end_y {
                break;
            }
            let active = i == sel_nav;
            let row_rect = Rect::new(inner.x + pad_x, cur_y, cw as u16, 1);
            app.sidebar_item_bounds.push((row_rect, (*target).to_string()));
            let bg = if active { COL_ROW_ACTIVE } else { COL_PANEL };
            let dot = if active { "● " } else { "  " };
            let line = Line::from(vec![
                Span::styled(
                    dot,
                    Style::default()
                        .bg(bg)
                        .fg(if active { COL_ACCENT } else { COL_MUTED }),
                ),
                Span::styled(
                    pad_right(label, 12),
                    Style::default()
                        .bg(bg)
                        .fg(COL_TEXT)
                        .add_modifier(if active { Modifier::BOLD } else { Modifier::empty() }),
                ),
                Span::styled(
                    truncate(meta, cw.saturating_sub(14)),
                    Style::default().bg(bg).fg(COL_MUTED),
                ),
            ]);
            frame.render_widget(
                Paragraph::new(line).style(Style::default().bg(bg)),
                row_rect,
            );
            cur_y += 1;
        }
        if cur_y + 1 < end_y {
            cur_y += 1;
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::raw(pad_s),
                    Span::styled(
                        "keybinds",
                        Style::default().fg(COL_ACCENT).add_modifier(Modifier::BOLD),
                    ),
                ]))
                .style(Style::default().bg(COL_PANEL)),
                Rect::new(inner.x, cur_y, inner.width, 1),
            );
            cur_y += 1;
        }
        for (key, desc) in keybinds {
            if cur_y >= end_y {
                break;
            }
            let line = Line::from(vec![
                Span::raw(pad_s),
                Span::styled(
                    pad_right(key, 8),
                    Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    truncate(desc, cw.saturating_sub(10)),
                    Style::default().fg(COL_MUTED),
                ),
            ]);
            frame.render_widget(
                Paragraph::new(line).style(Style::default().bg(COL_PANEL)),
                Rect::new(inner.x, cur_y, inner.width, 1),
            );
            cur_y += 1;
        }
    }

    if reserve_footer > 0 {
        let fy = inner.y + inner.height - 1;
        let summary = format!("{saved_cnt} liked · {pl_cnt} playlists · {hist_cnt} played");
        let fl = Line::from(vec![
            Span::raw(pad_s),
            Span::styled(truncate(&summary, cw), Style::default().fg(COL_MUTED)),
        ]);
        frame.render_widget(
            Paragraph::new(fl).style(Style::default().bg(COL_PANEL)),
            Rect::new(inner.x, fy, inner.width, 1),
        );
    }
}

fn render_tracks(frame: &mut Frame, app: &mut App, area: Rect) {
    let title = app
        .active_playlist_name
        .clone()
        .unwrap_or_else(|| "tracks".to_string());

    let has_other_tabs = !app.artists.is_empty() || !app.albums.is_empty();
    let tab_labels = if has_other_tabs || app.search_tab != SearchTab::Songs {
        Some([
            (SearchTab::Songs, format!("1 songs ({})", app.tracks.len())),
            (SearchTab::Artists, format!("2 artists ({})", app.artists.len())),
            (SearchTab::Albums, format!("3 albums ({})", app.albums.len())),
        ])
    } else {
        None
    };
    let tab_line = tab_labels.as_ref().map(|labels| {
        let mut x = area.x.saturating_add(3); // border(1) + pad("  ")(2)
        let tab_y = area.y.saturating_add(3); // border(1) + header(1) + filter(1)
        let mut spans = vec![Span::raw("  ")];
        for (i, (tab, raw_lbl)) in labels.iter().enumerate() {
            if i > 0 {
                let sep = "  ·  ";
                spans.push(Span::styled(sep, Style::default().fg(COL_BORDER)));
                x = x.saturating_add(display_width(sep) as u16);
            }
            let active = app.search_tab == *tab;
            let text = if active {
                format!("[{raw_lbl}]")
            } else {
                raw_lbl.clone()
            };
            let w = display_width(&text) as u16;
            app.search_tab_bounds.push((
                Rect::new(x, tab_y, w, 1),
                *tab,
            ));
            x = x.saturating_add(w);
            if active {
                spans.push(Span::styled(
                    text,
                    Style::default().fg(COL_ACCENT).add_modifier(Modifier::BOLD),
                ));
            } else {
                spans.push(Span::styled(text, Style::default().fg(COL_MUTED)));
            }
        }
        Line::from(spans)
    });

    match app.search_tab {
        SearchTab::Songs => {
            let filter_lc = app.list_filter.trim().to_lowercase();
            let tracks_snapshot: Vec<Track> = app.tracks.clone();
            let mut indexed: Vec<(usize, &Track)> = tracks_snapshot
                .iter()
                .enumerate()
                .filter(|(_, t)| matches_filter(t, &filter_lc))
                .collect();
            sort_tracks(&mut indexed, app.sort_col, app.sort_order);

            if !tracks_snapshot.is_empty() {
                app.selected = app.selected.min(tracks_snapshot.len() - 1);
            } else {
                app.selected = 0;
                app.scroll = 0;
            }

            let empty_title = if app.searching {
                "searching..."
            } else if !filter_lc.is_empty() {
                "no matching tracks"
            } else {
                "no tracks found"
            };
            let empty_hint = if !filter_lc.is_empty() {
                "press esc to clear filter"
            } else {
                "press ctrl+f to search youtube music"
            };
            let cur_id = app.current_track.as_ref().map(|t| t.id.clone());
            render_track_table_panel(
                frame,
                app,
                area,
                &title,
                None,
                tab_line,
                &indexed,
                Some(app.selected),
                cur_id.as_deref(),
                None,
                None,
                empty_title,
                empty_hint,
                None,
                true,
            );
        }
        SearchTab::Artists | SearchTab::Albums => {
            let block = box_block(String::new(), true);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            if inner.height < 3 || inner.width < 12 {
                return;
            }
            let pad_x: u16 = if inner.width >= 32 { 2 } else { 1 };
            let pad_s = " ".repeat(pad_x as usize);
            let cw = inner.width.saturating_sub(pad_x * 2) as usize;
            let items = if app.search_tab == SearchTab::Artists {
                &app.artists
            } else {
                &app.albums
            };
            let kind_lbl = if app.search_tab == SearchTab::Artists {
                "artists"
            } else {
                "albums"
            };

            let mut y = inner.y;
            let hdr = Line::from(vec![
                Span::raw(pad_s.clone()),
                Span::styled(
                    truncate(&sanitize_text(&title.to_lowercase()), cw.saturating_sub(8)),
                    Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    format!("{} {kind_lbl}", items.len()),
                    Style::default().fg(COL_MUTED),
                ),
            ]);
            frame.render_widget(
                Paragraph::new(hdr).style(Style::default().bg(COL_PANEL)),
                Rect::new(inner.x, y, inner.width, 1),
            );
            y += 1;

            if let Some(sub) = tab_line {
                let tab_y = y;
                app.search_tab_bounds.clear();
                let mut x = inner.x.saturating_add(2);
                if let Some(labels) = &tab_labels {
                    for (i, (tab, raw_lbl)) in labels.iter().enumerate() {
                        if i > 0 {
                            x = x.saturating_add(display_width("  ·  ") as u16);
                        }
                        let text = if app.search_tab == *tab {
                            format!("[{raw_lbl}]")
                        } else {
                            raw_lbl.clone()
                        };
                        let w = display_width(&text) as u16;
                        app.search_tab_bounds.push((Rect::new(x, tab_y, w, 1), *tab));
                        x = x.saturating_add(w);
                    }
                }
                frame.render_widget(
                    Paragraph::new(sub).style(Style::default().bg(COL_PANEL)),
                    Rect::new(inner.x, y, inner.width, 1),
                );
                y += 1;
            }

            let div = Line::from(vec![
                Span::raw(pad_s.clone()),
                Span::styled("─".repeat(cw), Style::default().fg(COL_BORDER)),
            ]);
            frame.render_widget(
                Paragraph::new(div).style(Style::default().bg(COL_PANEL)),
                Rect::new(inner.x, y, inner.width, 1),
            );
            y += 1;

            let list_h = (inner.y + inner.height).saturating_sub(y) as usize;
            if list_h == 0 {
                return;
            }
            app.table_rows_bounds = Some(Rect::new(inner.x, y, inner.width, list_h as u16));
            if items.is_empty() {
                let msg = if app.searching {
                    "searching..."
                } else {
                    "no items found"
                };
                frame.render_widget(
                    Paragraph::new(Line::from(vec![
                        Span::raw(pad_s),
                        Span::styled(msg, Style::default().fg(COL_MUTED)),
                    ]))
                    .style(Style::default().bg(COL_PANEL)),
                    Rect::new(inner.x, y, inner.width, list_h as u16),
                );
                return;
            }

            app.selected = app.selected.min(items.len() - 1);
            if app.selected < app.scroll {
                app.scroll = app.selected;
            } else if app.selected >= app.scroll + list_h {
                app.scroll = app.selected + 1 - list_h;
            }

            let mut lines = Vec::with_capacity(list_h);
            for (idx, item) in items.iter().enumerate().skip(app.scroll).take(list_h) {
                let is_sel = idx == app.selected;
                let bg = if is_sel { COL_ROW_ACTIVE } else { COL_PANEL };
                let left = sanitize_text(&item.name);
                let right = sanitize_text(&item.subtitle);
                let rw = right.chars().count().min(cw / 2);
                let lw = cw.saturating_sub(rw + 6);
                let num_s = format!("{:02}  ", idx + 1);
                let row_right = truncate(&right, rw);
                let row_left = pad_right(&left, lw);
                let used = pad_x as usize + num_s.len() + row_left.chars().count() + 2 + row_right.chars().count();
                let tail = inner.width as usize - used.min(inner.width as usize);
                lines.push(Line::from(vec![
                    Span::styled(pad_s.clone(), Style::default().bg(bg)),
                    Span::styled(num_s, Style::default().bg(bg).fg(COL_MUTED)),
                    Span::styled(
                        row_left,
                        if is_sel {
                            Style::default().bg(bg).fg(COL_TEXT).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().bg(bg).fg(COL_TEXT)
                        },
                    ),
                    Span::styled("  ", Style::default().bg(bg)),
                    Span::styled(
                        row_right,
                        Style::default().bg(bg).fg(if is_sel { COL_TEXT } else { COL_MUTED }),
                    ),
                    Span::styled(" ".repeat(tail), Style::default().bg(bg)),
                ]));
            }
            frame.render_widget(
                Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
                Rect::new(inner.x, y, inner.width, list_h as u16),
            );
        }
    }
}

fn render_queue(frame: &mut Frame, app: &mut App, area: Rect) {
    let filter_lc = app.list_filter.trim().to_lowercase();
    let queue_snapshot: Vec<Track> = app.queue.clone();
    let mut rows: Vec<(usize, &Track)> = queue_snapshot
        .iter()
        .enumerate()
        .filter(|(_, t)| matches_filter(t, &filter_lc))
        .collect();
    sort_tracks(&mut rows, app.sort_col, app.sort_order);

    if !queue_snapshot.is_empty() {
        app.queue_idx = app.queue_idx.min(queue_snapshot.len() - 1);
    } else {
        app.queue_idx = 0;
        app.queue_scroll = 0;
    }

    let total_secs = track_total_seconds(rows.iter().map(|(_, t)| *t));
    let stats = format!(
        "{} tracks · {} upcoming · {}",
        format_count(rows.len()),
        app.upcoming_count(),
        format_total_duration(total_secs)
    );
    let cur_key = app.current_index;
    render_track_table_panel(
        frame,
        app,
        area,
        "queue",
        Some(stats),
        None,
        &rows,
        Some(app.queue_idx),
        None,
        cur_key,
        cur_key,
        if filter_lc.is_empty() {
            "playback queue is empty"
        } else {
            "no matching tracks"
        },
        if filter_lc.is_empty() {
            "press e on any track to queue it, or enter to play"
        } else {
            "press esc to clear filter"
        },
        Some("K/J reorder · d remove · C clear upcoming · Enter play · S save"),
        true,
    );
}

fn render_lyrics(frame: &mut Frame, app: &mut App, area: Rect) {
    let block = box_block(String::new(), true);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 3 || inner.width < 12 {
        return;
    }

    let pad_x: u16 = if inner.width >= 32 { 2 } else { 1 };
    let pad_s = " ".repeat(pad_x as usize);
    let cw = inner.width.saturating_sub(pad_x * 2) as usize;
    let subtitle = app
        .current_track
        .as_ref()
        .map(|t| format!("{} — {}", sanitize_text(&t.title), sanitize_text(&t.artist)))
        .unwrap_or_default();

    let hdr = Line::from(vec![
        Span::raw(pad_s.clone()),
        Span::styled(
            "lyrics",
            Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            truncate(&subtitle, cw.saturating_sub(8)),
            Style::default().fg(COL_MUTED),
        ),
    ]);
    frame.render_widget(
        Paragraph::new(hdr).style(Style::default().bg(COL_PANEL)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let div = Line::from(vec![
        Span::raw(pad_s.clone()),
        Span::styled("─".repeat(cw), Style::default().fg(COL_BORDER)),
    ]);
    frame.render_widget(
        Paragraph::new(div).style(Style::default().bg(COL_PANEL)),
        Rect::new(inner.x, inner.y + 1, inner.width, 1),
    );

    let body_y = inner.y + 2;
    let body_h = inner.height.saturating_sub(2) as usize;
    let mut lines: Vec<Line> = Vec::new();
    if app.current_track.is_none() {
        lines.push(Line::from(vec![
            Span::raw(pad_s),
            Span::styled(
                "play a track to load synced lyrics",
                Style::default().fg(COL_MUTED),
            ),
        ]));
    } else if app.lyrics_loading {
        lines.push(Line::from(vec![
            Span::raw(pad_s),
            Span::styled("fetching lyrics...", Style::default().fg(COL_MUTED)),
        ]));
    } else if let Some(err) = &app.lyrics_error {
        lines.push(Line::from(vec![
            Span::raw(pad_s),
            Span::styled(truncate(err, cw), Style::default().fg(COL_MUTED)),
        ]));
    } else {
        match &app.lyrics_data {
            Some(LyricsData::Synced(items)) => {
                let active = active_lyric_index(items, app.state.position);
                let center = app.lyrics_sel_idx.or(active).unwrap_or(0);
                let start = center.saturating_sub(body_h / 2);
                let end = (start + body_h).min(items.len());
                for (i, item) in items[start..end].iter().enumerate() {
                    let real_idx = start + i;
                    let is_cur = active == Some(real_idx);
                    let is_sel = app.lyrics_sel_idx == Some(real_idx);
                    let bg = if is_sel { COL_ROW_ACTIVE } else { COL_PANEL };
                    let text = if item.text.is_empty() {
                        "· · ·"
                    } else {
                        &item.text
                    };
                    let row_rect = Rect::new(inner.x, body_y + i as u16, inner.width, 1);
                    app.lyrics_line_bounds.push((row_rect, real_idx));
                    if is_cur {
                        lines.push(Line::from(vec![
                            Span::styled(pad_s.clone(), Style::default().bg(bg)),
                            Span::styled("● ", Style::default().bg(bg).fg(COL_ACCENT)),
                            Span::styled(
                                truncate(text, cw.saturating_sub(2)),
                                Style::default().bg(bg).fg(COL_TEXT).add_modifier(Modifier::BOLD),
                            ),
                        ]));
                    } else {
                        lines.push(Line::from(vec![
                            Span::styled(pad_s.clone(), Style::default().bg(bg)),
                            Span::styled(
                                truncate(&format!("  {text}"), cw),
                                Style::default().bg(bg).fg(if is_sel { COL_TEXT } else { COL_MUTED }),
                            ),
                        ]));
                    }
                }
            }
            Some(LyricsData::Plain(items)) => {
                let max_scroll = items.len().saturating_sub(body_h);
                app.lyrics_scroll = app.lyrics_scroll.min(max_scroll);
                for item in items.iter().skip(app.lyrics_scroll).take(body_h) {
                    lines.push(Line::from(vec![
                        Span::raw(pad_s.clone()),
                        Span::styled(truncate(item, cw), Style::default().fg(COL_TEXT)),
                    ]));
                }
            }
            Some(LyricsData::NotFound) | None => {
                lines.push(Line::from(vec![
                    Span::raw(pad_s),
                    Span::styled(
                        "no lyrics found for this track",
                        Style::default().fg(COL_MUTED),
                    ),
                ]));
            }
        }
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
        Rect::new(inner.x, body_y, inner.width, body_h as u16),
    );
}

fn render_playlists(frame: &mut Frame, app: &mut App, area: Rect) {
    let current_pl = app.current_playlist();
    app.playlist_list_bounds = None;
    app.playlist_tracks_bounds = None;
    if area.width >= 70 {
        let left_w = ((area.width as usize * 34) / 100).clamp(24, 34) as u16;
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(left_w), Constraint::Min(10)])
            .split(area);
        app.playlist_list_bounds = Some(cols[0]);
        app.playlist_tracks_bounds = Some(cols[1]);
        render_playlists_list_pane(
            frame,
            app,
            cols[0],
            app.playlist_focus == PlaylistFocus::List,
        );
        render_playlist_tracks_pane(
            frame,
            app,
            cols[1],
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
    let block = box_block(String::new(), active);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 3 || inner.width < 10 {
        return;
    }

    let pad_x: u16 = if inner.width >= 26 { 2 } else { 1 };
    let pad_s = " ".repeat(pad_x as usize);
    let cw = inner.width.saturating_sub(pad_x * 2) as usize;

    let hdr = Line::from(vec![
        Span::raw(pad_s.clone()),
        Span::styled(
            "playlists",
            Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(format!("{}", playlists.len()), Style::default().fg(COL_MUTED)),
    ]);
    frame.render_widget(
        Paragraph::new(hdr).style(Style::default().bg(COL_PANEL)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let div = Line::from(vec![
        Span::raw(pad_s.clone()),
        Span::styled("─".repeat(cw), Style::default().fg(COL_BORDER)),
    ]);
    frame.render_widget(
        Paragraph::new(div).style(Style::default().bg(COL_PANEL)),
        Rect::new(inner.x, inner.y + 1, inner.width, 1),
    );

    let list_y = inner.y + 2;
    let list_h = inner.height.saturating_sub(2) as usize;
    if list_h == 0 {
        app.playlist_list_scroll = 0;
        return;
    }

    if playlists.is_empty() {
        app.playlist_list_scroll = 0;
        let pad_top = list_h.saturating_sub(2) / 2;
        let mut lines = vec![Line::raw(""); pad_top];
        lines.push(Line::from(vec![
            Span::raw(pad_s.clone()),
            Span::styled("no playlists yet", Style::default().fg(COL_MUTED)),
        ]));
        if list_h >= 2 {
            lines.push(Line::from(vec![
                Span::raw(pad_s),
                Span::styled("press c to create one", Style::default().fg(COL_MUTED)),
            ]));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
            Rect::new(inner.x, list_y, inner.width, list_h as u16),
        );
        return;
    }

    app.playlist_idx = app.playlist_idx.min(playlists.len() - 1);
    let scroll = if app.playlist_idx >= list_h {
        app.playlist_idx + 1 - list_h
    } else {
        0
    };
    app.playlist_list_scroll = scroll;

    let mut lines = Vec::with_capacity(list_h);
    for (idx, pl) in playlists.iter().enumerate().skip(scroll).take(list_h) {
        let is_sel = idx == app.playlist_idx;
        let is_active = app.active_playlist_name.as_deref() == Some(&pl.name);
        let bg = if is_sel && active {
            COL_ROW_ACTIVE
        } else {
            COL_PANEL
        };
        let dot = if is_active { "● " } else { "  " };
        let count_s = format!("{}", pl.tracks.len());
        let name_w = cw.saturating_sub(count_s.len() + 3).max(4);
        let name_str = pad_right(&sanitize_text(&pl.name.to_lowercase()), name_w);
        let used = pad_x as usize + 2 + name_w + 1 + count_s.len();
        let tail = (inner.width as usize).saturating_sub(used);

        lines.push(Line::from(vec![
            Span::styled(pad_s.clone(), Style::default().bg(bg)),
            Span::styled(
                dot,
                Style::default()
                    .bg(bg)
                    .fg(if is_active { COL_ACCENT } else { COL_MUTED }),
            ),
            Span::styled(
                name_str,
                if is_sel || is_active {
                    Style::default()
                        .bg(bg)
                        .fg(COL_TEXT)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().bg(bg).fg(COL_MUTED)
                },
            ),
            Span::styled(" ", Style::default().bg(bg)),
            Span::styled(
                count_s,
                Style::default()
                    .bg(bg)
                    .fg(if is_sel { COL_TEXT } else { COL_MUTED }),
            ),
            Span::styled(" ".repeat(tail), Style::default().bg(bg)),
        ]));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
        Rect::new(inner.x, list_y, inner.width, list_h as u16),
    );
}

fn render_playlist_tracks_pane(
    frame: &mut Frame,
    app: &mut App,
    area: Rect,
    pl: Option<&crate::model::Playlist>,
    active: bool,
) {
    let Some(pl) = pl else {
        let empty: Vec<(usize, &Track)> = Vec::new();
        render_track_table_panel(
            frame,
            app,
            area,
            "playlist",
            Some("0 tracks".to_string()),
            None,
            &empty,
            None,
            None,
            None,
            None,
            "no playlist selected",
            "select a playlist or press c to create one",
            None,
            active,
        );
        return;
    };

    let filter_lc = app.list_filter.trim().to_lowercase();
    let tracks_snapshot: Vec<Track> = pl.tracks.clone();
    let mut rows: Vec<(usize, &Track)> = tracks_snapshot
        .iter()
        .enumerate()
        .filter(|(_, t)| matches_filter(t, &filter_lc))
        .collect();
    sort_tracks(&mut rows, app.sort_col, app.sort_order);

    if !tracks_snapshot.is_empty() {
        app.playlist_track_idx = app.playlist_track_idx.min(tracks_snapshot.len() - 1);
    } else {
        app.playlist_track_idx = 0;
    }

    let cur_id = app.current_track.as_ref().map(|t| t.id.clone());
    render_track_table_panel(
        frame,
        app,
        area,
        &pl.name,
        None,
        None,
        &rows,
        if active {
            Some(app.playlist_track_idx)
        } else {
            None
        },
        cur_id.as_deref(),
        None,
        None,
        if filter_lc.is_empty() {
            "playlist is empty"
        } else {
            "no matching tracks"
        },
        if filter_lc.is_empty() {
            "press a on any track to add it here"
        } else {
            "press esc to clear filter"
        },
        Some("e/r rename (list) · K/J reorder (tracks) · d remove · c create"),
        active,
    );
}

fn centered_rect(mw: u16, mh: u16, area: Rect) -> Rect {
    let w = mw.min(area.width.saturating_sub(2));
    let h = mh.min(area.height.saturating_sub(2));
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

fn render_devices_modal(frame: &mut Frame, app: &App, area: Rect) {
    let w = area.width.saturating_sub(6).clamp(36, 48);
    let h = (app.devices.len().max(1) as u16 + 4).min(area.height.saturating_sub(4));
    let rect = centered_rect(w, h, area);
    frame.render_widget(Clear, rect);
    let block = box_block("audio devices".to_string(), true);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let lines: Vec<Line> = if app.devices.is_empty() {
        vec![Line::from(Span::styled(
            "  loading devices...",
            Style::default().fg(COL_MUTED),
        ))]
    } else {
        app.devices
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let sel = i == app.device_idx;
                let bg = if sel { COL_ROW_ACTIVE } else { COL_PANEL };
                let dot = if d.active { "● " } else { "  " };
                let txt = truncate(
                    &format!("{} ({})", d.label, d.name),
                    inner.width.saturating_sub(4) as usize,
                );
                let tail = (inner.width as usize).saturating_sub(3 + txt.chars().count());
                Line::from(vec![
                    Span::styled(" ", Style::default().bg(bg)),
                    Span::styled(dot, Style::default().bg(bg).fg(COL_ACCENT)),
                    Span::styled(
                        txt,
                        if sel {
                            Style::default()
                                .bg(bg)
                                .fg(COL_TEXT)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                                .bg(bg)
                                .fg(if d.active { COL_ACCENT } else { COL_MUTED })
                        },
                    ),
                    Span::styled(" ".repeat(tail), Style::default().bg(bg)),
                ])
            })
            .collect()
    };
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
        inner,
    );
}

fn render_prompt_modal(frame: &mut Frame, app: &App, area: Rect) {
    let Some(ref mode) = app.prompt_mode else {
        return;
    };
    let q_len = if !app.queue.is_empty() {
        app.queue.len()
    } else {
        app.tracks.len()
    };
    let title = match mode {
        PromptMode::CreatePlaylist => "create playlist".to_string(),
        PromptMode::SaveQueue => format!("save queue ({q_len} tracks)"),
        PromptMode::AddNewPlaylist => "new playlist".to_string(),
        PromptMode::RenamePlaylist(old) => format!("rename '{old}'"),
    };
    let display_val = sanitize_text(&app.prompt_text);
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
                format!(" {}", truncate("name", iw)),
                Style::default().fg(COL_MUTED),
            )),
            Line::from(Span::styled(
                format!(" {}", truncate(&format!("› {display_val}▏"), iw)),
                Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
            )),
            Line::raw(""),
            Line::from(Span::styled(
                format!(
                    " {}",
                    truncate("enter confirm · ctrl+u clear · esc cancel", iw)
                ),
                Style::default().fg(COL_MUTED),
            )),
        ])
        .style(Style::default().bg(COL_PANEL)),
        inner,
    );
}

fn render_add_picker_modal(frame: &mut Frame, app: &mut App, area: Rect) {
    let playlists = app.store.playlists();
    let mut items: Vec<String> = playlists
        .iter()
        .map(|pl| format!("{} ({})", sanitize_text(&pl.name), pl.tracks.len()))
        .collect();
    items.push("+ create new playlist...".to_string());

    let mw = area.width.saturating_sub(6).clamp(38, 58);
    let mh = (area.height.saturating_sub(2)).min((items.len() + 5) as u16);
    if mh < 7 || mw < 30 {
        return;
    }
    let modal = centered_rect(mw, mh, area);
    frame.render_widget(Clear, modal);
    let block = box_block("add to playlist".to_string(), true);
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    let iw = inner.width.saturating_sub(2) as usize;
    let track_label = app
        .add_target
        .as_ref()
        .map(|t| sanitize_text(&t.title))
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
        Style::default().fg(COL_MUTED),
    ))];
    for i in 0..list_h {
        let idx = scroll + i;
        if let Some(item) = items.get(idx) {
            let is_sel = idx == app.add_picker_idx;
            let bg = if is_sel { COL_ROW_ACTIVE } else { COL_PANEL };
            let dot = if is_sel { "● " } else { "  " };
            let txt = truncate(item, iw.saturating_sub(2));
            let tail = (inner.width as usize).saturating_sub(3 + txt.chars().count());
            lines.push(Line::from(vec![
                Span::styled(" ", Style::default().bg(bg)),
                Span::styled(
                    dot,
                    Style::default()
                        .bg(bg)
                        .fg(if is_sel { COL_ACCENT } else { COL_MUTED }),
                ),
                Span::styled(
                    txt,
                    if is_sel {
                        Style::default()
                            .bg(bg)
                            .fg(COL_TEXT)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().bg(bg).fg(COL_TEXT)
                    },
                ),
                Span::styled(" ".repeat(tail), Style::default().bg(bg)),
            ]));
        } else {
            lines.push(Line::raw(""));
        }
    }
    lines.push(Line::from(Span::styled(
        format!(" {}", truncate("j/k move · enter add · esc cancel", iw)),
        Style::default().fg(COL_MUTED),
    )));
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
        inner,
    );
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
    let block = box_block(format!("search history ({})", matches.len()), true);
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    let iw = inner.width.saturating_sub(2) as usize;

    let clean_filter = sanitize_text(&app.history_filter);
    let (filter_line, filter_style) = if clean_filter.is_empty() {
        (
            "› ▏ filter past searches...".to_string(),
            Style::default().fg(COL_MUTED),
        )
    } else {
        (
            format!("› {clean_filter}▏"),
            Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
        )
    };

    let list_h = inner.height.saturating_sub(2).max(1) as usize;
    let mut lines = vec![Line::from(Span::styled(
        format!(" {}", truncate(&filter_line, iw)),
        filter_style,
    ))];

    if matches.is_empty() {
        let empty_msg = if app.store.search_history().is_empty() {
            "no saved searches yet"
        } else {
            "no matching past searches"
        };
        lines.push(Line::from(Span::styled(
            format!(" {}", truncate(empty_msg, iw)),
            Style::default().fg(COL_MUTED),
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
                let bg = if is_sel { COL_ROW_ACTIVE } else { COL_PANEL };
                let dot = if is_sel { "● " } else { "  " };
                let txt = truncate(&sanitize_text(q), iw.saturating_sub(2));
                let tail = (inner.width as usize).saturating_sub(3 + txt.chars().count());
                lines.push(Line::from(vec![
                    Span::styled(" ", Style::default().bg(bg)),
                    Span::styled(
                        dot,
                        Style::default()
                            .bg(bg)
                            .fg(if is_sel { COL_ACCENT } else { COL_MUTED }),
                    ),
                    Span::styled(
                        txt,
                        if is_sel {
                            Style::default()
                                .bg(bg)
                                .fg(COL_TEXT)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().bg(bg).fg(COL_TEXT)
                        },
                    ),
                    Span::styled(" ".repeat(tail), Style::default().bg(bg)),
                ]));
            } else {
                lines.push(Line::raw(""));
            }
        }
    }

    lines.push(Line::from(Span::styled(
        format!(
            " {}",
            truncate("↑/↓ select · enter run · ctrl+d delete · esc close", iw)
        ),
        Style::default().fg(COL_MUTED),
    )));
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
        inner,
    );
}

fn render_help_modal(frame: &mut Frame, app: &mut App, area: Rect) {
    let entries: &[(&str, &str)] = &[
        ("SECTION", "navigation & views"),
        ("j / k  or  ↑ / ↓", "move selection up / down"),
        ("enter", "play track / switch playlist"),
        ("1 – 5", "open quick mix 1–5 from home"),
        ("H / h", "go to home dashboard"),
        ("t", "go to tracks results view"),
        ("Q", "open track queue manager"),
        ("P", "open playlists manager"),
        ("b", "save / unsave selected or playing track"),
        ("SECTION", "track queue"),
        ("e / E", "add track to queue / play next"),
        ("K / J  or  [ / ]", "move queued track up / down"),
        ("d / delete", "remove selected track from queue"),
        ("C", "clear upcoming tracks from queue"),
        ("SECTION", "playlists"),
        ("c / S", "create playlist / save queue as playlist"),
        ("e / r (in list)", "rename selected playlist"),
        ("K / J (in tracks)", "reorder track in playlist"),
        ("a / d", "add track to playlist / delete item"),
        ("tab", "switch focus or cycle tracks / queue"),
        ("SECTION", "search & history"),
        ("/", "filter current track list"),
        ("ctrl+f", "search youtube music or playlist url"),
        ("R  or  ctrl+r", "searchable query history"),
        ("↑ / ↓ (in search)", "cycle matching past queries"),
        ("ctrl+u  /  esc", "clear search text / cancel typing"),
        ("SECTION", "playback & system volume"),
        ("space", "play / pause"),
        ("n / p", "next / previous track"),
        ("← / →", "seek -5s / +5s"),
        ("v", "focus interactive volume slider"),
        ("m", "toggle mute / unmute (system-synced)"),
        ("+ / -", "volume +5% / -5% (system-synced)"),
        ("0", "replay current track from 00:00"),
        ("s / r", "toggle shuffle / cycle repeat (off → all → one)"),
        ("z", "cycle sleep timer (off → 15m → 30m → 60m → eot)"),
        ("D", "open audio output devices modal"),
        ("A / N", "toggle auto-radio / loudness normalization"),
        ("L", "toggle live synced lyrics (j/k scroll, enter seek)"),
        ("mouse", "scroll lists · click select/play · click bar seek"),
        ("SECTION", "general"),
        ("?", "toggle this help modal"),
        ("q", "quit zither"),
    ];

    let mw = area.width.saturating_sub(6).clamp(44, 66);
    let mh = area.height.saturating_sub(2).min((entries.len() + 4) as u16);
    if mh < 8 || mw < 36 {
        return;
    }
    let modal = centered_rect(mw, mh, area);
    frame.render_widget(Clear, modal);
    let block = box_block("help — keyboard shortcuts".to_string(), true);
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
                Style::default()
                    .fg(COL_ACCENT)
                    .add_modifier(Modifier::BOLD),
            )));
        } else {
            lines.push(Line::from(vec![
                Span::styled(
                    format!(" {}  ", pad_right(key, key_w)),
                    Style::default().fg(COL_TEXT).add_modifier(Modifier::BOLD),
                ),
                Span::styled(truncate(desc, desc_w), Style::default().fg(COL_MUTED)),
            ]));
        }
    }
    let footer = if max_scroll > 0 {
        "j/k scroll · ?, esc, or enter to close"
    } else {
        "press ?, esc, or enter to close"
    };
    lines.push(Line::from(Span::styled(
        format!(" {}", truncate(footer, iw)),
        Style::default().fg(COL_MUTED),
    )));
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(COL_PANEL)),
        inner,
    );
}
