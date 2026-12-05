//! Drawing. Pure function of App state; records clickable regions in `app.hits`.

use crate::theme::p;
use crate::app::{App, Conn, Focus, Hits, Load, Row, View};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};
use soloplay_core::library::{PlaylistTracks, Section};
use soloplay_core::{Repeat, Status};

// Palette (themes arrive in milestone 5).

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn draw(f: &mut Frame, app: &mut App) {
    let mut hits = Hits::default();
    let screen = f.area();
    // Where the album cover goes: a card above Up Next when that column is
    // shown and tall enough for a useful card, otherwise a thumbnail in the
    // player bar (which grows a little if the window has the height).
    let has_art = app.cfg.album_art && app.art.as_ref().is_some_and(|a| a.img.is_some());
    let queue_shown = app.show_queue && screen.width >= 120;
    let body_h = screen.height.saturating_sub(1 + 5 + 1);
    let art_in_queue = has_art && queue_shown && body_h >= MIN_ART_CARD + MIN_QUEUE;
    let art_in_player = has_art && !art_in_queue && screen.width >= 50;
    let player_h = if art_in_player && screen.height >= 22 { 7 } else { 5 };
    let [header, body, player, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(player_h),
        Constraint::Length(1),
    ])
    .areas(screen);

    draw_header(f, app, header);

    let side_w = if body.width >= 80 { 26 } else { 0 };
    let queue_w = if queue_shown { 42 } else { 0 };
    let [side, content, queue] = Layout::horizontal([
        Constraint::Length(side_w),
        Constraint::Min(20),
        Constraint::Length(queue_w),
    ])
    .areas(body);
    if side.width > 0 {
        draw_sidebar(f, app, side, &mut hits);
    }
    hits.content = content;
    if !draw_status(f, app, content) {
        draw_content(f, app, content, &mut hits);
    }
    if queue.width > 0 {
        // Album art card on top of Up Next, when there's art and room.
        let q = if art_in_queue {
            // Ideal: a square cover as wide as the column. In short windows
            // shrink it (it stays square, centered) and leave Up Next its rows.
            let rpc = app.art.as_ref().map(|a| a.rows_per_col()).unwrap_or(0.5);
            let img_h = (((queue.width - 2) as f32) * rpc).round() as u16;
            let h = (img_h + 4).min(queue.height.saturating_sub(MIN_QUEUE)).max(MIN_ART_CARD);
            let [top, rest] = Layout::vertical([Constraint::Length(h), Constraint::Min(5)]).areas(queue);
            draw_art(f, app, top);
            rest
        } else {
            queue
        };
        hits.queue = q;
        draw_queue(f, app, q);
    }
    draw_player(f, app, player, art_in_player, &mut hits);
    draw_footer(f, app, footer);
    app.hits = hits;

    if app.help {
        draw_help(f);
    }
    if app.menu.is_some() {
        draw_menu(f, app);
    }
}

fn draw_menu(f: &mut Frame, app: &mut App) {
    let Some(m) = app.menu.as_mut() else { return };
    let screen = f.area();
    let label_w = m.items.iter().map(|i| unicode_width::UnicodeWidthStr::width(i.label.as_str())).max().unwrap_or(10);
    let hint_w = m.items.iter().map(|i| i.hint.len()).max().unwrap_or(0);
    let palette = m.query.is_some();
    let w = if palette { 56 } else { (label_w + hint_w + 8).clamp(24, 54) as u16 }.min(screen.width);
    let list_h = m.items.len().min(if palette { 14 } else { 12 }) as u16;
    let h = (list_h + 2 + if palette { 2 } else { 0 }).min(screen.height);
    let r = match m.at {
        Some((x, y)) => {
            let x = x.min(screen.width.saturating_sub(w));
            let y = if y + h > screen.height { y.saturating_sub(h) } else { y + 1 };
            Rect::new(x, y, w, h)
        }
        None => {
            let [r] = Layout::horizontal([Constraint::Length(w)]).flex(Flex::Center).areas(screen);
            let [r] = Layout::vertical([Constraint::Length(h)]).flex(Flex::Center).areas(r);
            r
        }
    };
    f.render_widget(Clear, r);
    let block = panel(&m.title).border_style(Style::new().fg(p().accent));
    let mut inner = block.inner(r);
    f.render_widget(block, r);
    if let Some(q) = &m.query {
        let line = Line::from(vec![" › ".fg(p().accent).bold(), Span::from(q.clone()).fg(p().text).bold(), "▏".fg(p().accent)]);
        f.render_widget(Paragraph::new(line).style(Style::new().bg(p().sel_bg)), Rect::new(inner.x, inner.y, inner.width, 1));
        inner.y += 2;
        inner.height = inner.height.saturating_sub(2);
    }
    let rows = inner.height as usize;
    let start = m.sel.saturating_sub(rows.saturating_sub(1));
    m.rows = Rect::new(inner.x, inner.y, inner.width, rows.min(m.shown.len().saturating_sub(start)) as u16);
    let iw = inner.width as usize;
    let lines: Vec<Line> = m.shown.iter().enumerate().skip(start).take(rows)
        .map(|(n, &i)| {
            let it = &m.items[i];
            let sel = n == m.sel;
            let hint = format!("{} ", it.hint);
            let lw = iw.saturating_sub(hint.len() + 1);
            let st = if sel { Style::new().fg(p().on_accent).bg(p().accent).bold() } else { Style::new().fg(p().text) };
            Line::from(vec![
                Span::from(format!(" {}", cell(&it.label, lw))).style(st),
                Span::from(hint).style(if sel { st } else { Style::new().fg(p().faint) }),
            ])
        })
        .collect();
    if lines.is_empty() {
        f.render_widget(Paragraph::new(" no matching command".fg(p().faint)), inner);
    } else {
        f.render_widget(Paragraph::new(lines), inner);
    }
}

