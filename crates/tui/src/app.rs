//! App state and input handling. No drawing here.

use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position as Pt, Rect};
use soloplay_core::{AuthState, Command, Event, Playback, Position, QueueEntry, Repeat, Status};
use std::time::{Duration, Instant};

const SEEK_STEP_MS: i64 = 5_000;
const VOL_STEP: i16 = 5;

#[derive(Clone, Debug, PartialEq)]
pub enum Conn {
    Starting,
    Up { owned: bool },
    Down(String),
    Expired,
}

/// Clickable regions, filled in by the renderer each frame.
#[derive(Default, Clone, Copy)]
pub struct Hits {
    pub shuffle: Rect,
    pub prev: Rect,
    pub play: Rect,
    pub next: Rect,
    pub repeat: Rect,
    pub progress: Rect,
    pub volume: Rect,
    pub queue: Rect,
}

pub struct App {
    pub device_name: String,
    pub conn: Conn,
    pub auth: Option<AuthState>,
    pub pb: Option<Playback>,
    pub upcoming: Vec<QueueEntry>,
    pub queue_scroll: usize,
    pub toast: Option<(String, Instant)>,
    pub help: bool,
    pub quit: bool,
    pub hits: Hits,
    /// Position preview while dragging the progress bar.
    pub drag_seek: Option<u64>,
    dragging_volume: bool,
}

impl App {
    pub fn new(device_name: String) -> Self {
        Self {
            device_name,
            conn: Conn::Starting,
            auth: None,
            pb: None,
            upcoming: Vec::new(),
            queue_scroll: 0,
            toast: None,
            help: false,
            quit: false,
            hits: Hits::default(),
            drag_seek: None,
            dragging_volume: false,
        }
    }

    pub fn logged_in(&self) -> bool {
        self.auth.as_ref().is_some_and(|a| a.logged_in)
    }

    /// True while something on screen moves on its own (progress, toast expiry).
    pub fn animating(&mut self) -> bool {
        if self.toast.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(4)) {
            self.toast = None;
            return true;
        }
        self.pb.as_ref().is_some_and(|p| p.status == Status::Playing) || matches!(self.conn, Conn::Starting)
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    // ------------------------------------------------------------ session events

