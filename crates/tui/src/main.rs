mod app;
mod art;
mod desktop;
mod doctor;
mod menu;
mod setup;
mod theme;
mod ui;

use anyhow::Result;
use crossterm::{
    event::{DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, EventStream},
    execute,
};
use futures_util::StreamExt;
use app::{Effect, LibMsg};
use soloplay_core::library::{self, Library};
use soloplay_core::webapi::WebApi;
use soloplay_core::{Command, Config, DaemonConfig, Event, Session};
use std::time::Duration;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

const HELP: &str = "\
soloplay: a fast terminal Spotify player built on Spotify Soloist

USAGE:
    soloplay           start the player (runs setup first if needed)
    soloplay setup     run setup again (new key, app or login)
    soloplay update    download the latest Soloist build from Spotify
    soloplay doctor    check the setup and say how to fix problems
    soloplay --help    show this help
    soloplay --version
";

enum Mode {
    Play,
    Setup,
    Update,
}

fn main() -> Result<()> {
    // A music player idles most of the time: few threads, and one malloc
    // arena per thread is wasted memory (~10 MB saved). Must run before any
    // thread starts.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?.block_on(real_main())
}

async fn real_main() -> Result<()> {
    let mode = match std::env::args().nth(1).as_deref() {
        None => Mode::Play,
        Some("setup") => Mode::Setup,
        Some("update") => Mode::Update,
        Some("doctor") => {
            let ok = doctor::run().await?;
            std::process::exit(if ok { 0 } else { 1 });
        }
        Some("-V" | "--version") => {
            println!("soloplay {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            return Ok(());
        }
        Some(other) => {
            eprint!("unknown command `{other}`\n\n{HELP}");
            std::process::exit(2);
        }
    };
    init_logging();
    let mut cfg = Config::load()?;

    theme::set(theme::THEMES[theme::by_name(&cfg.theme)].pal);
    let mut term = ratatui::init();
    // Ask the terminal which graphics protocol it supports (before reading input).
    let picker = if cfg.album_art {
        Some(ratatui_image::picker::Picker::from_query_stdio().unwrap_or_else(|_| ratatui_image::picker::Picker::halfblocks()))
    } else {
        None
    };
    execute!(std::io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste);
        prev_hook(info);
    }));

    let result = app_main(&mut term, &mut cfg, mode, picker).await;

    let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    if let Ok(Some(session)) = &result {
        session.shutdown().await;
    }
    result.map(|_| ())
}

/// Returns the session (to shut down after the terminal is restored).
async fn app_main(
    term: &mut ratatui::DefaultTerminal,
    cfg: &mut Config,
    mode: Mode,
    picker: Option<ratatui_image::picker::Picker>,
) -> Result<Option<Session>> {
    let needs = setup::Needs::check(cfg, matches!(mode, Mode::Setup));
    let needs = if matches!(mode, Mode::Update) { needs.force_install() } else { needs };
    if needs.any() && !setup::run(term, cfg, needs).await? {
        return Ok(None);
    }
    let dcfg = DaemonConfig::from_config(cfg)?;
    let (session, events) = Session::start(dcfg.clone());
    // Cached library: on screen with the first frame (~2 ms to read).
    let lib = library::load_library();
    let (lib_tx, lib_rx) = mpsc::unbounded_channel();
    let (api_tx, api_rx) = tokio::sync::oneshot::channel();
    let api_expected = cfg.client_id.is_some();
    if let Some(id) = cfg.client_id.clone() {
        tokio::spawn(sync_library(id, lib.clone(), lib_tx.clone(), api_tx));
    }
    let app = App::new(dcfg.device_name, lib, api_expected, cfg.clone(), picker.map(art::Art::new));
    run(term, &session, events, lib_rx, lib_tx, api_rx, app).await?;
    Ok(Some(session))
}

use app::App;