fn draw_sidebar(f: &mut Frame, app: &App, area: Rect, hits: &mut Hits) {
    let focused = app.focus == Focus::Sidebar;
    let block = panel("Library").border_style(Style::new().fg(if focused { p().accent } else { p().faint }));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let current = match (&app.stack[0].view, &app.nav().view) {
        (_, View::Search) => None,
        (View::Section(s), _) => Some(*s),
        _ => None,
    };
    let icons = ["♥", "≡", "◉", "✦", "◎"];
    {
        let r = Rect::new(inner.x, inner.y, inner.width, 1);
        hits.sidebar.push((r, None));
        let on = app.nav().view == View::Search;
        let label = " ⌕ Search";
        let pad = (inner.width as usize).saturating_sub(label.chars().count() + 2);
        let mut line = Line::from(vec![
            Span::styled(label, if on { Style::new().fg(p().accent).bold() } else { Style::new().fg(p().text) }),
            " ".repeat(pad).into(),
            "/ ".fg(p().dim),
        ]);
        if on {
            line = line.style(Style::new().bg(p().sel_bg_dim));
        }
        f.render_widget(Paragraph::new(line), r);
    }
    for (i, s) in Section::ALL.iter().enumerate() {
        let y = inner.y + 2 + i as u16 * 2;
        if y >= inner.bottom() {
            break;
        }
        let r = Rect::new(inner.x, y, inner.width, 1);
        hits.sidebar.push((r, Some(*s)));
        let is_cur = current == Some(*s);
        let is_sel = focused && app.side_sel == i;
        let count = if app.refreshing.contains(s) && app.lib.count(*s) == 0 {
            spinner().to_owned()
        } else {
            app.lib.count(*s).to_string()
        };
        let label = format!(" {} {}", icons[i], s.label());
        let pad = (inner.width as usize).saturating_sub(label.chars().count() + count.len() + 1);
        let style = if is_cur { Style::new().fg(p().accent).bold() } else { Style::new().fg(p().text) };
        let mut line = Line::from(vec![
            Span::styled(label, style),
            " ".repeat(pad).into(),
            Span::from(count).fg(if app.refreshing.contains(s) { p().accent2 } else { p().dim }),
            " ".into(),
        ]);
        if is_sel {
            line = line.style(Style::new().bg(p().sel_bg));
        } else if is_cur {
            line = line.style(Style::new().bg(p().sel_bg_dim));
        }
        f.render_widget(Paragraph::new(line), r);
    }
    // Number hints at the bottom.
    let hint_y = inner.bottom().saturating_sub(1);
    if hint_y > inner.y + 10 {
        f.render_widget(
            Paragraph::new(Line::from(vec!["1-5".fg(p().accent), " jump  ".fg(p().faint), "tab".fg(p().accent), " focus".fg(p().faint)])),
            Rect::new(inner.x + 1, hint_y, inner.width.saturating_sub(1), 1),
        );
    }
}

