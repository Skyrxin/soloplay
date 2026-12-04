//! App state and input handling. No drawing here.

use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position as Pt, Rect};
use soloplay_core::library::{Album, Artist, Episode, Library, Playlist, PlaylistTracks, SearchResults, Section, Show};
use soloplay_core::{AuthState, Command, Event, Playback, Position, QueueEntry, Repeat, Status, Track};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use crate::menu::{Action, Item, Menu};

const SEEK_STEP_MS: i64 = 5_000;
const VOL_STEP: i16 = 5;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(250);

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
    Search,
    Lyrics,
}

impl View {
    pub fn title(&self) -> String {
        match self {
            View::Section(s) => s.label().to_owned(),
            View::Playlist(p) => p.name.clone(),
            View::Album(a) => a.name.clone(),
            View::Artist(a) => a.name.clone(),
            View::Show(s) => s.name.clone(),
            View::Search => "Search".to_owned(),
            View::Lyrics => "Lyrics".to_owned(),
        }
    }
}

pub struct Nav {
    pub view: View,
    pub sel: usize,
    pub scroll: usize,
    /// Fuzzy filter typed with `f`.
    pub filter: String,
    pub filter_editing: bool,
    /// Indices into the unfiltered rows, best match first.
    hits: Vec<usize>,
}

impl Nav {
    pub fn new(view: View) -> Self {
        Self { view, sel: 0, scroll: 0, filter: String::new(), filter_editing: false, hits: Vec::new() }
    }
    pub fn filtering(&self) -> bool {
        self.filter_editing || !self.filter.is_empty()
    }
}

/// How a track row should be played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackCtx {
    /// Within the current view's context (playlist, album, liked songs).
    View,
    /// Within Liked Songs (library matches in search).
    Liked,
    /// On its own (Spotify search results).
    Single,
}