    pub fn on_event(&mut self, e: Event) {
        match e {
            Event::Connected { owned } => self.conn = Conn::Up { owned },
            Event::Disconnected(why) => self.conn = Conn::Down(why),
            Event::Expired => self.conn = Conn::Expired,
            Event::Auth(a) => {
                if !a.device_name.is_empty() {
                    self.device_name = a.device_name.clone();
                }
                self.auth = Some(a);
            }
            Event::State(p) => self.pb = Some(p),
            Event::Queue { upcoming, .. } => {
                self.upcoming = upcoming;
                self.queue_scroll = self.queue_scroll.min(self.upcoming.len().saturating_sub(1));
            }
            Event::Error(msg) => self.toast(format!("Soloist: {msg}")),
            Event::CommandAccepted(_) => {}
            other => {
                let Some(pb) = self.pb.as_mut() else { return };
                match other {
                    Event::TrackChanged(t) => pb.item = t,
                    Event::StatusChanged(s) => {
                        // Freeze/restart the clock at the status edge.
                        pb.position = Position::fixed(pb.position_now());
                        pb.status = s;
                    }
                    Event::VolumeChanged(v) => pb.volume = v,
                    Event::DeviceChanged { is_active, .. } => pb.is_active = is_active,
                    Event::ContextChanged { uri, name } => {
                        pb.context_uri = uri;
                        pb.context_name = name;
                    }
                    Event::OptionsChanged { shuffle, repeat } => {
                        pb.shuffle = shuffle;
                        pb.repeat = repeat;
                    }
                    Event::PositionSync(p) => {
                        if self.drag_seek.is_none() {
                            pb.position = p;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // ------------------------------------------------------------ actions

    fn toggle_play(&mut self) -> Vec<Command> {
        let Some(pb) = self.pb.as_mut() else { return vec![Command::Play(None)] };
        let pos = pb.position_now();
        if pb.status == Status::Playing {
            pb.status = Status::Paused;
            pb.position = Position::fixed(pos);
            vec![Command::Pause]
        } else {
            pb.status = Status::Playing;
            pb.position = Position::fixed(pos);
            vec![Command::Play(None)]
        }
    }

    fn seek_to(&mut self, ms: u64) -> Vec<Command> {
        let Some(pb) = self.pb.as_mut() else { return vec![] };
        let dur = pb.item.as_ref().map(|t| t.duration_ms).unwrap_or(0);
        let ms = if dur > 0 { ms.min(dur.saturating_sub(500)) } else { ms };
        pb.position = Position::fixed(ms);
        vec![Command::Seek(ms)]
    }

    fn seek_by(&mut self, delta: i64) -> Vec<Command> {
        let Some(pb) = self.pb.as_ref() else { return vec![] };
        let target = (pb.position_now() as i64 + delta).max(0) as u64;
        self.seek_to(target)
    }

    fn volume_to(&mut self, v: i16) -> Vec<Command> {
        let Some(pb) = self.pb.as_mut() else { return vec![] };
        let v = v.clamp(0, 100) as u8;
        if v == pb.volume {
            return vec![];
        }
        pb.volume = v;
        vec![Command::Volume(v)]
    }

    fn volume_by(&mut self, d: i16) -> Vec<Command> {
        let cur = self.pb.as_ref().map(|p| p.volume as i16).unwrap_or(0);
        self.volume_to(cur + d)
    }

    fn toggle_shuffle(&mut self) -> Vec<Command> {
        let Some(pb) = self.pb.as_mut() else { return vec![] };
        pb.shuffle = !pb.shuffle;
        vec![Command::Shuffle(pb.shuffle)]
    }

    fn cycle_repeat(&mut self) -> Vec<Command> {
        let Some(pb) = self.pb.as_mut() else { return vec![] };
        pb.repeat = pb.repeat.next();
        vec![Command::Repeat(pb.repeat)]
    }

    // ------------------------------------------------------------ input

    pub fn on_input(&mut self, ev: TermEvent) -> Vec<Command> {
        match ev {
            TermEvent::Key(k) if k.kind != KeyEventKind::Release => self.on_key(k),
            TermEvent::Mouse(m) => self.on_mouse(m),
            _ => vec![],
        }
    }

    fn on_key(&mut self, k: KeyEvent) -> Vec<Command> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        if self.help {
            self.help = false;
            if !matches!(k.code, KeyCode::Char('q')) {
                return vec![];
            }
        }
        let big = self.pb.as_ref().map(|p| p.actions.seek_step_ms as i64).unwrap_or(15_000);
        match k.code {
            KeyCode::Char('c') if ctrl => { self.quit = true; vec![] }
            KeyCode::Char('q') => { self.quit = true; vec![] }
            KeyCode::Char('?') => { self.help = true; vec![] }
            KeyCode::Char(' ') => self.toggle_play(),
            KeyCode::Char('n') | KeyCode::Char('>') => vec![Command::Next],
            KeyCode::Char('p') | KeyCode::Char('b') | KeyCode::Char('<') => vec![Command::Prev],
            KeyCode::Right | KeyCode::Char('l') => self.seek_by(if shift { big } else { SEEK_STEP_MS }),
            KeyCode::Left | KeyCode::Char('h') => self.seek_by(-(if shift { big } else { SEEK_STEP_MS })),
            KeyCode::Char('L') => self.seek_by(big),
            KeyCode::Char('H') => self.seek_by(-big),
            KeyCode::Char('+') | KeyCode::Char('=') => self.volume_by(VOL_STEP),
            KeyCode::Char('-') | KeyCode::Char('_') => self.volume_by(-VOL_STEP),
            KeyCode::Char('m') => {
                let v = self.pb.as_ref().map(|p| p.volume).unwrap_or(0);
                self.volume_to(if v == 0 { 50 } else { 0 })
            }
            KeyCode::Char('0') => self.seek_to(0),
            KeyCode::Char('s') => self.toggle_shuffle(),
            KeyCode::Char('r') => self.cycle_repeat(),
            KeyCode::Down | KeyCode::Char('j') => { self.scroll_queue(1); vec![] }
            KeyCode::Up | KeyCode::Char('k') => { self.scroll_queue(-1); vec![] }
            _ => vec![],
        }
    }

    fn scroll_queue(&mut self, d: isize) {
        let max = self.upcoming.len().saturating_sub(1);
        self.queue_scroll = (self.queue_scroll as isize + d).clamp(0, max as isize) as usize;
    }

    fn on_mouse(&mut self, m: MouseEvent) -> Vec<Command> {
        let p = Pt::new(m.column, m.row);
        let h = self.hits;
        if self.help {
            if matches!(m.kind, MouseEventKind::Down(_)) {
                self.help = false;
            }
            return vec![];
        }
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if h.play.contains(p) { return self.toggle_play(); }
                if h.next.contains(p) { return vec![Command::Next]; }
                if h.prev.contains(p) { return vec![Command::Prev]; }
                if h.shuffle.contains(p) { return self.toggle_shuffle(); }
                if h.repeat.contains(p) { return self.cycle_repeat(); }
                if h.progress.contains(p) {
                    self.drag_seek = self.progress_at(m.column);
                    return vec![];
                }
                if h.volume.contains(p) {
                    self.dragging_volume = true;
                    return self.volume_at(m.column);
                }
                vec![]
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if self.drag_seek.is_some() {
                    self.drag_seek = self.progress_at(m.column);
                } else if self.dragging_volume {
                    return self.volume_at(m.column);
                }
                vec![]
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.dragging_volume = false;
                match self.drag_seek.take() {
                    Some(ms) => self.seek_to(ms),
                    None => vec![],
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = matches!(m.kind, MouseEventKind::ScrollUp);
                if h.progress.contains(p) {
                    self.seek_by(if up { SEEK_STEP_MS } else { -SEEK_STEP_MS })
                } else if h.queue.contains(p) {
                    self.scroll_queue(if up { -1 } else { 1 });
                    vec![]
                } else {
                    // Scrolling anywhere else changes volume: the most common wish.
                    self.volume_by(if up { VOL_STEP } else { -VOL_STEP })
                }
            }
            _ => vec![],
        }
    }

    fn progress_at(&self, col: u16) -> Option<u64> {
        let r = self.hits.progress;
        let dur = self.pb.as_ref()?.item.as_ref()?.duration_ms;
        if r.width == 0 || dur == 0 { return None; }
        let frac = (col.saturating_sub(r.x) as f64 + 0.5) / r.width as f64;
        Some((frac.clamp(0.0, 1.0) * dur as f64) as u64)
    }

    fn volume_at(&mut self, col: u16) -> Vec<Command> {
        let r = self.hits.volume;
        if r.width == 0 { return vec![]; }
        let cells = col.saturating_sub(r.x) + 1;
        let v = (cells as f64 / r.width as f64 * 100.0).round() as i16;
        self.volume_to(v)
    }

    pub fn repeat(&self) -> Repeat {
        self.pb.as_ref().map(|p| p.repeat).unwrap_or_default()
    }
}