/// Connect to the Web API and refresh every library section in parallel.
/// Each section is sent to the UI as soon as it arrives.
async fn sync_library(
    client_id: String,
    cached: Library,
    tx: UnboundedSender<LibMsg>,
    api_out: tokio::sync::oneshot::Sender<WebApi>,
) {
    let api = match WebApi::connect(&client_id).await {
        Ok(a) => a,
        Err(e) => {
            let _ = tx.send(LibMsg::ApiUnavailable(format!("Spotify login problem: {e:#}. Run `soloplay setup`.")));
            return;
        }
    };
    let _ = api_out.send(api.clone());
    let me = match library::user_id(&api).await {
        Ok(id) => id,
        Err(e) => {
            let _ = tx.send(LibMsg::ApiUnavailable(format!("Couldn't reach Spotify: {e:#}")));
            return;
        }
    };
    let _ = tx.send(LibMsg::UserId(me.clone()));
    tokio::join!(
        async { let _ = tx.send(LibMsg::Liked(e(library::fetch_liked(&api, &cached.liked).await))); },
        async { let _ = tx.send(LibMsg::Playlists(e(library::fetch_playlists(&api, &me).await))); },
        async { let _ = tx.send(LibMsg::Albums(e(library::fetch_albums(&api).await))); },
        async { let _ = tx.send(LibMsg::Artists(e(library::fetch_artists(&api).await))); },
        async { let _ = tx.send(LibMsg::Shows(e(library::fetch_shows(&api).await))); },
    );
}

fn e<T>(r: anyhow::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("{e:#}"))
}