/// Pairing / connection problems take over the content area. Returns true if drawn.
fn draw_status(f: &mut Frame, app: &App, area: Rect) -> bool {
    let lines: Vec<Line> = match (&app.conn, app.logged_in()) {
        (Conn::Expired, _) => vec![
            Line::from("This Soloist build has expired.").fg(p().err).bold(),
            Line::from(""),
            Line::from("Quit and run  soloplay update  to get the latest build from Spotify.").fg(p().dim),
        ],
        (Conn::Down(why), _) => vec![
            Line::from("Can't reach Soloist").fg(p().err).bold(),
            Line::from(""),
            Line::from(why.clone()).fg(p().dim),
        ],
        (Conn::Up { .. }, false) if app.auth.is_some() => vec![
            Line::from("Connect your Spotify account").fg(p().text).bold(),
            Line::from(""),
            Line::from("Open Spotify on your phone or computer,").fg(p().dim),
            Line::from(vec!["tap the devices icon and choose ".fg(p().dim), app.device_name.clone().fg(p().accent).bold()]),
            Line::from("(once per computer)").fg(p().faint),
            Line::from(""),
            Line::from(format!("{} waiting…", spinner())).fg(p().dim),
        ],
        _ => return false,
    };
    let block = panel("soloplay");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let h = lines.len() as u16;
    let [mid] = Layout::vertical([Constraint::Length(h)]).flex(Flex::Center).areas(inner);
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center).wrap(Wrap { trim: true }), mid);
    true
}

fn draw_content(f: &mut Frame, app: &mut App, area: Rect, hits: &mut Hits) {
    let focused = app.focus == Focus::Content;
    // Title: breadcrumb with a clickable back arrow.
    let crumbs: Vec<String> = app.stack.iter().map(|n| n.view.title()).collect();
    let mut title = vec![Span::from(" ")];
    let can_back = app.stack.len() > 1;
    if can_back {
        title.push("‹ ".fg(p().accent).bold());
    }
    for (i, c) in crumbs.iter().enumerate() {
        if i > 0 {
            title.push(" › ".fg(p().faint));
        }
        let last = i + 1 == crumbs.len();
        title.push(Span::from(truncate(c, 40)).style(if last { Style::new().fg(p().text).bold() } else { Style::new().fg(p().dim) }));
    }
    let subtitle = subtitle(app);
    if !subtitle.is_empty() {
        title.push(format!("  {subtitle}").fg(p().faint));
    }
    title.push(" ".into());
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if focused { p().accent } else { p().faint }))
        .title(Line::from(title));
    let mut inner = block.inner(area);
    f.render_widget(block, area);
    if can_back {
        hits.back = Rect::new(area.x + 1, area.y, 3, 1);
    }

    if app.nav().view == View::Lyrics {
        draw_lyrics(f, app, inner);
        return;
    }

    // Search box on top / filter line at the bottom.
    let is_search = app.nav().view == View::Search;
    if is_search && inner.height > 3 {
        let r = Rect::new(inner.x, inner.y, inner.width, 1);
        let editing = app.search.editing;
        let q = &app.search.query;
        let line = Line::from(vec![
            " ⌕ ".fg(p().accent).bold(),
            if q.is_empty() && !editing { "press / or click to search".fg(p().faint) } else { Span::from(q.clone()).fg(p().text).bold() },
            if editing { "▏".fg(p().accent) } else { "".into() },
        ])
        .style(Style::new().bg(if editing { p().sel_bg } else { p().sel_bg_dim }));
        f.render_widget(Paragraph::new(line), r);
        hits.input = r;
        inner = Rect::new(inner.x, inner.y + 2, inner.width, inner.height - 2);
    } else if app.nav().filtering() && inner.height > 2 {
        let r = Rect::new(inner.x, inner.bottom() - 1, inner.width, 1);
        let n = if app.nav().filter.is_empty() { String::new() } else { format!("  {} matches", app.rows().iter().filter(|r| !matches!(r, Row::Note(_))).count()) };
        let line = Line::from(vec![
            " filter ".fg(p().accent).bold(),
            Span::from(app.nav().filter.clone()).fg(p().text),
            if app.nav().filter_editing { "▏".fg(p().accent) } else { "".into() },
            n.fg(p().faint),
            "   esc clears".fg(p().faint),
        ])
        .style(Style::new().bg(p().sel_bg_dim));
        f.render_widget(Paragraph::new(line), r);
        hits.input = r;
        inner.height -= 1;
    }

    let height = inner.height as usize;
    let n = app.rows().len();
    let (sel, mut scroll) = (app.nav().sel, app.nav().scroll);
    // Keep the selection visible (with a little margin) when it moves.
    let margin = 2.min(height / 4);
    if sel < scroll + margin {
        scroll = sel.saturating_sub(margin);
    } else if sel + margin >= scroll + height {
        scroll = (sel + margin + 1).saturating_sub(height);
    }
    scroll = scroll.min(n.saturating_sub(height.min(n)));
    app.nav_mut().scroll = scroll;
    hits.content_rows = inner;
    let playing = app.playing_uri().map(str::to_owned);
    let w = inner.width as usize;
    let rows = app.rows();
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .skip(scroll)
        .take(height)
        .map(|(i, r)| {
            let line = render_row(r, w, playing.as_deref());
            if i == sel {
                line.style(Style::new().bg(if focused { p().sel_bg } else { p().sel_bg_dim }))
            } else {
                line
            }
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);

    // Scrollbar hint.
    if n > height && inner.width > 2 {
        let track_h = inner.height as usize;
        let thumb = (track_h * track_h / n).max(1);
        let pos = (track_h - thumb) * scroll / (n - height).max(1);
        for y in 0..track_h {
            let ch = if y >= pos && y < pos + thumb { "┃" } else { "│" };
            let color = if y >= pos && y < pos + thumb { p().dim } else { p().faint };
            f.render_widget(Paragraph::new(ch).fg(color), Rect::new(area.right() - 1, inner.y + y as u16, 1, 1));
        }
    }
}

