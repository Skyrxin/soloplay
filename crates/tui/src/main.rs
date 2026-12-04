mod app;
mod ui;

use anyhow::Result;
use crossterm::{
    event::{DisableMouseCapture, EnableMouseCapture, EventStream},
    execute,
};
use futures_util::StreamExt;
use soloplay_core::{DaemonConfig, Event, Session};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

#[tokio::main]
async fn main() -> Result<()> {
    init_logging();
    // Fail before touching the terminal if Soloist isn't installed.
    let cfg = DaemonConfig::detect()?;
    let (session, events) = Session::start(cfg.clone());

    let mut term = ratatui::init();
    execute!(std::io::stdout(), EnableMouseCapture)?;
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(std::io::stdout(), DisableMouseCapture);
        prev_hook(info);
    }));

    let result = run(&mut term, &session, events, cfg.device_name).await;

    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    session.shutdown().await;
    result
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
    let Some(dir) = dirs_cache() else { return };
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

fn dirs_cache() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(Into::into)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))
        .map(|d| d.join("soloplay"))
}
