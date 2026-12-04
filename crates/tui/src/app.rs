//! App state and input handling. No drawing here.

use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position as Pt, Rect};
use soloplay_core::library::{Album, Artist, Episode, Library, Playlist, PlaylistTracks, Section, Show};
use soloplay_core::{AuthState, Command, Event, Playback, Position, QueueEntry, Repeat, Status, Track};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const SEEK_STEP_MS: i64 = 5_000;
const VOL_STEP: i16 = 5;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, PartialEq)]
pub enum Conn {
    Starting,
    Up { owned: bool },
    Down(String),
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Sidebar,
    Content,
}

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Section(Section),
    Playlist(Playlist),
    Album(Album),
    Artist(Artist),
    Show(Show),
}

impl View {
    pub fn title(&self) -> String {
        match self {
            View::Section(s) => s.label().to_owned(),
            View::Playlist(p) => p.name.clone(),
            View::Album(a) => a.name.clone(),
            View::Artist(a) => a.name.clone(),
            View::Show(s) => s.name.clone(),
        }
    }
}

pub struct Nav {
    pub view: View,
    pub sel: usize,
    pub scroll: usize,
}

#[derive(Clone, Debug)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

/// One line of the content list.
pub enum Row<'a> {
    PlayAll,
    Track { t: &'a Track, n: usize },
    Playlist(&'a Playlist),
    Album(&'a Album),
    Artist(&'a Artist),
    Show(&'a Show),
    Episode(&'a Episode),
    Note(String),
    Loading,
}

/// Something the main loop must do on the app's behalf.
#[derive(Debug)]
pub enum Effect {
    Soloist(Command),
    /// Play `context` (optionally starting at `offset`) on Soloist via the Web API.
    Play { context: String, offset: Option<String> },
    OpenPlaylist(Playlist),
    OpenAlbum(Album),
    OpenArtist(Artist),
    OpenShow(Show),
}

/// Results from background Web API tasks.
pub enum LibMsg {
    UserId(String),
    Liked(Result<Vec<Track>, String>),
    Playlists(Result<Vec<Playlist>, String>),
    Albums(Result<Vec<Album>, String>),
    Artists(Result<Vec<Artist>, String>),
    Shows(Result<Vec<Show>, String>),
    Playlist(String, Result<PlaylistTracks, String>),
    AlbumTracks(String, Result<Vec<Track>, String>),
    ArtistAlbums(String, Result<Vec<Album>, String>),
    Episodes(String, Result<Vec<Episode>, String>),
    ApiUnavailable(String),
    PlayFailed(String),
}

/// Clickable regions, filled in by the renderer each frame.
#[derive(Default, Clone)]
pub struct Hits {
    pub shuffle: Rect,
    pub prev: Rect,
    pub play: Rect,
    pub next: Rect,
    pub repeat: Rect,
    pub progress: Rect,
    pub volume: Rect,
    pub queue: Rect,
    pub sidebar: Vec<(Rect, Section)>,
    /// First visible content row; rows are 1 line each.
    pub content_rows: Rect,
    pub content: Rect,
    pub back: Rect,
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
    pub drag_seek: Option<u64>,
    dragging_volume: bool,

    pub lib: Library,
    pub refreshing: HashSet<Section>,
    pub api_error: Option<String>,
    pub playlists: HashMap<String, Load<PlaylistTracks>>,
    pub albums: HashMap<String, Load<Vec<Track>>>,
    pub artist_albums: HashMap<String, Load<Vec<Album>>>,
    pub episodes: HashMap<String, Load<Vec<Episode>>>,
    pub focus: Focus,
    pub side_sel: usize,
    pub stack: Vec<Nav>,
    pub show_queue: bool,
    last_click: Option<(Instant, u16)>,
    /// True when the library changed and should be written to the cache.
    pub lib_dirty: bool,
}

impl App {
    pub fn new(device_name: String, lib: Library, api_expected: bool) -> Self {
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
            lib,
            refreshing: if api_expected { Section::ALL.into_iter().collect() } else { HashSet::new() },
            api_error: (!api_expected).then(|| "Not logged in to the Spotify Web API. Run `soloplay setup`.".into()),
            playlists: HashMap::new(),
            albums: HashMap::new(),
            artist_albums: HashMap::new(),
            episodes: HashMap::new(),
            focus: Focus::Content,
            side_sel: 0,
            stack: vec![Nav { view: View::Section(Section::Liked), sel: 0, scroll: 0 }],
            show_queue: true,
            last_click: None,
            lib_dirty: false,
        }
    }

    pub fn logged_in(&self) -> bool {
        self.auth.as_ref().is_some_and(|a| a.logged_in)
    }

    pub fn nav(&self) -> &Nav {
        self.stack.last().expect("nav stack never empty")
    }

    pub fn nav_mut(&mut self) -> &mut Nav {
        self.stack.last_mut().expect("nav stack never empty")
    }

    pub fn playing_uri(&self) -> Option<&str> {
        self.pb.as_ref()?.item.as_ref().map(|t| t.uri.as_str())
    }

    /// True while something on screen moves on its own.
    pub fn animating(&mut self) -> bool {
        if self.toast.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(4)) {
            self.toast = None;
            return true;
        }
        self.pb.as_ref().is_some_and(|p| p.status == Status::Playing)
            || matches!(self.conn, Conn::Starting)
            || !self.refreshing.is_empty()
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    // ------------------------------------------------------------ content rows

    /// Context URI that "Play" in the current view starts.
    fn context_uri(&self) -> Option<String> {
        match &self.nav().view {
            View::Section(Section::Liked) if !self.lib.user_id.is_empty() => Some(self.lib.liked_uri()),
            View::Section(_) => None,
            View::Playlist(p) => Some(p.uri.clone()),
            View::Album(a) => Some(a.uri.clone()),
            View::Artist(a) => Some(a.uri.clone()),
            View::Show(s) => Some(s.uri.clone()),
        }
    }

    pub fn rows(&self) -> Vec<Row<'_>> {
        fn tracks(v: &[Track]) -> Vec<Row<'_>> {
            let mut r = vec![Row::PlayAll];
            r.extend(v.iter().enumerate().map(|(i, t)| Row::Track { t, n: i + 1 }));
            r
        }
        let load_rows = |state: Option<&Load<()>>| match state {
            Some(Load::Failed(e)) => vec![Row::Note(format!("Couldn't load: {e}"))],
            _ => vec![Row::Loading],
        };
        match &self.nav().view {
            View::Section(Section::Liked) => {
                if self.lib.liked.is_empty() { self.empty_rows(Section::Liked) } else { tracks(&self.lib.liked) }
            }
            View::Section(Section::Playlists) => {
                if self.lib.playlists.is_empty() { return self.empty_rows(Section::Playlists) }
                self.lib.playlists.iter().map(Row::Playlist).collect()
            }
            View::Section(Section::Albums) => {
                if self.lib.albums.is_empty() { return self.empty_rows(Section::Albums) }
                self.lib.albums.iter().map(Row::Album).collect()
            }
            View::Section(Section::Artists) => {
                if self.lib.artists.is_empty() { return self.empty_rows(Section::Artists) }
                self.lib.artists.iter().map(Row::Artist).collect()
            }
            View::Section(Section::Podcasts) => {
                if self.lib.shows.is_empty() { return self.empty_rows(Section::Podcasts) }
                self.lib.shows.iter().map(Row::Show).collect()
            }
            View::Playlist(p) => match self.playlists.get(&p.id) {
                Some(Load::Ready(PlaylistTracks::Tracks(v))) => tracks(v),
                Some(Load::Ready(PlaylistTracks::Restricted)) => self.restricted_rows(p),
                Some(Load::Failed(e)) => load_rows(Some(&Load::Failed(e.clone()))),
                _ => vec![Row::PlayAll, Row::Loading],
            },
            View::Album(a) => match self.albums.get(&a.id) {
                Some(Load::Ready(v)) => tracks(v),
                Some(Load::Failed(e)) => load_rows(Some(&Load::Failed(e.clone()))),
                _ => vec![Row::PlayAll, Row::Loading],
            },
            View::Artist(a) => match self.artist_albums.get(&a.id) {
                Some(Load::Ready(v)) => std::iter::once(Row::PlayAll).chain(v.iter().map(Row::Album)).collect(),
                Some(Load::Failed(e)) => load_rows(Some(&Load::Failed(e.clone()))),
                _ => vec![Row::PlayAll, Row::Loading],
            },
            View::Show(s) => match self.episodes.get(&s.id) {
                Some(Load::Ready(v)) => v.iter().map(Row::Episode).collect(),
                Some(Load::Failed(e)) => load_rows(Some(&Load::Failed(e.clone()))),
                _ => vec![Row::Loading],
            },
        }
    }

    fn empty_rows(&self, s: Section) -> Vec<Row<'_>> {
        if let Some(e) = &self.api_error {
            vec![Row::Note(e.clone())]
        } else if self.refreshing.contains(&s) {
            vec![Row::Loading]
        } else {
            vec![Row::Note(format!("No {} yet.", s.label().to_lowercase()))]
        }
    }

    /// Followed playlists can't be listed by new apps. If it is playing,
    /// Soloist's queue tells us its songs anyway.
    fn restricted_rows(&self, p: &Playlist) -> Vec<Row<'_>> {
        let playing_this = self.pb.as_ref().is_some_and(|pb| pb.context_uri.as_deref() == Some(p.uri.as_str()));
        let mut rows = vec![Row::PlayAll];
        if playing_this {
            let mut n = 0;
            if let Some(t) = self.pb.as_ref().and_then(|pb| pb.item.as_ref()) {
                n += 1;
                rows.push(Row::Track { t, n });
            }
            for e in self.upcoming.iter().filter(|e| e.source == "context") {
                n += 1;
                rows.push(Row::Track { t: &e.track, n });
            }
            rows.push(Row::Note("Shown from what's playing now: Spotify only lets new apps".into()));
            rows.push(Row::Note("list the songs of playlists you own.".into()));
        } else {
            rows.push(Row::Note("Spotify only lets new apps list the songs of playlists you own.".into()));
            rows.push(Row::Note(format!("Press ▶ Play: its {} songs then show up here as they're queued.", p.total)));
        }
        rows
    }

    // ------------------------------------------------------------ library results

    pub fn on_lib(&mut self, m: LibMsg) {
        let done = |s: Section, app: &mut App| {
            app.refreshing.remove(&s);
            app.lib_dirty = true;
        };
        match m {
            LibMsg::UserId(id) => {
                self.lib.user_id = id;
                self.lib_dirty = true;
            }
            LibMsg::Liked(r) => {
                match r { Ok(v) => self.lib.liked = v, Err(e) => self.toast(format!("Liked Songs: {e}")) }
                done(Section::Liked, self);
            }
            LibMsg::Playlists(r) => {
                match r { Ok(v) => self.lib.playlists = v, Err(e) => self.toast(format!("Playlists: {e}")) }
                done(Section::Playlists, self);
            }
            LibMsg::Albums(r) => {
                match r { Ok(v) => self.lib.albums = v, Err(e) => self.toast(format!("Albums: {e}")) }
                done(Section::Albums, self);
            }
            LibMsg::Artists(r) => {
                match r { Ok(v) => self.lib.artists = v, Err(e) => self.toast(format!("Artists: {e}")) }
                done(Section::Artists, self);
            }
            LibMsg::Shows(r) => {
                match r { Ok(v) => self.lib.shows = v, Err(e) => self.toast(format!("Podcasts: {e}")) }
                done(Section::Podcasts, self);
            }
            LibMsg::Playlist(id, r) => {
                self.playlists.insert(id, r.map_or_else(Load::Failed, Load::Ready));
            }
            LibMsg::AlbumTracks(id, r) => {
                self.albums.insert(id, r.map_or_else(Load::Failed, Load::Ready));
            }
            LibMsg::ArtistAlbums(id, r) => {
                self.artist_albums.insert(id, r.map_or_else(Load::Failed, Load::Ready));
            }
            LibMsg::Episodes(id, r) => {
                self.episodes.insert(id, r.map_or_else(Load::Failed, Load::Ready));
            }
            LibMsg::ApiUnavailable(e) => {
                self.refreshing.clear();
                self.api_error = Some(e.clone());
                self.toast(e);
            }
            LibMsg::PlayFailed(e) => self.toast(format!("Couldn't play: {e}")),
        }
        self.clamp_sel();
    }

    fn clamp_sel(&mut self) {
        let n = self.rows().len();
        let nav = self.nav_mut();
        nav.sel = nav.sel.min(n.saturating_sub(1));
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
                    Event::PositionSync(p) if self.drag_seek.is_none() => pb.position = p,
                    _ => {}
                }
            }
        }
    }

    // ------------------------------------------------------------ playback actions

    fn toggle_play(&mut self) -> Vec<Effect> {
        let Some(pb) = self.pb.as_mut() else { return vec![Effect::Soloist(Command::Play(None))] };
        let pos = pb.position_now();
        pb.position = Position::fixed(pos);
        if pb.status == Status::Playing {
            pb.status = Status::Paused;
            vec![Effect::Soloist(Command::Pause)]
        } else {
            pb.status = Status::Playing;
            vec![Effect::Soloist(Command::Play(None))]
        }
    }

    fn seek_to(&mut self, ms: u64) -> Vec<Effect> {
        let Some(pb) = self.pb.as_mut() else { return vec![] };
        let dur = pb.item.as_ref().map(|t| t.duration_ms).unwrap_or(0);
        let ms = if dur > 0 { ms.min(dur.saturating_sub(500)) } else { ms };
        pb.position = Position::fixed(ms);
        vec![Effect::Soloist(Command::Seek(ms))]
    }

    fn seek_by(&mut self, delta: i64) -> Vec<Effect> {
        let Some(pb) = self.pb.as_ref() else { return vec![] };
        let target = (pb.position_now() as i64 + delta).max(0) as u64;
        self.seek_to(target)
    }

    fn volume_to(&mut self, v: i16) -> Vec<Effect> {
        let Some(pb) = self.pb.as_mut() else { return vec![] };
        let v = v.clamp(0, 100) as u8;
        if v == pb.volume {
            return vec![];
        }
        pb.volume = v;
        vec![Effect::Soloist(Command::Volume(v))]
    }

    fn volume_by(&mut self, d: i16) -> Vec<Effect> {
        let cur = self.pb.as_ref().map(|p| p.volume as i16).unwrap_or(0);
        self.volume_to(cur + d)
    }

    fn toggle_shuffle(&mut self) -> Vec<Effect> {
        let Some(pb) = self.pb.as_mut() else { return vec![] };
        pb.shuffle = !pb.shuffle;
        vec![Effect::Soloist(Command::Shuffle(pb.shuffle))]
    }

    fn cycle_repeat(&mut self) -> Vec<Effect> {
        let Some(pb) = self.pb.as_mut() else { return vec![] };
        pb.repeat = pb.repeat.next();
        vec![Effect::Soloist(Command::Repeat(pb.repeat))]
    }

    // ------------------------------------------------------------ navigation

    fn open_section(&mut self, i: usize) {
        self.side_sel = i;
        let s = Section::ALL[i];
        self.stack = vec![Nav { view: View::Section(s), sel: 0, scroll: 0 }];
        self.focus = Focus::Content;
    }

    fn push(&mut self, view: View) {
        self.stack.push(Nav { view, sel: 0, scroll: 0 });
        self.focus = Focus::Content;
    }

    fn back(&mut self) -> bool {
        if self.stack.len() > 1 {
            self.stack.pop();
            true
        } else {
            false
        }
    }

    fn move_sel(&mut self, d: isize) {
        match self.focus {
            Focus::Sidebar => {
                let n = Section::ALL.len() as isize;
                self.side_sel = (self.side_sel as isize + d).clamp(0, n - 1) as usize;
            }
            Focus::Content => {
                let n = self.rows().len() as isize;
                let nav = self.nav_mut();
                nav.sel = (nav.sel as isize + d).clamp(0, (n - 1).max(0)) as usize;
            }
        }
    }

    /// Enter / double-click on the selected row.
    fn activate(&mut self) -> Vec<Effect> {
        if self.focus == Focus::Sidebar {
            self.open_section(self.side_sel);
            return vec![];
        }
        let sel = self.nav().sel;
        let ctx = self.context_uri();
        enum Act { None, Play(String, Option<String>), Open(View), NeedsUser }
        let act = match self.rows().get(sel) {
            Some(Row::PlayAll) => match &ctx {
                Some(c) => Act::Play(c.clone(), None),
                None => Act::NeedsUser,
            },
            Some(Row::Track { t, .. }) => match &ctx {
                Some(c) => Act::Play(c.clone(), Some(t.uri.clone())),
                None => Act::Play(t.uri.clone(), None),
            },
            Some(Row::Episode(e)) => Act::Play(ctx.clone().unwrap_or_else(|| e.uri.clone()), Some(e.uri.clone())),
            Some(Row::Playlist(p)) => Act::Open(View::Playlist((*p).clone())),
            Some(Row::Album(a)) => Act::Open(View::Album((*a).clone())),
            Some(Row::Artist(a)) => Act::Open(View::Artist((*a).clone())),
            Some(Row::Show(s)) => Act::Open(View::Show((*s).clone())),
            _ => Act::None,
        };
        match act {
            Act::Play(context, offset) => vec![Effect::Play { context, offset }],
            Act::NeedsUser => {
                self.toast("Still loading your account, try again in a second.");
                vec![]
            }
            Act::Open(view) => {
                let eff = match &view {
                    View::Playlist(p) => {
                        self.playlists.entry(p.id.clone()).or_insert(Load::Loading);
                        Effect::OpenPlaylist(p.clone())
                    }
                    View::Album(a) => {
                        self.albums.entry(a.id.clone()).or_insert(Load::Loading);
                        Effect::OpenAlbum(a.clone())
                    }
                    View::Artist(a) => {
                        self.artist_albums.entry(a.id.clone()).or_insert(Load::Loading);
                        Effect::OpenArtist(a.clone())
                    }
                    View::Show(s) => {
                        self.episodes.entry(s.id.clone()).or_insert(Load::Loading);
                        Effect::OpenShow(s.clone())
                    }
                    View::Section(_) => unreachable!(),
                };
                self.push(view);
                vec![eff]
            }
            Act::None => vec![],
        }
    }

    // ------------------------------------------------------------ input

    pub fn on_input(&mut self, ev: TermEvent) -> Vec<Effect> {
        match ev {
            TermEvent::Key(k) if k.kind != KeyEventKind::Release => self.on_key(k),
            TermEvent::Mouse(m) => self.on_mouse(m),
            _ => vec![],
        }
    }

    fn on_key(&mut self, k: KeyEvent) -> Vec<Effect> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        if self.help {
            self.help = false;
            if !matches!(k.code, KeyCode::Char('q')) {
                return vec![];
            }
        }
        let big = self.pb.as_ref().map(|p| p.actions.seek_step_ms as i64).unwrap_or(15_000);
        let page = self.hits.content_rows.height.max(1) as isize;
        let s = |c: Command| vec![Effect::Soloist(c)];
        match k.code {
            KeyCode::Char('c') if ctrl => { self.quit = true; vec![] }
            KeyCode::Char('q') => { self.quit = true; vec![] }
            KeyCode::Char('?') => { self.help = true; vec![] }
            // playback
            KeyCode::Char(' ') => self.toggle_play(),
            KeyCode::Char('n') | KeyCode::Char('>') => s(Command::Next),
            KeyCode::Char('p') | KeyCode::Char('<') => s(Command::Prev),
            KeyCode::Right => self.seek_by(if shift { big } else { SEEK_STEP_MS }),
            KeyCode::Left => self.seek_by(-(if shift { big } else { SEEK_STEP_MS })),
            KeyCode::Char('l') => self.seek_by(SEEK_STEP_MS),
            KeyCode::Char('h') => self.seek_by(-SEEK_STEP_MS),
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
            // navigation
            KeyCode::Down | KeyCode::Char('j') => { self.move_sel(1); vec![] }
            KeyCode::Up | KeyCode::Char('k') => { self.move_sel(-1); vec![] }
            KeyCode::PageDown => { self.move_sel(page); vec![] }
            KeyCode::PageUp => { self.move_sel(-page); vec![] }
            KeyCode::Char('d') if ctrl => { self.move_sel(page / 2); vec![] }
            KeyCode::Char('u') if ctrl => { self.move_sel(-page / 2); vec![] }
            KeyCode::Home | KeyCode::Char('g') => { self.move_sel(isize::MIN / 2); vec![] }
            KeyCode::End | KeyCode::Char('G') => { self.move_sel(isize::MAX / 2); vec![] }
            KeyCode::Enter => self.activate(),
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = if self.focus == Focus::Sidebar { Focus::Content } else { Focus::Sidebar };
                vec![]
            }
            KeyCode::Backspace | KeyCode::Esc => {
                if !self.back() {
                    self.focus = Focus::Sidebar;
                }
                vec![]
            }
            KeyCode::Char(c @ '1'..='5') => { self.open_section(c as usize - '1' as usize); vec![] }
            KeyCode::Char('u') => { self.show_queue = !self.show_queue; vec![] }
            _ => vec![],
        }
    }

    fn scroll_queue(&mut self, d: isize) {
        let max = self.upcoming.len().saturating_sub(1);
        self.queue_scroll = (self.queue_scroll as isize + d).clamp(0, max as isize) as usize;
    }

    fn on_mouse(&mut self, m: MouseEvent) -> Vec<Effect> {
        let p = Pt::new(m.column, m.row);
        if self.help {
            if matches!(m.kind, MouseEventKind::Down(_)) {
                self.help = false;
            }
            return vec![];
        }
        let h = self.hits.clone();
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if h.play.contains(p) { return self.toggle_play(); }
                if h.next.contains(p) { return vec![Effect::Soloist(Command::Next)]; }
                if h.prev.contains(p) { return vec![Effect::Soloist(Command::Prev)]; }
                if h.shuffle.contains(p) { return self.toggle_shuffle(); }
                if h.repeat.contains(p) { return self.cycle_repeat(); }
                if h.back.contains(p) { self.back(); return vec![]; }
                if h.progress.contains(p) {
                    self.drag_seek = self.progress_at(m.column);
                    return vec![];
                }
                if h.volume.contains(p) {
                    self.dragging_volume = true;
                    return self.volume_at(m.column);
                }
                if let Some((_, s)) = h.sidebar.iter().find(|(r, _)| r.contains(p)) {
                    let i = Section::ALL.iter().position(|x| x == s).unwrap_or(0);
                    self.open_section(i);
                    return vec![];
                }
                if h.content_rows.contains(p) {
                    self.focus = Focus::Content;
                    let row = self.nav().scroll + (m.row - h.content_rows.y) as usize;
                    if row < self.rows().len() {
                        let double = self.last_click.is_some_and(|(t, r)| r == m.row && t.elapsed() < DOUBLE_CLICK);
                        self.nav_mut().sel = row;
                        self.last_click = Some((Instant::now(), m.row));
                        if double {
                            self.last_click = None;
                            return self.activate();
                        }
                    }
                }
                vec![]
            }
            MouseEventKind::Down(MouseButton::Right) if h.content.contains(p) || h.content_rows.contains(p) => {
                // Right-click = back (like a browser's back gesture).
                self.back();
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
                    self.scroll_queue(if up { -3 } else { 3 });
                    vec![]
                } else if h.content.contains(p) {
                    // Wheel moves the selection; the view follows it.
                    self.focus = Focus::Content;
                    self.move_sel(if up { -3 } else { 3 });
                    vec![]
                } else if h.volume.contains(p) || self.hits.play.y == m.row {
                    self.volume_by(if up { VOL_STEP } else { -VOL_STEP })
                } else {
                    vec![]
                }
            }
            _ => vec![],
        }
    }

    fn progress_at(&self, col: u16) -> Option<u64> {
        let r = self.hits.progress;
        let dur = self.pb.as_ref()?.item.as_ref()?.duration_ms;
        if r.width == 0 || dur == 0 {
            return None;
        }
        let frac = (col.saturating_sub(r.x) as f64 + 0.5) / r.width as f64;
        Some((frac.clamp(0.0, 1.0) * dur as f64) as u64)
    }

    fn volume_at(&mut self, col: u16) -> Vec<Effect> {
        let r = self.hits.volume;
        if r.width == 0 {
            return vec![];
        }
        let cells = col.saturating_sub(r.x) + 1;
        let v = (cells as f64 / r.width as f64 * 100.0).round() as i16;
        self.volume_to(v)
    }

    pub fn repeat(&self) -> Repeat {
        self.pb.as_ref().map(|p| p.repeat).unwrap_or_default()
    }
}
