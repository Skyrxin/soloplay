//! Drawing. Pure function of App state; records clickable regions in `app.hits`.

use crate::app::{App, Conn, Hits};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};
use soloplay_core::{Repeat, Status};

// Palette (themes arrive in milestone 5).
pub const ACCENT: Color = Color::Rgb(180, 140, 255);
pub const ACCENT2: Color = Color::Rgb(120, 220, 200);
pub const TEXT: Color = Color::Rgb(225, 225, 240);
pub const DIM: Color = Color::Rgb(120, 120, 145);
pub const FAINT: Color = Color::Rgb(70, 70, 90);
pub const WARN: Color = Color::Rgb(255, 190, 90);
pub const ERR: Color = Color::Rgb(255, 110, 120);

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn draw(f: &mut Frame, app: &mut App) {
    let mut hits = Hits::default();
    let [header, body, player, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(5),
        Constraint::Length(1),
    ])
    .areas(f.area());

    draw_header(f, app, header);

    let [now, queue] = if body.width >= 70 {
        Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(body)
    } else {
        [body, Rect::default()]
    };
    draw_now_playing(f, app, now);
    if queue.width > 0 {
        hits.queue = queue;
        draw_queue(f, app, queue);
    }
    draw_player(f, app, player, &mut hits);
    draw_footer(f, app, footer);
    app.hits = hits;

    if app.help {
        draw_help(f);
    }
}

pub fn spinner() -> &'static str {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    SPINNER[(t.as_millis() / 100) as usize % SPINNER.len()]
}

fn fmt_ms(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let left = Line::from(vec![" ♪ ".fg(ACCENT).bold(), "soloplay".fg(TEXT).bold()]);
    let status = match &app.conn {
        Conn::Starting => vec![Span::from(spinner()).fg(WARN), " starting Soloist ".fg(DIM)],
        Conn::Up { owned } => {
            let dot = if app.logged_in() { "●".fg(ACCENT2) } else { "●".fg(WARN) };
            let mut v = vec![dot, format!(" {} ", app.device_name).fg(TEXT)];
            if !owned {
                v.push("(attached) ".fg(DIM));
            }
            v
        }
        Conn::Down(_) => vec![Span::from(spinner()).fg(ERR), " reconnecting ".fg(ERR)],
        Conn::Expired => vec!["✕".fg(ERR), " Soloist expired ".fg(ERR)],
    };
    f.render_widget(Paragraph::new(left), area);
    f.render_widget(Paragraph::new(Line::from(status)).alignment(Alignment::Right), area);
}

fn panel(title: &str) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(FAINT))
        .title(Line::from(format!(" {title} ")).fg(DIM))
}

fn draw_now_playing(f: &mut Frame, app: &App, area: Rect) {
    let block = panel("Now Playing");
    let inner = block.inner(area);
    f.render_widget(block, area);

    let lines: Vec<Line> = match (&app.conn, app.logged_in(), app.pb.as_ref().and_then(|p| p.item.as_ref())) {
        (Conn::Expired, ..) => vec![
            Line::from("This Soloist build has expired.").fg(ERR).bold(),
            Line::from(""),
            Line::from("Download the latest build from Spotify:").fg(DIM),
            Line::from("developer.spotify.com/documentation/soloist").fg(ACCENT),
            Line::from("(soloplay will update it automatically from milestone 2)").fg(DIM),
        ],
        (Conn::Down(why), ..) => vec![
            Line::from("Can't reach Soloist").fg(ERR).bold(),
            Line::from(""),
            Line::from(why.clone()).fg(DIM),
        ],
        (Conn::Starting, ..) => vec![Line::from(format!("{} Starting Soloist…", spinner())).fg(DIM)],
        (_, false, _) => vec![
            Line::from("Connect your Spotify account").fg(TEXT).bold(),
            Line::from(""),
            Line::from("Open Spotify on your phone or computer,").fg(DIM),
            Line::from(vec!["tap the devices icon and choose ".fg(DIM), app.device_name.clone().fg(ACCENT).bold()]),
            Line::from(""),
            Line::from(format!("{} waiting…", spinner())).fg(DIM),
        ],
        (_, true, None) => vec![
            Line::from("Nothing playing").fg(DIM),
            Line::from(""),
            Line::from("Press space to resume, or start something from a Spotify app.").fg(DIM),
            Line::from("(Library and search arrive in milestones 3–4.)").fg(FAINT),
        ],
        (_, true, Some(t)) => {
            let pb = app.pb.as_ref().unwrap();
            let mut v = vec![
                Line::from(t.title.clone()).fg(TEXT).bold(),
                Line::from(t.artists_joined()).fg(ACCENT),
                Line::from(t.album.clone()).fg(DIM),
            ];
            if let Some(ctx) = &pb.context_name {
                v.push(Line::from(""));
                v.push(Line::from(vec!["from ".fg(FAINT), ctx.clone().fg(DIM)]));
            }
            if !pb.is_active {
                v.push(Line::from(""));
                v.push(Line::from("Playing on another device").fg(WARN));
            }
            v
        }
    };
    let h = lines.len() as u16;
    let [mid] = Layout::vertical([Constraint::Length(h)]).flex(Flex::Center).areas(inner);
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center).wrap(Wrap { trim: true }), mid);
}

