mod app;
mod setup;
mod ui;

use anyhow::Result;
use crossterm::{
    event::{DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, EventStream},
    execute,
};
use futures_util::StreamExt;
use soloplay_core::{Config, DaemonConfig, Event, Session};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

const HELP: &str = "\
soloplay: a fast terminal Spotify player built on Spotify Soloist

USAGE:
    soloplay           start the player (runs setup first if needed)
    soloplay setup     run setup again (new key, app or login)
    soloplay update    download the latest Soloist build from Spotify
    soloplay --help    show this help
    soloplay --version
";

enum Mode {
    Play,
    Setup,
    Update,
}

#[tokio::main]
async fn main() -> Result<()> {
    let mode = match std::env::args().nth(1).as_deref() {
        None => Mode::Play,
        Some("setup") => Mode::Setup,
        Some("update") => Mode::Update,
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

    let mut term = ratatui::init();
    execute!(std::io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste);
        prev_hook(info);
    }));

    let result = app_main(&mut term, &mut cfg, mode).await;

    let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    if let Ok(Some(session)) = &result {
        session.shutdown().await;
    }
    result.map(|_| ())
}

/// Returns the session (to shut down after the terminal is restored).
async fn app_main(term: &mut ratatui::DefaultTerminal, cfg: &mut Config, mode: Mode) -> Result<Option<Session>> {
    let needs = setup::Needs::check(cfg, matches!(mode, Mode::Setup));
    let needs = if matches!(mode, Mode::Update) { needs.force_install() } else { needs };
    if needs.any() && !setup::run(term, cfg, needs).await? {
        return Ok(None);
    }
    let dcfg = DaemonConfig::from_config(cfg)?;
    let (session, events) = Session::start(dcfg.clone());
    run(term, &session, events, dcfg.device_name).await?;
    Ok(Some(session))
}

async fn run(
    term: &mut ratatui::DefaultTerminal,
    session: &Session,
    mut events: UnboundedReceiver<Event>,
    device_name: String,
) -> Result<()> {
    let mut app = app::App::new(device_name);
    let mut input = EventStream::new();
    // Only drives redraws while something moves (progress, spinners).
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    term.draw(|f| ui::draw(f, &mut app))?;
    loop {
        tokio::select! {
            Some(e) = events.recv() => {
                app.on_event(e);
                // Coalesce bursts (connect sends several frames at once).
                while let Ok(e) = events.try_recv() { app.on_event(e); }
            }
            Some(Ok(ev)) = input.next() => {
                for cmd in app.on_input(ev) { session.send(cmd); }
            }
            _ = tick.tick() => {
                if !app.animating() { continue; }
            }
        }
        if app.quit {
            return Ok(());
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