#[derive(Default)]
pub struct SearchState {
    pub query: String,
    pub editing: bool,
    /// Library matches: (kind, index into the library vec).
    pub local: Vec<(Section, usize)>,
    pub remote: Option<Load<SearchResults>>,
    seq: u64,
    due: Option<Instant>,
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
    Header(&'static str),
    Track { t: &'a Track, n: usize, ctx: TrackCtx },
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
    /// `position`: start this far in (podcast resume).
    Play { context: String, offset: Option<String>, position: Option<u64> },
    OpenPlaylist(Playlist),
    OpenAlbum(Album),
    OpenArtist(Artist),
    OpenShow(Show),
    Search { query: String, seq: u64, me: String },
    Lyrics(Track),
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
    Search(u64, Result<SearchResults, String>),
    Lyrics(String, Result<Option<soloplay_core::lyrics::Lyrics>, String>),
    Art(String, Option<(std::sync::Arc<image::DynamicImage>, std::path::PathBuf)>),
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
    /// `None` = the Search entry.
    pub sidebar: Vec<(Rect, Option<Section>)>,
    pub input: Rect,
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
    pub search: SearchState,
    pub cfg: soloplay_core::Config,
    /// Config changed (theme etc.) and should be saved.
    pub cfg_dirty: bool,
    pub theme_idx: usize,
    pub art: Option<crate::art::Art>,
    art_accent: Option<(ratatui::style::Color, ratatui::style::Color)>,
    pub menu: Option<Menu>,
    /// Kept alive: on X11 the copied text vanishes when the owner drops.
    clipboard: Option<arboard::Clipboard>,
    /// Lyrics by track URI.
    pub lyrics: HashMap<String, Load<Option<soloplay_core::lyrics::Lyrics>>>,
}

impl App {
    pub fn new(device_name: String, lib: Library, api_expected: bool, cfg: soloplay_core::Config, art: Option<crate::art::Art>) -> Self {
        let theme_idx = crate::theme::by_name(&cfg.theme);
        let app = Self {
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
            stack: vec![Nav::new(View::Section(Section::Liked))],
            show_queue: true,
            last_click: None,
            lib_dirty: false,
            search: SearchState::default(),
            cfg,
            cfg_dirty: false,
            theme_idx,
            art,
            art_accent: None,
            lyrics: HashMap::new(),
            menu: None,
            clipboard: None,
        };
        app.apply_theme();
        app
    }

    /// Toggle the lyrics view.
    fn toggle_lyrics(&mut self) {
        if self.nav().view == View::Lyrics {
            self.back();
        } else {
            self.push(View::Lyrics);
        }
    }

    /// The track whose lyrics should be fetched now (lyrics view open, not loaded yet).
    pub fn wanted_lyrics(&mut self) -> Option<Track> {
        if self.nav().view != View::Lyrics {
            return None;
        }
        let t = self.pb.as_ref()?.item.clone()?;
        if self.lyrics.contains_key(&t.uri) {
            return None;
        }
        self.lyrics.insert(t.uri.clone(), Load::Loading);
        Some(t)
    }

    pub fn apply_theme(&self) {
        let mut pal = crate::theme::THEMES[self.theme_idx].pal;
        if self.cfg.dynamic_accent {
            if let Some((a, a2)) = self.art_accent {
                pal.accent = a;
                pal.accent2 = a2;
            }
        }
        crate::theme::set(pal);
    }

    /// Cover URL for the current track. The 640 px version, so it can be
    /// scaled down to fill the card (images are never scaled up).
    pub fn art_url(&self) -> String {
        let Some(t) = self.pb.as_ref().and_then(|p| p.item.as_ref()) else { return String::new() };
        t.cover("large").or(t.cover("xlarge")).or(t.cover("default")).or(t.cover("small")).unwrap_or_default().to_owned()
    }

    /// New art arrived for `url`.
    pub fn on_art(&mut self, url: String, img: Option<std::sync::Arc<image::DynamicImage>>) {
        let Some(art) = self.art.as_mut() else { return };
        if url != art.wanted {
            return;
        }
        match img {
            Some(img) => {
                self.art_accent = crate::theme::accent_from_image(&img);
                art.set_image(url, img);
            }
            None => self.art_accent = None,
        }
        self.apply_theme();
    }

    fn cycle_theme(&mut self) {
        self.theme_idx = (self.theme_idx + 1) % crate::theme::THEMES.len();
        self.cfg.theme = crate::theme::THEMES[self.theme_idx].name.to_owned();
        self.cfg_dirty = true;
        self.apply_theme();
        self.toast(format!("Theme: {}  (T toggles album-art accent)", self.cfg.theme));
    }

    fn toggle_dynamic_accent(&mut self) {
        self.cfg.dynamic_accent = !self.cfg.dynamic_accent;
        self.cfg_dirty = true;
        self.apply_theme();
        self.toast(if self.cfg.dynamic_accent { "Accent follows album art" } else { "Accent from theme" });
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
            || (self.nav().view == View::Lyrics && self.lyrics.values().any(|l| matches!(l, Load::Loading)))
            || !self.refreshing.is_empty()
            || self.search.due.is_some()
            || matches!(self.search.remote, Some(Load::Loading))
    }

    /// True while a text field has the keyboard.
    pub fn typing(&self) -> bool {
        (self.nav().view == View::Search && self.search.editing) || self.nav().filter_editing
    }

    /// The debounced Spotify search, once it's due.
    pub fn take_due_search(&mut self) -> Option<Effect> {
        let due = self.search.due?;
        if due > Instant::now() {
            return None;
        }
        self.search.due = None;
        let q = self.search.query.trim().to_owned();
        if q.is_empty() {
            self.search.remote = None;
            return None;
        }
        self.search.seq += 1;
        self.search.remote = Some(Load::Loading);
        Some(Effect::Search { query: q, seq: self.search.seq, me: self.lib.user_id.clone() })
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
            View::Search | View::Lyrics => None,
        }
    }

    /// Rows of the current view, filtered and ranked if a filter is set.
    pub fn rows(&self) -> Vec<Row<'_>> {
        let nav = self.nav();
        if nav.filter.is_empty() {
            return self.rows_all();
        }
        let mut all: Vec<Option<Row<'_>>> = self.rows_all().into_iter().map(Some).collect();
        let mut out: Vec<Row<'_>> = nav.hits.iter().filter_map(|&i| all.get_mut(i).and_then(Option::take)).collect();
        if out.is_empty() {
            out.push(Row::Note(format!("Nothing here matches “{}”", nav.filter)));
        }
        out
    }