fn draw_lyrics(f: &mut Frame, app: &App, area: Rect) {
    let center = |f: &mut Frame, lines: Vec<Line>| {
        let h = (lines.len() as u16).min(area.height);
        let r = Rect::new(area.x, area.y + area.height.saturating_sub(h) / 2, area.width, h);
        f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), r);
    };
    let Some(t) = app.pb.as_ref().and_then(|p| p.item.as_ref()) else {
        return center(f, vec![Line::from("Nothing playing".fg(p().dim))]);
    };
    let w = area.width.saturating_sub(4) as usize;
    match app.lyrics.get(&t.uri) {
        None | Some(Load::Loading) => center(f, vec![Line::from(format!("{} looking up lyrics", spinner()).fg(p().dim))]),
        Some(Load::Failed(e)) => center(f, vec![
            Line::from("Couldn't load lyrics".fg(p().err)),
            Line::from(truncate(e, w).fg(p().faint)),
        ]),
        Some(Load::Ready(None)) => center(f, vec![
            Line::from("No lyrics found for this song".fg(p().dim)),
            Line::from("lyrics come from lrclib.net, a community database".fg(p().faint)),
        ]),
        Some(Load::Ready(Some(l))) if l.instrumental => center(f, vec![Line::from("♪  instrumental  ♪".fg(p().dim))]),
        Some(Load::Ready(Some(l))) if !l.synced.is_empty() => {
            let now = app.pb.as_ref().map(|p| p.position_now()).unwrap_or(0);
            let cur = l.line_at(now);
            // Keep the current line a third of the way down.
            let anchor = (area.height / 3) as i64;
            let start = cur.map_or(0, |c| c as i64) - anchor;
            let lines: Vec<Line> = (0..area.height as i64)
                .map(|row| {
                    let i = start + row;
                    if i < 0 || i as usize >= l.synced.len() {
                        return Line::from("");
                    }
                    let text = &l.synced[i as usize].1;
                    let text = if text.is_empty() { "♪" } else { text.as_str() };
                    let d = cur.map_or(99, |c| (i - c as i64).unsigned_abs());
                    let st = match d {
                        0 => Style::new().fg(p().accent).bold(),
                        1 => Style::new().fg(p().text),
                        2..=3 => Style::new().fg(p().dim),
                        _ => Style::new().fg(p().faint),
                    };
                    Line::from(Span::from(truncate(text, w)).style(st))
                })
                .collect();
            f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
        }
        Some(Load::Ready(Some(l))) => {
            let mut lines = vec![Line::from("not synced to the song".fg(p().faint)), Line::from("")];
            lines.extend(l.plain.iter().map(|s| Line::from(truncate(s, w).fg(p().text))));
            f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
        }
    }
}

fn subtitle(app: &App) -> String {
    match &app.nav().view {
        View::Section(s) => {
            let c = app.lib.count(*s);
            if app.refreshing.contains(s) { format!("{c} · {} syncing", spinner()) } else { format!("{c}") }
        }
        View::Playlist(p) => {
            let restricted = matches!(app.playlists.get(&p.id), Some(Load::Ready(PlaylistTracks::Restricted)));
            format!("by {} · {} songs{}", p.owner, p.total, if restricted { " · followed" } else { "" })
        }
        View::Album(a) => format!("{} · {} · {} tracks", a.artists.join(", "), a.year, a.total),
        View::Artist(_) => "releases".into(),
        View::Show(s) => format!("{} · {} episodes", s.publisher, s.total),
        View::Search => match &app.search.remote {
            Some(Load::Loading) => format!("{} searching Spotify", spinner()),
            _ if app.search.query.is_empty() => String::new(),
            _ => format!("{} library matches", app.search.local.len()),
        },
        View::Lyrics => {
            let t = app.pb.as_ref().and_then(|p| p.item.as_ref());
            let synced = t.and_then(|t| app.lyrics.get(&t.uri)).is_some_and(|l| matches!(l, Load::Ready(Some(l)) if !l.synced.is_empty()));
            match t {
                Some(t) => format!("{} · {}{}", t.title, t.artists.join(", "), if synced { " · synced" } else { "" }),
                None => String::new(),
            }
        }
    }
}