fn draw_queue(f: &mut Frame, app: &App, area: Rect) {
    let title = format!("Up Next · {}", app.upcoming.len());
    let block = panel(&title);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if app.upcoming.is_empty() {
        f.render_widget(Paragraph::new("Queue is empty").fg(FAINT).alignment(Alignment::Center), inner);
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
            let artists = truncate(&format!(" · {}", t.artists_joined()), room.saturating_sub(title.chars().count()));
            let pad = room.saturating_sub(title.chars().count() + artists.chars().count());
            Line::from(vec![
                num.fg(FAINT),
                mark.fg(ACCENT2),
                title.fg(TEXT),
                artists.fg(DIM),
                " ".repeat(pad).into(),
                dur.fg(FAINT),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

fn draw_player(f: &mut Frame, app: &App, area: Rect, hits: &mut Hits) {
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(FAINT));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [row1, _, row3] = Layout::vertical([Constraint::Length(1); 3]).areas(inner);

    let pb = app.pb.as_ref();
    let item = pb.and_then(|p| p.item.as_ref());
    let playing = pb.is_some_and(|p| p.status == Status::Playing);
    let buffering = pb.is_some_and(|p| p.status == Status::Buffering);

    // --- controls, centered
    let on = |b: bool| if b { Style::new().fg(ACCENT).bold() } else { Style::new().fg(DIM) };
    let repeat = app.repeat();
    let buttons: [(&str, Style); 5] = [
        ("⇄", on(pb.is_some_and(|p| p.shuffle))),
        ("|◀", Style::new().fg(TEXT)),
        (if buffering { spinner() } else if playing { "▮▮" } else { "▶" }, Style::new().fg(Color::Black).bg(ACCENT).bold()),
        ("▶|", Style::new().fg(TEXT)),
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
            Paragraph::new(Line::from(vec![title.fg(TEXT).bold(), rest.fg(DIM)])),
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
            label.fg(DIM),
            "▮".repeat(filled as usize).fg(ACCENT2),
            "▯".repeat((cells - filled) as usize).fg(FAINT),
            pct.fg(DIM),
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
        left.clone().fg(if seeking { ACCENT } else { DIM }),
        "━".repeat(knob as usize).fg(ACCENT),
        Span::styled("●", Style::new().fg(if seeking { ACCENT2 } else { TEXT }).add_modifier(Modifier::BOLD)),
        "─".repeat(bar_w.saturating_sub(knob + 1) as usize).fg(FAINT),
        right.fg(DIM),
    ]);
    f.render_widget(Paragraph::new(line), row3);
    hits.progress = Rect::new(row3.x + left.len() as u16, row3.y, bar_w, 1);
}

fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    if let Some((msg, _)) = &app.toast {
        f.render_widget(Paragraph::new(format!(" {msg}")).fg(WARN), area);
        return;
    }
    let keys = [("space", "play/pause"), ("n/p", "next/prev"), ("←/→", "seek"), ("+/-", "volume"), ("s", "shuffle"), ("r", "repeat"), ("?", "help"), ("q", "quit")];
    let mut spans = vec![Span::from(" ")];
    for (k, d) in keys {
        spans.push(k.fg(ACCENT).bold());
        spans.push(format!(" {d}  ").fg(DIM));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_help(f: &mut Frame) {
    let rows = [
        ("Keyboard", ""),
        ("space", "play / pause"),
        ("n  p", "next / previous track"),
        ("← →  h l", "seek 5 s"),
        ("shift+← →  H L", "seek 15 s"),
        ("0", "restart track"),
        ("+ -", "volume ±5"),
        ("m", "mute / unmute"),
        ("s", "shuffle"),
        ("r", "repeat: off → all → one"),
        ("↑ ↓  j k", "scroll Up Next"),
        ("q  ctrl+c", "quit (stops Soloist)"),
        ("", ""),
        ("Mouse", ""),
        ("click buttons", "shuffle · prev · play · next · repeat"),
        ("click/drag bar", "seek"),
        ("click/drag vol", "set volume"),
        ("scroll", "volume (over bar: seek, over list: scroll)"),
    ];
    let lines: Vec<Line> = rows
        .iter()
        .map(|(k, d)| {
            if d.is_empty() {
                Line::from(k.to_string()).fg(ACCENT2).bold()
            } else {
                Line::from(vec![format!("  {k:<16}").fg(ACCENT).bold(), d.to_string().fg(TEXT)])
            }
        })
        .collect();
    let area = f.area();
    let w = 62.min(area.width);
    let h = (lines.len() as u16 + 2).min(area.height);
    let [r] = Layout::horizontal([Constraint::Length(w)]).flex(Flex::Center).areas(area);
    let [r] = Layout::vertical([Constraint::Length(h)]).flex(Flex::Center).areas(r);
    f.render_widget(Clear, r);
    f.render_widget(
        Paragraph::new(lines).block(panel("Help · any key to close").border_style(Style::new().fg(ACCENT))),
        r,
    );
}
