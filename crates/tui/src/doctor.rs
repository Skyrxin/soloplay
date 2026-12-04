//! `soloplay doctor`: check every piece of the setup and say how to fix it.
//! Prints no secrets (key and tokens are only checked for presence/validity).

use soloplay_core::{Config, auth, config, daemon, install};

struct Report {
    problems: usize,
}

fn c(code: &str, s: &str) -> String {
    use std::io::IsTerminal;
    if std::io::stdout().is_terminal() { format!("\x1b[{code}m{s}\x1b[0m") } else { s.to_owned() }
}

impl Report {
    fn ok(&self, what: &str, detail: impl AsRef<str>) {
        println!("  {} {what:<22} {}", c("32", "✓"), detail.as_ref());
    }
    fn warn(&self, what: &str, detail: impl AsRef<str>) {
        println!("  {} {what:<22} {}", c("33", "!"), detail.as_ref());
    }
    fn bad(&mut self, what: &str, detail: impl AsRef<str>, fix: &str) {
        self.problems += 1;
        println!("  {} {what:<22} {}\n      → {fix}", c("31", "✗"), detail.as_ref());
    }
}

pub async fn run() -> anyhow::Result<bool> {
    let mut r = Report { problems: 0 };
    println!("soloplay {} doctor\n", env!("CARGO_PKG_VERSION"));

    // Config
    let cfg = match Config::load() {
        Ok(c) => {
            r.ok("config", config::config_dir().map(|d| d.join("config.toml").display().to_string()).unwrap_or_default());
            c
        }
        Err(e) => {
            r.bad("config", format!("{e:#}"), "fix or delete ~/.config/soloplay/config.toml");
            Config::default()
        }
    };

    // Soloist binary
    match daemon::find_soloist().map(|b| (install::inspect(&b), b)) {
        None => r.bad("Soloist", "not installed", "run `soloplay setup` (downloads it from Spotify)"),
        Some((None, b)) => r.bad("Soloist", format!("{} doesn't run", b.display()), "run `soloplay update`"),
        Some((Some(i), _)) => {
            let left = i.days_left();
            if left <= 0 {
                r.bad("Soloist", format!("{} has expired", i.version), "run `soloplay update`");
            } else if i.needs_update() {
                r.warn("Soloist", format!("{} · expires in {left} days (soloplay updates it at start)", i.version));
            } else {
                r.ok("Soloist", format!("{} · {left} days left", i.version));
            }
        }
    }

    // Soloist API key (presence only)
    if config::soloist_key_saved() {
        r.ok("Soloist API key", "saved");
    } else {
        r.bad("Soloist API key", "missing", "run `soloplay setup`");
    }

    // Spotify app + login
    match cfg.client_id.as_deref() {
        None => r.bad("Spotify app", "no client ID", "run `soloplay setup`"),
        Some(id) => {
            r.ok("Spotify app", format!("client ID …{} · redirect {}", &id[id.len().saturating_sub(4)..], cfg.redirect_uri));
            match auth::valid_tokens(id).await {
                Ok(t) => match auth::display_name(&t.access_token).await {
                    Ok(name) => r.ok("Spotify login", format!("signed in as {name}")),
                    Err(e) => r.bad("Spotify login", format!("token works offline only: {e:#}"), "check your internet, or `soloplay setup`"),
                },
                Err(e) => r.bad("Spotify login", format!("{e:#}"), "run `soloplay setup` to sign in again"),
            }
        }
    }

    // Running daemon
    match config::soloist_data_dir().ok().and_then(|d| daemon::ws_url(&d)) {
        Some(url) => match tokio::time::timeout(std::time::Duration::from_secs(2), tokio_tungstenite::connect_async(url.as_str())).await {
            Ok(Ok(_)) => r.ok("Soloist running", "control socket answers"),
            _ => r.warn("Soloist running", "stale socket file (cleaned up when soloplay starts)"),
        },
        None => r.ok("Soloist running", "no (soloplay starts it)"),
    }

    // Network reachability (no account data sent)
    let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(5)).build()?;
    for (name, url) in [("Spotify API", "https://api.spotify.com/"), ("lyrics (lrclib.net)", "https://lrclib.net/")] {
        match http.head(url).send().await {
            Ok(_) => r.ok(name, "reachable"),
            Err(e) => r.warn(name, format!("unreachable: {e}")),
        }
    }

    // Desktop integration
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
        r.ok("media keys", "D-Bus session found");
    } else {
        r.warn("media keys", "no D-Bus session: media keys and notifications are off");
    }
    let term = std::env::var("TERM_PROGRAM").or_else(|_| std::env::var("TERM")).unwrap_or_default();
    r.ok("terminal", if term.is_empty() { "unknown".into() } else { term });

    println!();
    if r.problems == 0 {
        println!("All good. Run `soloplay`.");
    } else {
        println!("{} problem{} found.", r.problems, if r.problems == 1 { "" } else { "s" });
    }
    Ok(r.problems == 0)
}