/// Lay out "left … right" in exactly `w` columns.
fn columns<'a>(mut left: Vec<Span<'a>>, right: Vec<Span<'a>>, w: usize) -> Line<'a> {
    let lw: usize = left.iter().map(|s| s.width()).sum();
    let rw: usize = right.iter().map(|s| s.width()).sum();
    if lw + rw < w {
        left.push(" ".repeat(w - lw - rw).into());
    }
    left.extend(right);
    Line::from(left)
}

fn render_row<'a>(r: &Row<'a>, w: usize, playing: Option<&str>) -> Line<'a> {
    match r {
        Row::PlayAll => Line::from(vec![" ".into(), " ▶ Play ".fg(p().on_accent).bg(p().accent).bold(), "  enter · double-click".fg(p().faint)]),
        Row::Loading => Line::from(format!(" {} loading…", spinner())).fg(p().dim),
        Row::Note(t) => Line::from(format!(" {}", truncate(t, w.saturating_sub(1)))).fg(p().dim).italic(),
        Row::Header(h) => Line::from(vec![" ".into(), Span::from(h.to_uppercase()).fg(p().accent2).bold()]),
        Row::Track { t, n, .. } => {
            let is_playing = playing == Some(t.uri.as_str());
            let num = if is_playing { format!("{:>4} ", "▶") } else { format!("{n:>4} ") };
            let time = format!(" {:>7} ", fmt_ms(t.duration_ms));
            let room = w.saturating_sub(num.chars().count() + time.len());
            let (tw, aw, alw) = if room >= 70 {
                (room * 45 / 100, room * 28 / 100, room - room * 45 / 100 - room * 28 / 100)
            } else {
                (room * 60 / 100, room - room * 60 / 100, 0)
            };
            let title_style = if is_playing { Style::new().fg(p().accent).bold() } else { Style::new().fg(p().text) };
            let mut spans = vec![
                Span::from(num).fg(if is_playing { p().accent } else { p().faint }),
                Span::styled(cell(&t.title, tw), title_style),
                Span::from(cell(&t.artists_joined(), aw)).fg(p().dim),
            ];
            if alw > 0 {
                spans.push(Span::from(cell(&t.album, alw)).fg(p().faint));
            }
            spans.push(Span::from(time).fg(p().faint));
            Line::from(spans)
        }
        Row::Playlist(pl) => columns(
            vec![" ≡ ".fg(p().accent2), Span::from(cell(&pl.name, w.saturating_sub(46).max(10))).fg(p().text), Span::from(cell(&pl.owner, 18)).fg(p().dim)],
            vec![(if pl.listable { "         " } else { "followed " }).fg(p().faint), format!("{:>5} songs ", pl.total).fg(p().faint)],
            w,
        ),
        Row::Album(a) => columns(
            vec![" ◉ ".fg(p().accent2), Span::from(cell(&a.name, w.saturating_sub(46).max(10))).fg(p().text), Span::from(cell(&a.artists.join(", "), 24)).fg(p().dim)],
            vec![format!("{:>4}  {:>3} tracks ", a.year, a.total).fg(p().faint)],
            w,
        ),
        Row::Artist(a) => Line::from(vec![" ✦ ".fg(p().accent2), Span::from(a.name.clone()).fg(p().text)]),
        Row::Show(s) => columns(
            vec![" ◎ ".fg(p().accent2), Span::from(cell(&s.name, w.saturating_sub(40).max(10))).fg(p().text), Span::from(cell(&s.publisher, 22)).fg(p().dim)],
            vec![format!("{} episodes ", s.total).fg(p().faint)],
            w,
        ),
        Row::Episode(e) => {
            let is_playing = playing == Some(e.uri.as_str());
            let status = if e.fully_played {
                "✓ played".to_owned()
            } else if e.resume_ms > 0 {
                format!("{} left", fmt_ms(e.duration_ms.saturating_sub(e.resume_ms)))
            } else {
                fmt_ms(e.duration_ms)
            };
            columns(
                vec![
                    if is_playing { " ▶ ".fg(p().accent) } else { "   ".into() },
                    Span::from(cell(&e.name, w.saturating_sub(30).max(10))).style(if is_playing { Style::new().fg(p().accent).bold() } else if e.fully_played { Style::new().fg(p().dim) } else { Style::new().fg(p().text) }),
                ],
                vec![format!("{}  ", e.release_date).fg(p().faint), format!("{status:>11} ").fg(if e.resume_ms > 0 && !e.fully_played { p().accent2 } else { p().faint })],
                w,
            )
        }
    }
}