    fn rows_all(&self) -> Vec<Row<'_>> {
        fn tracks(v: &[Track]) -> Vec<Row<'_>> {
            let mut r = vec![Row::PlayAll];
            r.extend(v.iter().enumerate().map(|(i, t)| Row::Track { t, n: i + 1, ctx: TrackCtx::View }));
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
            View::Search => self.search_rows(),
            View::Lyrics => Vec::new(),
        }
    }

    fn search_rows(&self) -> Vec<Row<'_>> {
        let s = &self.search;
        let mut rows = Vec::new();
        if s.query.trim().is_empty() {
            rows.push(Row::Note("Type to search your library and all of Spotify.".into()));
            rows.push(Row::Note("Library matches appear instantly; Spotify results follow.".into()));
            return rows;
        }
        if !s.local.is_empty() {
            rows.push(Row::Header("In your library"));
            for (sec, i) in &s.local {
                rows.push(match sec {
                    Section::Liked => Row::Track { t: &self.lib.liked[*i], n: i + 1, ctx: TrackCtx::Liked },
                    Section::Playlists => Row::Playlist(&self.lib.playlists[*i]),
                    Section::Albums => Row::Album(&self.lib.albums[*i]),
                    Section::Artists => Row::Artist(&self.lib.artists[*i]),
                    Section::Podcasts => Row::Show(&self.lib.shows[*i]),
                });
            }
        }
        rows.push(Row::Header("On Spotify"));
        match &s.remote {
            None | Some(Load::Loading) => rows.push(Row::Loading),
            Some(Load::Failed(e)) => rows.push(Row::Note(format!("Search failed: {e}"))),
            Some(Load::Ready(r)) if r.is_empty() => rows.push(Row::Note("No results.".into())),
            Some(Load::Ready(r)) => {
                rows.extend(r.tracks.iter().enumerate().map(|(i, t)| Row::Track { t, n: i + 1, ctx: TrackCtx::Single }));
                rows.extend(r.artists.iter().map(Row::Artist));
                rows.extend(r.albums.iter().map(Row::Album));
                rows.extend(r.playlists.iter().map(Row::Playlist));
                rows.extend(r.shows.iter().map(Row::Show));
            }
        }
        rows
    }

    // ------------------------------------------------------------ fuzzy matching

    fn row_text(r: &Row<'_>) -> Option<String> {
        Some(match r {
            Row::Track { t, .. } => format!("{} {} {}", t.title, t.artists_joined(), t.album),
            Row::Playlist(p) => format!("{} {}", p.name, p.owner),
            Row::Album(a) => format!("{} {} {}", a.name, a.artists.join(" "), a.year),
            Row::Artist(a) => a.name.clone(),
            Row::Show(s) => format!("{} {}", s.name, s.publisher),
            Row::Episode(e) => e.name.clone(),
            _ => return None,
        })
    }

    /// Recompute the current view's filter hits.
    fn refilter(&mut self) {
        let q = self.nav().filter.clone();
        if q.is_empty() {
            self.nav_mut().hits.clear();
            return;
        }
        let texts: Vec<Option<String>> = self.rows_all().iter().map(Self::row_text).collect();
        let hits = fuzzy_rank(&q, texts.iter().enumerate().filter_map(|(i, t)| Some((i, t.as_deref()?))), usize::MAX);
        let nav = self.nav_mut();
        nav.hits = hits;
        nav.sel = 0;
        nav.scroll = 0;
    }

    /// Recompute library matches for the search query (instant, local).
    fn research(&mut self) {
        let q = self.search.query.trim().to_owned();
        self.search.local.clear();
        if q.is_empty() {
            self.search.due = None;
            self.search.remote = None;
            return;
        }
        let lib = &self.lib;
        let mut local = Vec::new();
        let mut add = |sec: Section, items: Vec<String>, max: usize| {
            let hits = fuzzy_rank(&q, items.iter().enumerate().map(|(i, s)| (i, s.as_str())), max);
            local.extend(hits.into_iter().map(|i| (sec, i)));
        };
        add(Section::Liked, lib.liked.iter().map(|t| format!("{} {} {}", t.title, t.artists_joined(), t.album)).collect(), 8);
        add(Section::Artists, lib.artists.iter().map(|a| a.name.clone()).collect(), 3);
        add(Section::Playlists, lib.playlists.iter().map(|p| format!("{} {}", p.name, p.owner)).collect(), 4);
        add(Section::Albums, lib.albums.iter().map(|a| format!("{} {}", a.name, a.artists.join(" "))).collect(), 4);
        add(Section::Podcasts, lib.shows.iter().map(|s| format!("{} {}", s.name, s.publisher)).collect(), 2);
        self.search.local = local;
        self.search.due = Some(Instant::now() + SEARCH_DEBOUNCE);
        let nav = self.nav_mut();
        nav.sel = 0;
        nav.scroll = 0;
    }

    fn open_search(&mut self) {
        if self.nav().view != View::Search {
            self.stack.push(Nav::new(View::Search));
        }
        self.focus = Focus::Content;
        self.search.editing = true;
    }

    /// Keys while a text field (search box or filter) has focus.
    fn on_typing_key(&mut self, k: KeyEvent) -> Vec<Effect> {
        let search = self.nav().view == View::Search && self.search.editing;
        let page = self.hits.content_rows.height.max(1) as isize;
        match k.code {
            KeyCode::Char(c) if !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                if search {
                    self.search.query.push(c);
                    self.research();
                } else {
                    self.nav_mut().filter.push(c);
                    self.refilter();
                }
            }
            KeyCode::Backspace => {
                if search {
                    if self.search.query.pop().is_none() {
                        self.search.editing = false;
                        self.back();
                    }
                    self.research();
                } else if self.nav_mut().filter.pop().is_none() {
                    self.nav_mut().filter_editing = false;
                } else {
                    self.refilter();
                }
            }
            KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                if search {
                    self.search.query.clear();
                    self.research();
                } else {
                    self.nav_mut().filter.clear();
                    self.refilter();
                }
            }
            KeyCode::Esc => {
                if search {
                    self.search.editing = false;
                    if self.search.query.is_empty() {
                        self.back();
                    }
                } else {
                    let nav = self.nav_mut();
                    nav.filter.clear();
                    nav.filter_editing = false;
                    self.refilter();
                }
            }
            KeyCode::Enter => {
                if search {
                    // Jump into the results at the first playable row.
                    self.search.editing = false;
                    let first = self.rows().iter().position(|r| !matches!(r, Row::Header(_) | Row::Note(_) | Row::Loading)).unwrap_or(0);
                    self.nav_mut().sel = first;
                } else {
                    self.nav_mut().filter_editing = false;
                    return self.activate();
                }
            }
            KeyCode::Tab => {
                self.search.editing = false;
                self.nav_mut().filter_editing = false;
            }
            KeyCode::Down => self.move_sel(1),
            KeyCode::Up => self.move_sel(-1),
            KeyCode::PageDown => self.move_sel(page),
            KeyCode::PageUp => self.move_sel(-page),
            _ => {}
        }
        vec![]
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
                rows.push(Row::Track { t, n, ctx: TrackCtx::View });
            }
            for e in self.upcoming.iter().filter(|e| e.source == "context") {
                n += 1;
                rows.push(Row::Track { t: &e.track, n, ctx: TrackCtx::View });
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
            LibMsg::Art(..) => {}
            LibMsg::Lyrics(uri, r) => {
                self.lyrics.insert(uri, r.map_or_else(Load::Failed, Load::Ready));
            }
            LibMsg::Search(seq, r) => {
                if seq == self.search.seq {
                    self.search.remote = Some(r.map_or_else(Load::Failed, Load::Ready));
                }
            }
        }
        if !self.nav().filter.is_empty() {
            let sel = self.nav().sel;
            self.refilter();
            self.nav_mut().sel = sel;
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
        self.stack = vec![Nav::new(View::Section(s))];
        self.focus = Focus::Content;
    }

    fn push(&mut self, view: View) {
        self.stack.push(Nav::new(view));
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
        enum Act { None, Play(String, Option<String>, Option<u64>), Single(String), Open(View), NeedsUser }
        let act = match self.rows().get(sel) {
            Some(Row::PlayAll) => match &ctx {
                Some(c) => Act::Play(c.clone(), None, None),
                None => Act::NeedsUser,
            },
            Some(Row::Track { t, ctx: tctx, .. }) => match (tctx, &ctx) {
                (TrackCtx::Liked, _) if !self.lib.user_id.is_empty() => Act::Play(self.lib.liked_uri(), Some(t.uri.clone()), None),
                (TrackCtx::View, Some(c)) => Act::Play(c.clone(), Some(t.uri.clone()), None),
                _ => Act::Single(t.uri.clone()),
            },
            Some(Row::Episode(e)) => Act::Play(
                ctx.clone().unwrap_or_else(|| e.uri.clone()),
                Some(e.uri.clone()),
                // Resume where you left off (unless finished or nearly so).
                (!e.fully_played && e.resume_ms > 10_000 && e.resume_ms + 30_000 < e.duration_ms).then_some(e.resume_ms),
            ),
            Some(Row::Playlist(p)) => Act::Open(View::Playlist((*p).clone())),
            Some(Row::Album(a)) => Act::Open(View::Album((*a).clone())),
            Some(Row::Artist(a)) => Act::Open(View::Artist((*a).clone())),
            Some(Row::Show(s)) => Act::Open(View::Show((*s).clone())),
            _ => Act::None,
        };
        match act {
            Act::Play(context, offset, position) => {
                if let Some(ms) = position {
                    self.toast(format!("Resuming at {}", crate::ui::fmt_ms(ms)));
                }
                vec![Effect::Play { context, offset, position }]
            }
            Act::Single(uri) => vec![Effect::Soloist(Command::Play(Some(uri)))],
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
                    View::Section(_) | View::Search | View::Lyrics => unreachable!(),
                };
                self.push(view);
                vec![eff]
            }
            Act::None => vec![],
        }
    }

    /// A media-key / MPRIS command: same optimistic handling as keys.
    pub fn on_media_key(&mut self, c: Command) -> Vec<Effect> {
        match c {
            Command::Play(None) | Command::Pause => {
                let playing = self.pb.as_ref().is_some_and(|p| p.status == Status::Playing);
                if playing == matches!(c, Command::Play(None)) { vec![] } else { self.toggle_play() }
            }
            Command::Seek(ms) => self.seek_to(ms),
            Command::Volume(v) => self.volume_to(v as i16),
            Command::Shuffle(on) => {
                if let Some(pb) = self.pb.as_mut() { pb.shuffle = on; }
                vec![Effect::Soloist(Command::Shuffle(on))]
            }
            Command::Repeat(r) => {
                if let Some(pb) = self.pb.as_mut() { pb.repeat = r; }
                vec![Effect::Soloist(Command::Repeat(r))]
            }
            other => vec![Effect::Soloist(other)],
        }
    }

    /// Snapshot for MPRIS / notifications.
    pub fn now_playing(&self) -> crate::desktop::NowPlaying {
        let Some(pb) = self.pb.as_ref() else { return Default::default() };
        let t = pb.item.clone().unwrap_or_default();
        crate::desktop::NowPlaying {
            art_url: t.cover("large").or(t.cover("default")).unwrap_or_default().to_owned(),
            uri: t.uri,
            title: t.title,
            artists: t.artists,
            album: t.album,
            length_ms: t.duration_ms,
            status: pb.status,
            volume: pb.volume,
            shuffle: pb.shuffle,
            repeat: pb.repeat,
            position_ms: pb.position_now(),
        }
    }

    // ------------------------------------------------------------ menus

    fn open_palette(&mut self) {
        let now = self.pb.as_ref().and_then(|p| p.item.as_ref()).map(|t| t.uri.clone());
        self.menu = Some(Menu::palette(crate::menu::all_commands(self.cfg.notifications, self.cfg.album_art, now.as_deref())));
    }

    /// Right-click menu for content row `i`.
    fn open_row_menu(&mut self, i: usize, at: (u16, u16)) {
        let (title, items) = match self.rows().get(i) {
            Some(Row::Track { t, .. }) => {
                let mut v = vec![
                    Item::new("Play", "enter", Action::Activate(i)),
                    Item::new("Add to queue", "", Action::AddToQueue(t.uri.clone())),
                ];
                if let Some(a) = t.artists.first() {
                    v.push(Item::new(format!("Find artist: {a}"), "", Action::SearchFor(a.clone())));
                }
                if !t.album.is_empty() {
                    v.push(Item::new(format!("Find album: {}", t.album), "", Action::SearchFor(format!("{} {}", t.album, t.artists.first().cloned().unwrap_or_default()))));
                }
                v.push(Item::new("Copy link", "", Action::CopyLink(t.uri.clone())));
                (t.title.clone(), v)
            }
            Some(Row::Episode(e)) => (e.name.clone(), vec![
                Item::new("Play", "enter", Action::Activate(i)),
                Item::new("Add to queue", "", Action::AddToQueue(e.uri.clone())),
                Item::new("Copy link", "", Action::CopyLink(e.uri.clone())),
            ]),
            Some(Row::Playlist(pl)) => (pl.name.clone(), vec![Item::new("Open", "enter", Action::Activate(i)), Item::new("Copy link", "", Action::CopyLink(pl.uri.clone()))]),
            Some(Row::Album(a)) => (a.name.clone(), vec![
                Item::new("Open", "enter", Action::Activate(i)),
                Item::new(format!("Find artist: {}", a.artists.first().cloned().unwrap_or_default()), "", Action::SearchFor(a.artists.first().cloned().unwrap_or_default())),
                Item::new("Copy link", "", Action::CopyLink(a.uri.clone())),
            ]),
            Some(Row::Artist(a)) => (a.name.clone(), vec![Item::new("Open", "enter", Action::Activate(i)), Item::new("Copy link", "", Action::CopyLink(a.uri.clone()))]),
            Some(Row::Show(sh)) => (sh.name.clone(), vec![Item::new("Open", "enter", Action::Activate(i)), Item::new("Copy link", "", Action::CopyLink(sh.uri.clone()))]),
            Some(Row::PlayAll) => ("Play all".into(), vec![Item::new("Play", "enter", Action::Activate(i))]),
            _ => return,
        };
        self.menu = Some(Menu::context(title, items, Some(at)));
    }

    fn on_menu_key(&mut self, k: KeyEvent) -> Vec<Effect> {
        let Some(m) = self.menu.as_mut() else { return vec![] };
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => self.menu = None,
            KeyCode::Char('p') if ctrl => self.menu = None,
            KeyCode::Up => m.move_sel(-1),
            KeyCode::Down | KeyCode::Tab => m.move_sel(1),
            KeyCode::Char('k') if ctrl || m.query.is_none() => m.move_sel(-1),
            KeyCode::Char('j') if ctrl || m.query.is_none() => m.move_sel(1),
            KeyCode::Enter => {
                let act = m.selected().map(|i| i.action.clone());
                self.menu = None;
                if let Some(a) = act {
                    return self.run_action(a);
                }
            }
            KeyCode::Backspace => {
                if let Some(q) = m.query.as_mut() {
                    q.pop();
                    m.refilter();
                }
            }
            KeyCode::Char('u') if ctrl => {
                if let Some(q) = m.query.as_mut() {
                    q.clear();
                    m.refilter();
                }
            }
            KeyCode::Char(c) if !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                if let Some(q) = m.query.as_mut() {
                    q.push(c);
                    m.refilter();
                } else if c == 'q' {
                    self.menu = None;
                }
            }
            _ => {}
        }
        vec![]
    }

    fn run_action(&mut self, a: Action) -> Vec<Effect> {
        match a {
            Action::Key(c) => self.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)),
            Action::Activate(i) => {
                self.focus = Focus::Content;
                self.nav_mut().sel = i;
                self.activate()
            }
            Action::AddToQueue(uri) => {
                self.toast("Added to queue");
                vec![Effect::Soloist(Command::AddToQueue(uri)), Effect::Soloist(Command::GetQueue(50))]
            }
            Action::CopyLink(uri) => {
                let Some(link) = crate::menu::web_link(&uri) else { return vec![] };
                if self.clipboard.is_none() {
                    self.clipboard = arboard::Clipboard::new().ok();
                }
                match self.clipboard.as_mut().map(|c| c.set_text(link.clone())) {
                    Some(Ok(())) => self.toast(format!("Copied {link}")),
                    _ => self.toast("Couldn't reach the clipboard"),
                }
                vec![]
            }
            Action::SearchFor(q) => {
                self.open_search();
                self.search.query = q;
                self.search.editing = false;
                self.research();
                vec![]
            }
            Action::ToggleNotifications => {
                self.cfg.notifications = !self.cfg.notifications;
                self.cfg_dirty = true;
                self.toast(if self.cfg.notifications { "Notifications on" } else { "Notifications off" });
                vec![]
            }
            Action::ToggleAlbumArt => {
                self.cfg.album_art = !self.cfg.album_art;
                self.cfg_dirty = true;
                if self.cfg.album_art && self.art.is_none() {
                    self.toast("Album art on (restart soloplay to show it)");
                } else {
                    self.toast(if self.cfg.album_art { "Album art on" } else { "Album art off" });
                }
                vec![]
            }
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
        if ctrl && k.code == KeyCode::Char('c') {
            self.quit = true;
            return vec![];
        }
        if self.menu.is_some() {
            return self.on_menu_key(k);
        }
        if ctrl && k.code == KeyCode::Char('p') {
            self.open_palette();
            return vec![];
        }
        if self.typing() {
            return self.on_typing_key(k);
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
            KeyCode::Char('/') => { self.open_search(); vec![] }
            KeyCode::Char('f') if self.nav().view != View::Search => {
                self.focus = Focus::Content;
                self.nav_mut().filter_editing = true;
                vec![]
            }
            KeyCode::Char('i') if self.nav().view == View::Search => { self.search.editing = true; vec![] }
            KeyCode::Backspace | KeyCode::Esc => {
                if !self.nav().filter.is_empty() {
                    self.nav_mut().filter.clear();
                    self.refilter();
                } else if !self.back() {
                    self.focus = Focus::Sidebar;
                }
                vec![]
            }
            KeyCode::Char(c @ '1'..='5') => { self.open_section(c as usize - '1' as usize); vec![] }
            KeyCode::Char('u') => { self.show_queue = !self.show_queue; vec![] }
            KeyCode::Char('t') => { self.cycle_theme(); vec![] }
            KeyCode::Char('y') => { self.toggle_lyrics(); vec![] }
            KeyCode::Char('T') => { self.toggle_dynamic_accent(); vec![] }
            _ => vec![],
        }
    }

    fn scroll_queue(&mut self, d: isize) {
        let max = self.upcoming.len().saturating_sub(1);
        self.queue_scroll = (self.queue_scroll as isize + d).clamp(0, max as isize) as usize;
    }

    fn on_mouse(&mut self, m: MouseEvent) -> Vec<Effect> {
        let p = Pt::new(m.column, m.row);
        if let Some(menu) = self.menu.as_mut() {
            let r = menu.rows;
            match m.kind {
                MouseEventKind::Down(MouseButton::Left) if r.contains(p) => {
                    let i = (m.row - r.y) as usize;
                    if i < menu.shown.len() {
                        menu.sel = i;
                        let a = menu.selected().map(|it| it.action.clone());
                        self.menu = None;
                        if let Some(a) = a {
                            return self.run_action(a);
                        }
                    }
                }
                MouseEventKind::Moved if r.contains(p) => {
                    let i = (m.row - r.y) as usize;
                    if i < menu.shown.len() {
                        menu.sel = i;
                    }
                }
                MouseEventKind::ScrollUp => menu.move_sel(-1),
                MouseEventKind::ScrollDown => menu.move_sel(1),
                MouseEventKind::Down(_) => self.menu = None,
                _ => {}
            }
            return vec![];
        }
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
                    match s {
                        Some(s) => {
                            let i = Section::ALL.iter().position(|x| x == s).unwrap_or(0);
                            self.open_section(i);
                        }
                        None => self.open_search(),
                    }
                    return vec![];
                }
                if h.input.contains(p) {
                    if self.nav().view == View::Search {
                        self.search.editing = true;
                    } else {
                        self.nav_mut().filter_editing = true;
                    }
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
            MouseEventKind::Down(MouseButton::Right) if h.content_rows.contains(p) => {
                let row = self.nav().scroll + (m.row - h.content_rows.y) as usize;
                if row < self.rows().len() {
                    self.focus = Focus::Content;
                    self.nav_mut().sel = row;
                    self.open_row_menu(row, (m.column, m.row));
                } else {
                    self.back();
                }
                vec![]
            }
            MouseEventKind::Down(MouseButton::Right) if h.content.contains(p) => {
                // Right-click outside the rows = back.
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

/// Rank `(index, text)` items against `query` (fzf-style fuzzy matching);
/// returns the best `max` indices, best first, ties in original order.
pub fn fuzzy_rank<'a>(query: &str, items: impl Iterator<Item = (usize, &'a str)>, max: usize) -> Vec<usize> {
    use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
    use nucleo_matcher::{Config, Matcher, Utf32Str};
    let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize)> = items
        .filter_map(|(i, text)| pattern.score(Utf32Str::new(text, &mut buf), &mut matcher).map(|s| (s, i)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(max).map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_ranks_best_first() {
        let items = ["Lil Peep downtown", "Young Thug Power", "Young Stoner Life Slam the Door", "Thug Life"];
        let r = fuzzy_rank("yng thug", items.iter().enumerate().map(|(i, s)| (i, *s)), 10);
        assert_eq!(r.first(), Some(&1));
        assert!(!r.contains(&0));
        assert!(fuzzy_rank("zzzz", items.iter().enumerate().map(|(i, s)| (i, *s)), 10).is_empty());
    }
}