/// Carry out an effect: Soloist commands go straight to the session;
/// Web API work runs as a background task that reports back on `tx`.
fn dispatch(eff: Effect, session: &Session, api: Option<&WebApi>, tx: &UnboundedSender<LibMsg>) {
    let Some(api) = api.cloned() else {
        match eff {
            Effect::Soloist(c) => session.send(c),
            // No Web API yet: Soloist can still play a single URI.
            Effect::Play { context, offset, .. } => session.send(Command::Play(Some(offset.unwrap_or(context)))),
            _ => {
                let _ = tx.send(LibMsg::PlayFailed("not connected to Spotify yet".into()));
            }
        }
        return;
    };
    let tx = tx.clone();
    let err = |e: anyhow::Error| format!("{e:#}");
    match eff {
        Effect::Soloist(c) => session.send(c),
        Effect::Play { context, offset, position } => {
            let session = session.clone();
            tokio::spawn(async move {
                let Some(device) = library::soloist_device_id() else {
                    session.send(Command::Play(Some(offset.unwrap_or(context))));
                    return;
                };
                if let Err(e) = library::play_context(&api, &device, &context, offset.as_deref(), position).await {
                    tracing::warn!("play_context failed: {e:#}");
                    // Fall back to Soloist directly (plays the item without its context).
                    session.send(Command::Play(Some(offset.unwrap_or(context))));
                }
            });
        }
        Effect::OpenPlaylist(p) => {
            tokio::spawn(async move {
                let r = library::fetch_playlist(&api, &p).await.map_err(err);
                let _ = tx.send(LibMsg::Playlist(p.id, r));
            });
        }
        Effect::OpenAlbum(a) => {
            tokio::spawn(async move {
                let r = library::fetch_album_tracks(&api, &a).await.map_err(err);
                let _ = tx.send(LibMsg::AlbumTracks(a.id, r));
            });
        }
        Effect::OpenArtist(a) => {
            tokio::spawn(async move {
                let r = library::fetch_artist_albums(&api, &a).await.map_err(err);
                let _ = tx.send(LibMsg::ArtistAlbums(a.id, r));
            });
        }
        Effect::Search { query, seq, me } => {
            tokio::spawn(async move {
                let r = library::search(&api, &query, &me).await.map_err(err);
                let _ = tx.send(LibMsg::Search(seq, r));
            });
        }
        Effect::Lyrics(t) => {
            tokio::spawn(async move {
                let r = soloplay_core::lyrics::fetch(&t.title, &t.artists, &t.album, t.duration_ms).await.map_err(err);
                let _ = tx.send(LibMsg::Lyrics(t.uri, r));
            });
        }
        Effect::OpenShow(s) => {
            tokio::spawn(async move {
                let r = library::fetch_episodes(&api, &s).await.map_err(err);
                let _ = tx.send(LibMsg::Episodes(s.id, r));
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run(
    term: &mut ratatui::DefaultTerminal,
    session: &Session,
    mut events: UnboundedReceiver<Event>,
    mut lib_rx: UnboundedReceiver<LibMsg>,
    lib_tx: UnboundedSender<LibMsg>,
    mut api_rx: tokio::sync::oneshot::Receiver<WebApi>,
    mut app: App,
) -> Result<()> {
    let mut api: Option<WebApi> = None;
    let (mpris, mut mpris_rx) = desktop::Mpris::spawn();
    let mut last_np = desktop::NowPlaying::default();
    let notify_id = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let mut first_track = true;
    let mut pending_notify: Option<desktop::NowPlaying> = None;
    let mut input = EventStream::new();
    // Only drives redraws while something moves (progress, spinners).
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    term.draw(|f| ui::draw(f, &mut app))?;
    loop {
        tokio::select! {
            Some(e) = events.recv() => {
                app.on_event(e);
                while let Ok(e) = events.try_recv() { app.on_event(e); }
            }
            Some(m) = lib_rx.recv() => {
                let mut msgs = vec![m];
                while let Ok(m) = lib_rx.try_recv() { msgs.push(m); }
                for m in msgs {
                    if let LibMsg::Art(url, loaded) = m {
                        let (img, path) = loaded.map(|(i, p)| (Some(i), Some(p))).unwrap_or((None, None));
                        app.on_art(url.clone(), img);
                        if let Some(np) = pending_notify.take_if(|np| app.art_url() == url || np.uri != app.now_playing().uri) {
                            if np.uri == app.now_playing().uri {
                                desktop::notify_track(&np, path.as_deref(), &notify_id);
                            }
                        }
                    } else {
                        app.on_lib(m);
                    }
                }
                if std::mem::take(&mut app.lib_dirty) {
                    let snapshot = app.lib.clone();
                    tokio::task::spawn_blocking(move || library::store_cached("library.json", &snapshot));
                }
            }
            Ok(a) = &mut api_rx, if api.is_none() => api = Some(a),
            Some(cmd) = mpris_rx.recv() => {
                // Media keys: apply optimistically like a key press.
                for eff in app.on_media_key(cmd) { dispatch(eff, session, api.as_ref(), &lib_tx); }
            }
            Some(Ok(ev)) = input.next() => {
                for eff in app.on_input(ev) { dispatch(eff, session, api.as_ref(), &lib_tx); }
            }
            _ = tick.tick() => {
                if !app.animating() { continue; }
            }
        }
        if app.quit {
            return Ok(());
        }
        if let Some(t) = app.wanted_lyrics() {
            dispatch(Effect::Lyrics(t), session, api.as_ref(), &lib_tx);
        }
        if let Some(eff) = app.take_due_search() {
            dispatch(eff, session, api.as_ref(), &lib_tx);
        }
        let np = app.now_playing();
        if np != last_np {
            let changed_track = np.uri != last_np.uri && !np.uri.is_empty();
            // Position-only changes are sent at most every ~second.
            if !np.same_except_position(&last_np) || np.position_ms.abs_diff(last_np.position_ms) >= 1000 {
                mpris.update(np.clone());
                if changed_track && !first_track && app.cfg.notifications {
                    // Shown once the cover is ready, so it can carry the art.
                    pending_notify = Some(np.clone());
                }
                if changed_track {
                    first_track = false;
                }
                last_np = np;
            }
        }
        // Fetch art for a new track.
        let url = app.art_url();
        match app.art.as_mut() {
            Some(a) if a.wanted != url => {
                a.wanted = url.clone();
                a.clear();
                if url.is_empty() {
                    if let Some(np) = pending_notify.take() {
                        desktop::notify_track(&np, None, &notify_id);
                    }
                } else {
                    let tx = lib_tx.clone();
                    tokio::spawn(async move {
                        let r = art::load(url.clone()).await;
                        let _ = tx.send(LibMsg::Art(url, r));
                    });
                }
            }
            Some(_) => {}
            None => {
                if let Some(np) = pending_notify.take() {
                    desktop::notify_track(&np, None, &notify_id);
                }
            }
        }
        if std::mem::take(&mut app.cfg_dirty) {
            let _ = app.cfg.save();
        }
        term.draw(|f| ui::draw(f, &mut app))?;
    }
}


fn init_logging() {
    let Ok(dir) = soloplay_core::config::cache_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    let Ok(file) = std::fs::File::create(dir.join("soloplay.log")) else { return };
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("SOLOPLAY_LOG").unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::sync::Mutex::new(file))
        .with_ansi(false)
        .try_init();
}