pub fn spinner() -> &'static str {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    SPINNER[(t.as_millis() / 100) as usize % SPINNER.len()]
}

pub fn fmt_ms(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let left = Line::from(vec![" ♪ ".fg(p().accent).bold(), "soloplay".fg(p().text).bold()]);
    let status = match &app.conn {
        Conn::Starting => vec![Span::from(spinner()).fg(p().warn), " starting Soloist ".fg(p().dim)],
        Conn::Up { owned } => {
            let dot = if app.logged_in() { "●".fg(p().accent2) } else { "●".fg(p().warn) };
            let mut v = vec![dot, format!(" {} ", app.device_name).fg(p().text)];
            if !owned {
                v.push("(attached) ".fg(p().dim));
            }
            v
        }
        Conn::Down(_) => vec![Span::from(spinner()).fg(p().err), " reconnecting ".fg(p().err)],
        Conn::Expired => vec!["✕".fg(p().err), " Soloist expired ".fg(p().err)],
    };
    f.render_widget(Paragraph::new(left), area);
    f.render_widget(Paragraph::new(Line::from(status)).alignment(Alignment::Right), area);
}

fn panel(title: &str) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(p().faint))
        .title(Line::from(format!(" {title} ")).fg(p().dim))
}

fn draw_art(f: &mut Frame, app: &mut App, area: Rect) {
    let block = panel("Now Playing");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [img_area, _, info] = Layout::vertical([Constraint::Min(1), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
    if let Some(proto) = app.art.as_mut().and_then(|a| a.protocol_for(img_area)) {
        let sz = proto.size();
        let x = img_area.x + img_area.width.saturating_sub(sz.width) / 2;
        let r = Rect::new(x, img_area.y, sz.width.min(img_area.width), sz.height.min(img_area.height));
        f.render_widget(ratatui_image::Image::new(proto), r);
    }
    if let Some(t) = app.pb.as_ref().and_then(|p| p.item.as_ref()) {
        let w = info.width as usize;
        let title = truncate(&t.title, w);
        let line = Line::from(vec![title.clone().fg(p().text).bold()]);
        f.render_widget(Paragraph::new(line).alignment(Alignment::Center), info);
    }
}

fn draw_queue(f: &mut Frame, app: &App, area: Rect) {
    let title = format!("Up Next · {}", app.upcoming.len());
    let block = panel(&title);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if app.upcoming.is_empty() {
        f.render_widget(Paragraph::new("Queue is empty").fg(p().faint).alignment(Alignment::Center), inner);
        return;
    }
    let w = inner.width as usize;
    let lines: Vec<Line> = app
        .upcoming
        .iter()
        .enumerate()
        .skip(app.queue_scroll)
        .take(inner.height as usize)
        .map(|(i, e)| {
            let t = &e.track;
            let num = format!("{:>3} ", i + 1);
            let mark = if e.source == "queue" { "+ " } else { "  " };
            let dur = format!(" {}", fmt_ms(t.duration_ms));
            let room = w.saturating_sub(num.len() + mark.len() + dur.len());
            let title = truncate(&t.title, room);
            let tw = unicode_width::UnicodeWidthStr::width(title.as_str());
            let artists = truncate(&format!(" · {}", t.artists_joined()), room.saturating_sub(tw));
            let pad = room.saturating_sub(tw + unicode_width::UnicodeWidthStr::width(artists.as_str()));
            Line::from(vec![
                num.fg(p().faint),
                mark.fg(p().accent2),
                title.fg(p().text),
                artists.fg(p().dim),
                " ".repeat(pad).into(),
                dur.fg(p().faint),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

/// Truncate to `max` terminal columns (not chars: CJK, emoji and some
/// scripts are wider), adding an ellipsis when cut.
fn truncate(s: &str, max: usize) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    if s.width() <= max {
        return s.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw > max - 1 {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

/// Pad/truncate to exactly `width` columns.
fn cell(s: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthStr;
    let t = truncate(s, width.saturating_sub(1));
    let pad = width.saturating_sub(t.width());
    format!("{t}{}", " ".repeat(pad))
}

/// Smallest useful cover card (5 image rows + title + borders) and the
/// fewest rows Up Next keeps below it.
const MIN_ART_CARD: u16 = 9;
const MIN_QUEUE: u16 = 6;

fn draw_player(f: &mut Frame, app: &mut App, area: Rect, thumb: bool, hits: &mut Hits) {
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(p().faint));
    let mut inner = block.inner(area);
    f.render_widget(block, area);
    if thumb {
        // Square thumbnail on the left, as tall as the bar.
        let rpc = app.art.as_ref().map(|a| a.rows_per_col()).unwrap_or(0.5);
        let w = ((inner.height as f32 / rpc).round() as u16).min(inner.width / 4);
        let r = Rect::new(inner.x, inner.y, w, inner.height);
        if let Some(proto) = app.art.as_mut().and_then(|a| a.protocol_for(r)) {
            let sz = proto.size();
            let y = r.y + r.height.saturating_sub(sz.height) / 2;
            f.render_widget(ratatui_image::Image::new(proto), Rect::new(r.x, y, sz.width.min(r.width), sz.height.min(r.height)));
        }
        inner.x += w + 2;
        inner.width = inner.width.saturating_sub(w + 2);
    }
    let app = &*app;
    let [row1, _, row3] = Layout::vertical([Constraint::Length(1); 3]).flex(Flex::Center).areas(inner);

    let pb = app.pb.as_ref();
    let item = pb.and_then(|p| p.item.as_ref());
    let playing = pb.is_some_and(|p| p.status == Status::Playing);
    let buffering = pb.is_some_and(|p| p.status == Status::Buffering);

    // --- controls, centered
    let on = |b: bool| if b { Style::new().fg(p().accent).bold() } else { Style::new().fg(p().dim) };
    let repeat = app.repeat();
    let buttons: [(&str, Style); 5] = [
        ("⇄", on(pb.is_some_and(|p| p.shuffle))),
        ("|◀", Style::new().fg(p().text)),
        (if buffering { spinner() } else if playing { "▮▮" } else { "▶" }, Style::new().fg(p().on_accent).bg(p().accent).bold()),
        ("▶|", Style::new().fg(p().text)),
        (if repeat == Repeat::Track { "↻1" } else { "↻" }, on(repeat != Repeat::Off)),
    ];
    let gap = 2u16;
    let widths: Vec<u16> = buttons.iter().map(|(s, _)| Span::from(*s).width() as u16 + 2).collect();
    let total: u16 = widths.iter().sum::<u16>() + gap * 4;
    let mut x = row1.x + row1.width.saturating_sub(total) / 2;
    let mut rects = [Rect::default(); 5];
    for (i, ((label, style), w)) in buttons.iter().zip(&widths).enumerate() {
        let r = Rect::new(x, row1.y, *w, 1).intersection(row1);
        f.render_widget(Paragraph::new(format!(" {label} ")).style(*style), r);
        rects[i] = r;
        x += w + gap;
    }
    [hits.shuffle, hits.prev, hits.play, hits.next, hits.repeat] = rects;
    let controls_left = rects[0].x;
    let controls_right = rects[4].x + rects[4].width;

    // --- track info, left of controls
    let info_w = controls_left.saturating_sub(row1.x + 1) as usize;
    if let Some(t) = item {
        let title = truncate(&t.title, info_w);
        let rest = truncate(&format!(" — {}", t.artists_joined()), info_w.saturating_sub(title.chars().count()));
        f.render_widget(
            Paragraph::new(Line::from(vec![title.fg(p().text).bold(), rest.fg(p().dim)])),
            Rect::new(row1.x, row1.y, info_w as u16, 1),
        );
    }

    // --- volume, right of controls
    let vol = pb.map(|p| p.volume).unwrap_or(0);
    let right_room = (row1.x + row1.width).saturating_sub(controls_right + 2);
    if right_room >= 12 {
        let cells: u16 = right_room.saturating_sub(6).min(10);
        let filled = ((vol as u16 * cells) as f32 / 100.0).round() as u16;
        let label = if vol == 0 { "mute " } else { "vol " };
        let pct = format!(" {vol:>3}%");
        let total = label.len() as u16 + cells + pct.len() as u16;
        let vx = row1.x + row1.width - total;
        let line = Line::from(vec![
            label.fg(p().dim),
            "▮".repeat(filled as usize).fg(p().accent2),
            "▯".repeat((cells - filled) as usize).fg(p().faint),
            pct.fg(p().dim),
        ]);
        f.render_widget(Paragraph::new(line), Rect::new(vx, row1.y, total, 1));
        hits.volume = Rect::new(vx + label.len() as u16, row1.y, cells, 1);
    }

    // --- progress bar
    let dur = item.map(|t| t.duration_ms).unwrap_or(0);
    let pos = app.drag_seek.or(pb.map(|p| p.position_now())).unwrap_or(0);
    let left = format!("{} ", fmt_ms(pos));
    let right = format!(" {}", fmt_ms(dur));
    let bar_w = row3.width.saturating_sub((left.len() + right.len()) as u16);
    let frac = if dur > 0 { (pos as f64 / dur as f64).clamp(0.0, 1.0) } else { 0.0 };
    let knob = ((bar_w.saturating_sub(1)) as f64 * frac).round() as u16;
    let seeking = app.drag_seek.is_some();
    let line = Line::from(vec![
        left.clone().fg(if seeking { p().accent } else { p().dim }),
        "━".repeat(knob as usize).fg(p().accent),
        Span::styled("●", Style::new().fg(if seeking { p().accent2 } else { p().text }).add_modifier(Modifier::BOLD)),
        "─".repeat(bar_w.saturating_sub(knob + 1) as usize).fg(p().faint),
        right.fg(p().dim),
    ]);
    f.render_widget(Paragraph::new(line), row3);
    hits.progress = Rect::new(row3.x + left.len() as u16, row3.y, bar_w, 1);
}

fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    if let Some((msg, _)) = &app.toast {
        f.render_widget(Paragraph::new(format!(" {msg}")).fg(p().warn), area);
        return;
    }
    if app.typing() {
        let keys = [("type", "to search"), ("↑/↓", "move"), ("enter", "go"), ("esc", "done"), ("ctrl+u", "clear")];
        let mut spans = vec![Span::from(" ")];
        for (k, d) in keys {
            spans.push(k.fg(p().accent).bold());
            spans.push(format!(" {d}  ").fg(p().dim));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), area);
        return;
    }
    let keys = [("/", "search"), ("f", "filter"), ("enter", "play/open"), ("bksp", "back"), ("space", "pause"), ("n/p", "next/prev"), ("←/→", "seek"), ("+/-", "vol"), ("u", "queue"), ("?", "help"), ("q", "quit")];
    let mut spans = vec![Span::from(" ")];
    for (k, d) in keys {
        spans.push(k.fg(p().accent).bold());
        spans.push(format!(" {d}  ").fg(p().dim));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_help(f: &mut Frame) {
    let rows = [
        ("Library", ""),
        ("↑ ↓  j k", "move · pgup/pgdn · g/G top/bottom"),
        ("enter", "play song / open playlist, album, artist, show"),
        ("backspace  esc", "back"),
        ("tab", "switch sidebar / list"),
        ("1-5", "Liked · Playlists · Albums · Artists · Podcasts"),
        ("/", "search library + Spotify"),
        ("f", "filter this list (fuzzy)"),
        ("u", "show/hide Up Next"),
        ("t  T", "next theme · album-art accent on/off"),
        ("y", "lyrics (synced, from lrclib.net)"),
        ("ctrl+p", "command palette: every action, fuzzy"),
        ("", ""),
        ("Playback", ""),
        ("space", "play / pause"),
        ("n  p", "next / previous track"),
        ("← →  h l", "seek 5 s  (shift / H L: 15 s)"),
        ("0", "restart track"),
        ("+ -  m", "volume ±5 · mute"),
        ("s  r", "shuffle · repeat (off → all → one)"),
        ("q  ctrl+c", "quit (stops Soloist)"),
        ("", ""),
        ("Mouse", ""),
        ("click / double", "select / play or open"),
        ("right-click", "row menu: queue, find artist/album, copy link"),
        ("buttons, bars", "click; drag progress & volume"),
        ("scroll", "lists · over progress: seek · player row: volume"),
    ];
    let lines: Vec<Line> = rows
        .iter()
        .map(|(k, d)| {
            if k.is_empty() {
                Line::from("")
            } else if d.is_empty() {
                Line::from(k.to_string()).fg(p().accent2).bold()
            } else {
                Line::from(vec![format!("  {k:<16}").fg(p().accent).bold(), d.to_string().fg(p().text)])
            }
        })
        .collect();
    let area = f.area();
    let w = 70.min(area.width);
    let h = (lines.len() as u16 + 2).min(area.height);
    let [r] = Layout::horizontal([Constraint::Length(w)]).flex(Flex::Center).areas(area);
    let [r] = Layout::vertical([Constraint::Length(h)]).flex(Flex::Center).areas(r);
    f.render_widget(Clear, r);
    f.render_widget(
        Paragraph::new(lines).block(panel("Help · any key to close").border_style(Style::new().fg(p().accent))),
        r,
    );
}
