//! First-run setup: install Soloist, save its API key, connect the user's
//! Spotify app, log in. Each step starts itself as soon as the previous one
//! finishes; copying the key / client ID in the browser is picked up from
//! the clipboard automatically.

use crate::theme::p;
use crate::ui::spinner;
use anyhow::Result;
use crossterm::event::{Event as TermEvent, EventStream, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use futures_util::StreamExt;
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Position as Pt, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Paragraph},
};
use soloplay_core::{Config, auth, config, daemon, install};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const DASHBOARD_SOLOIST: &str = "https://developer.spotify.com/dashboard/soloist";
const DASHBOARD_CREATE: &str = "https://developer.spotify.com/dashboard/create";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Install,
    Key,
    App,
    Login,
    Done,
}

#[derive(Clone, Debug)]
enum St {
    Todo,
    Doing(String),
    Done(String),
    Failed(String),
}

enum Msg {
    Progress(u64, Option<u64>),
    Installed(Result<install::Installed, String>),
    KeySaved(Result<(), String>),
    LoggedIn(Result<String, String>),
    Clip(String),
}

/// What needs doing. `force` re-runs key/app/login even if already done.
pub struct Needs {
    install: bool,
    key: bool,
    app: bool,
    login: bool,
}

impl Needs {
    pub fn check(cfg: &Config, force: bool) -> Self {
        let installed = daemon::find_soloist().and_then(|b| install::inspect(&b));
        let logged_in = cfg.client_id.as_deref().and_then(auth::load).is_some();
        Self {
            install: installed.is_none_or(|i| i.needs_update()),
            key: force || !config::soloist_key_saved(),
            app: force || cfg.client_id.is_none(),
            login: force || !logged_in,
        }
    }
    pub fn any(&self) -> bool {
        self.install || self.key || self.app || self.login
    }
    pub fn force_install(mut self) -> Self {
        self.install = true;
        self
    }
}

#[derive(Default, Clone, Copy)]
struct Hits {
    open: Rect,
    copy: Rect,
    retry: Rect,
}

struct Setup {
    cfg: Config,
    st: [St; 4],
    step: Step,
    input: String,
    clip_baseline: Option<String>,
    clip_latest: Option<String>,
    clip_ok: bool,
    clipboard: Option<arboard::Clipboard>,
    progress: Option<(u64, Option<u64>)>,
    soloist_bin: Option<std::path::PathBuf>,
    step_started: Instant,
    login_task: Option<tokio::task::JoinHandle<()>>,
    toast: Option<(String, Instant)>,
    hits: Hits,
    tx: mpsc::UnboundedSender<Msg>,
    finished_at: Option<Instant>,
}

/// Run the setup screen. Returns Ok(true) when finished, Ok(false) if the
/// user quit. Updates and saves `cfg`.
pub async fn run(term: &mut ratatui::DefaultTerminal, cfg: &mut Config, needs: Needs) -> Result<bool> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let clip_ok = spawn_clipboard_watcher(tx.clone());
    let done = |s: &str| St::Done(s.to_owned());
    let installed = daemon::find_soloist().and_then(|b| install::inspect(&b));
    let mut s = Setup {
        cfg: cfg.clone(),
        st: [
            if needs.install { St::Todo } else { done(&installed.as_ref().map(installed_label).unwrap_or_default()) },
            if needs.key { St::Todo } else { done("already saved") },
            if needs.app { St::Todo } else { done(&short_id(cfg.client_id.as_deref().unwrap_or(""))) },
            if needs.login { St::Todo } else { done("already logged in") },
        ],
        step: Step::Install,
        input: String::new(),
        clip_baseline: None,
        clip_latest: None,
        clip_ok,
        clipboard: arboard::Clipboard::new().ok(),
        progress: None,
        soloist_bin: installed.map(|i| i.path),
        step_started: Instant::now(),
        login_task: None,
        toast: None,
        hits: Hits::default(),
        tx,
        finished_at: None,
    };
    s.advance();

    let mut input = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        term.draw(|f| draw(f, &mut s))?;
        tokio::select! {
            Some(m) = rx.recv() => s.on_msg(m),
            Some(Ok(ev)) = input.next() => {
                if s.on_input(ev) {
                    if let Some(t) = s.login_task.take() { t.abort(); }
                    return Ok(false);
                }
            }
            _ = tick.tick() => {}
        }
        if s.finished_at.is_some_and(|t| t.elapsed() > Duration::from_millis(900)) {
            *cfg = s.cfg.clone();
            return Ok(true);
        }
    }
}

fn installed_label(i: &install::Installed) -> String {
    format!("Soloist {} · {} days left", i.version, i.days_left())
}

fn short_id(id: &str) -> String {
    if id.len() > 8 { format!("{}…{}", &id[..4], &id[id.len() - 4..]) } else { id.to_owned() }
}

impl Setup {
    fn idx(step: Step) -> usize {
        step as usize
    }

    fn toast(&mut self, m: impl Into<String>) {
        self.toast = Some((m.into(), Instant::now()));
    }

    /// Move to the first unfinished step and kick it off.
    fn advance(&mut self) {
        let next = [Step::Install, Step::Key, Step::App, Step::Login]
            .into_iter()
            .find(|s| !matches!(self.st[Self::idx(*s)], St::Done(_)))
            .unwrap_or(Step::Done);
        self.step = next;
        self.step_started = Instant::now();
        self.input.clear();
        // Anything already on the clipboard is not an answer to this step.
        self.clip_baseline = self.clip_latest.clone();
        match next {
            Step::Install => self.start_install(),
            Step::Key => {
                self.st[1] = St::Doing("waiting for you to copy the key".into());
                open_url(DASHBOARD_SOLOIST);
            }
            Step::App => {
                self.st[2] = St::Doing("waiting for you to copy the Client ID".into());
                open_url(DASHBOARD_CREATE);
            }
            Step::Login => self.start_login(),
            Step::Done => {
                if let Err(e) = self.cfg.save() {
                    self.toast(format!("could not save config: {e:#}"));
                }
                self.finished_at = Some(Instant::now());
            }
        }
    }

    fn start_install(&mut self) {
        self.st[0] = St::Doing("downloading from Spotify…".into());
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let dest = match config::default_soloist_bin() {
                Ok(d) => daemon::find_soloist().unwrap_or(d),
                Err(e) => return drop(tx.send(Msg::Installed(Err(format!("{e:#}"))))),
            };
            let ptx = tx.clone();
            let r = install::install(&dest, move |d, t| drop(ptx.send(Msg::Progress(d, t)))).await;
            let _ = tx.send(Msg::Installed(r.map_err(|e| format!("{e:#}"))));
        });
    }

    fn start_login(&mut self) {
        let Some(client_id) = self.cfg.client_id.clone() else { return };
        self.st[3] = St::Doing("approve soloplay in your browser".into());
        self.step_started = Instant::now();
        let redirect = self.cfg.redirect_uri.clone();
        let tx = self.tx.clone();
        if let Some(t) = self.login_task.take() {
            t.abort();
        }
        self.login_task = Some(tokio::spawn(async move {
            let r = async {
                let t = auth::login(&client_id, &redirect, open_url).await?;
                let name = auth::display_name(&t.access_token).await.unwrap_or_else(|_| "you".into());
                auth::save(&t)?;
                anyhow::Ok(name)
            }
            .await;
            let _ = tx.send(Msg::LoggedIn(r.map_err(|e| format!("{e:#}"))));
        }));
    }

    fn save_key(&mut self, key: String) {
        let Some(bin) = self.soloist_bin.clone() else {
            self.st[1] = St::Failed("Soloist is not installed".into());
            return;
        };
        self.st[1] = St::Doing("saving key…".into());
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = async {
                use tokio::io::AsyncWriteExt;
                let data_dir = config::soloist_data_dir()?;
                let mut child = tokio::process::Command::new(bin)
                    .arg("setup-api-key")
                    .arg("--data-dir")
                    .arg(&data_dir)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped())
                    .spawn()?;
                let mut stdin = child.stdin.take().unwrap();
                stdin.write_all(key.trim().as_bytes()).await?;
                stdin.write_all(b"\n").await?;
                drop(stdin);
                let out = child.wait_with_output().await?;
                if !out.status.success() {
                    anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
                }
                anyhow::Ok(())
            }
            .await;
            let _ = tx.send(Msg::KeySaved(r.map_err(|e| format!("{e:#}"))));
        });
    }

    /// Try to use `text` as the answer to the current step.
    fn submit(&mut self, text: &str, from_clipboard: bool) -> bool {
        match self.step {
            Step::Key if config::looks_like_api_key(text) => {
                self.save_key(text.trim().to_owned());
                true
            }
            Step::App => match config::extract_client_id(text) {
                Some(id) => {
                    self.st[2] = St::Done(short_id(&id));
                    self.cfg.client_id = Some(id);
                    if let Err(e) = self.cfg.save() {
                        self.toast(format!("could not save config: {e:#}"));
                    }
                    self.advance();
                    true
                }
                None => {
                    if !from_clipboard {
                        self.toast("That isn't a Client ID (32 letters/numbers). Copy it from your app's page.");
                    }
                    false
                }
            },
            Step::Key => {
                if !from_clipboard {
                    self.toast("That doesn't look like a Soloist key. Copy it with the dashboard's Copy button.");
                }
                false
            }
            _ => false,
        }
    }

    fn on_msg(&mut self, m: Msg) {
        match m {
            Msg::Progress(d, t) => self.progress = Some((d, t)),
            Msg::Installed(Ok(i)) => {
                self.progress = None;
                self.st[0] = St::Done(installed_label(&i));
                self.soloist_bin = Some(i.path);
                self.advance();
            }
            Msg::Installed(Err(e)) => {
                self.progress = None;
                self.st[0] = St::Failed(e);
            }
            Msg::KeySaved(Ok(())) => {
                self.st[1] = St::Done("saved".into());
                self.advance();
            }
            Msg::KeySaved(Err(e)) => self.st[1] = St::Failed(e),
            Msg::LoggedIn(Ok(name)) => {
                self.login_task = None;
                self.st[3] = St::Done(format!("logged in as {name}"));
                self.advance();
            }
            Msg::LoggedIn(Err(e)) => {
                self.login_task = None;
                self.st[3] = St::Failed(e);
            }
            Msg::Clip(text) => {
                let fresh = self.clip_baseline.as_deref() != Some(text.as_str());
                self.clip_latest = Some(text.clone());
                if fresh && matches!(self.step, Step::Key | Step::App) && !matches!(self.st[Self::idx(self.step)], St::Failed(_)) {
                    self.submit(&text, true);
                }
            }
        }
    }

    fn retry(&mut self) {
        match self.step {
            Step::Install => self.start_install(),
            Step::Key => {
                self.st[1] = St::Doing("waiting for you to copy the key".into());
                open_url(DASHBOARD_SOLOIST);
            }
            Step::App => open_url(DASHBOARD_CREATE),
            Step::Login => self.start_login(),
            Step::Done => {}
        }
    }

    fn copy_redirect(&mut self) {
        let uri = self.cfg.redirect_uri.clone();
        match self.clipboard.as_mut().map(|c| c.set_text(uri.clone())) {
            Some(Ok(())) => {
                // Don't treat our own copy as the user's answer.
                self.clip_baseline = Some(uri);
                self.toast("Redirect URI copied. Paste it into the Redirect URIs field.");
            }
            _ => self.toast("Couldn't copy. Select the address with the mouse instead."),
        }
    }

    /// Returns true to quit setup.
    fn on_input(&mut self, ev: TermEvent) -> bool {
        match ev {
            TermEvent::Paste(text) => {
                if matches!(self.step, Step::Key | Step::App) {
                    self.input = text.trim().to_owned();
                    if self.submit(&text, false) {
                        self.input.clear();
                    }
                }
            }
            TermEvent::Key(k) if k.kind != KeyEventKind::Release => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    KeyCode::Char('c') if ctrl => return true,
                    KeyCode::Esc => return true,
                    KeyCode::Char('o') if ctrl => self.retry_open(),
                    KeyCode::Char('y') if ctrl => self.copy_redirect(),
                    KeyCode::Char('r') if ctrl => self.retry(),
                    KeyCode::Enter => {
                        if self.step == Step::Done {
                            self.finished_at = Some(Instant::now() - Duration::from_secs(1));
                        } else if !self.input.is_empty() {
                            let t = self.input.clone();
                            if self.submit(&t, false) {
                                self.input.clear();
                            }
                        } else if matches!(self.st[Self::idx(self.step)], St::Failed(_)) {
                            self.retry();
                        }
                    }
                    KeyCode::Backspace => {
                        self.input.pop();
                    }
                    KeyCode::Char(c) if !ctrl && matches!(self.step, Step::Key | Step::App) => self.input.push(c),
                    _ => {}
                }
            }
            TermEvent::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                let p = Pt::new(m.column, m.row);
                if self.hits.open.contains(p) {
                    self.retry_open();
                } else if self.hits.copy.contains(p) {
                    self.copy_redirect();
                } else if self.hits.retry.contains(p) {
                    self.retry();
                }
            }
            _ => {}
        }
        false
    }

    fn retry_open(&mut self) {
        match self.step {
            Step::Key => open_url(DASHBOARD_SOLOIST),
            Step::App => open_url(DASHBOARD_CREATE),
            Step::Login => self.start_login(),
            Step::Install => open_url(install::DOWNLOADS_PAGE),
            Step::Done => {}
        }
    }
}

fn open_url(url: &str) {
    let _ = open::that_detached(url);
}

/// Poll the clipboard on a background thread; send each new value once.
fn spawn_clipboard_watcher(tx: mpsc::UnboundedSender<Msg>) -> bool {
    let Ok(mut cb) = arboard::Clipboard::new() else { return false };
    std::thread::spawn(move || {
        let mut last: Option<String> = None;
        loop {
            if let Ok(t) = cb.get_text() {
                if last.as_deref() != Some(t.as_str()) {
                    last = Some(t.clone());
                    if tx.send(Msg::Clip(t)).is_err() {
                        return;
                    }
                }
            }
            if tx.is_closed() {
                return;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    });
    true
}

// ------------------------------------------------------------------ drawing

fn draw(f: &mut Frame, s: &mut Setup) {
    let mut hits = Hits::default();
    let area = f.area();
    let w = 84.min(area.width);
    let [col] = Layout::horizontal([Constraint::Length(w)]).flex(Flex::Center).areas(area);

    let titles = ["Install Soloist", "Soloist key", "Your Spotify app", "Log in"];
    let mut lines: Vec<Line> = vec![
        Line::from(vec![" ♪ ".fg(p().accent).bold(), "Welcome to soloplay".fg(p().text).bold()]),
        Line::from("   Four quick steps. Most of them happen on their own.").fg(p().dim),
        Line::from(""),
    ];
    // Rows whose buttons need hit rects: (line index, kind, x offset, width)
    let mut buttons: Vec<(usize, &'static str, u16, u16)> = Vec::new();

    for (i, title) in titles.iter().enumerate() {
        let active = s.step as usize == i;
        let (icon, detail, color) = match &s.st[i] {
            St::Done(d) => ("✓".fg(p().accent2), d.clone(), p().dim),
            St::Doing(d) => (Span::from(spinner()).fg(p().accent), d.clone(), p().text),
            St::Failed(_) => ("✕".fg(p().err), "failed".into(), p().err),
            St::Todo => ("○".fg(p().faint), String::new(), p().faint),
        };
        let num = format!(" {}. ", i + 1);
        lines.push(Line::from(vec![
            Span::from(" "),
            icon,
            num.fg(if active { p().accent } else { p().faint }),
            Span::from(title.to_string()).style(if active { Style::new().fg(p().text).bold() } else { Style::new().fg(p().dim) }),
            "  ".into(),
            detail.fg(color),
        ]));
        if active {
            body(s, i, &mut lines, &mut buttons);
            lines.push(Line::from(""));
        }
    }
    lines.push(Line::from(vec![
        " ○".fg(p().faint),
        " 5. ".fg(p().faint),
        "Pair".fg(p().dim),
        "  next screen: tap your device once in a Spotify app".fg(p().faint),
    ]));
    if s.step == Step::Done {
        lines.push(Line::from(""));
        lines.push(Line::from("   All set! Starting the player…").fg(p().accent2).bold());
    }

    let h = (lines.len() as u16 + 2).min(area.height);
    let [card] = Layout::vertical([Constraint::Length(h)]).flex(Flex::Center).areas(col);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(p().accent))
        .title(Line::from(" soloplay setup ").fg(p().dim));
    let inner = block.inner(card);
    for (li, kind, x, bw) in buttons {
        let r = Rect::new(inner.x + x, inner.y + li as u16, bw, 1).intersection(inner);
        match kind {
            "open" => hits.open = r,
            "copy" => hits.copy = r,
            _ => hits.retry = r,
        }
    }
    f.render_widget(Paragraph::new(lines).block(block), card);

    // Footer: toast or key hints.
    let foot = Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1);
    if let Some((m, t)) = &s.toast {
        if t.elapsed() < Duration::from_secs(5) {
            f.render_widget(Paragraph::new(format!(" {m}")).fg(p().warn), foot);
        } else {
            s.toast = None;
        }
    } else {
        let hints = [("ctrl+o", "open page again"), ("ctrl+y", "copy redirect URI"), ("ctrl+r", "retry"), ("esc", "quit")];
        let mut spans = vec![Span::from(" ")];
        for (k, d) in hints {
            spans.push(k.fg(p().accent).bold());
            spans.push(format!(" {d}   ").fg(p().dim));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), foot);
    }
    s.hits = hits;
}

fn button(label: &str) -> Span<'static> {
    Span::styled(format!(" {label} "), Style::new().fg(p().on_accent).bg(p().accent).bold())
}

/// Instructions under the active step.
fn body(s: &Setup, i: usize, lines: &mut Vec<Line>, buttons: &mut Vec<(usize, &'static str, u16, u16)>) {
    let ind = "       ";
    let push_btn = |lines: &mut Vec<Line>, buttons: &mut Vec<(usize, &'static str, u16, u16)>, label: &str, kind: &'static str, prefix: Vec<Span<'static>>| {
        let x: u16 = prefix.iter().map(|sp| sp.width() as u16).sum();
        let b = button(label);
        buttons.push((lines.len(), kind, x, b.width() as u16));
        let mut v = prefix;
        v.push(b);
        lines.push(Line::from(v));
    };
    if let St::Failed(e) = &s.st[i] {
        for l in wrap(e, 70) {
            lines.push(Line::from(format!("{ind}{l}")).fg(p().err));
        }
        if i == 3 && e.contains("in use") {
            lines.push(Line::from(format!("{ind}Close other soloplay/spotify_player login windows first.")).fg(p().dim));
        }
        push_btn(lines, buttons, "Try again (enter)", "retry", vec![Span::from(ind)]);
        return;
    }
    match i {
        0 => {
            let (d, t) = s.progress.unwrap_or((0, None));
            let mb = |b: u64| b as f64 / 1_048_576.0;
            let pct = t.map(|t| d as f64 / t.max(1) as f64).unwrap_or(0.0);
            let w = 40usize;
            let filled = (pct * w as f64) as usize;
            lines.push(Line::from(vec![
                Span::from(ind),
                "━".repeat(filled).fg(p().accent),
                "─".repeat(w - filled).fg(p().faint),
                format!("  {:.1} / {:.1} MB", mb(d), mb(t.unwrap_or(d))).fg(p().dim),
            ]));
            lines.push(Line::from(format!("{ind}Straight from Spotify's servers (soloist-builds.spotifycdn.com).")).fg(p().faint));
        }
        1 => {
            lines.push(Line::from(format!("{ind}Your browser opened the Spotify dashboard. There:")).fg(p().dim));
            lines.push(Line::from(vec![Span::from(ind), "1. ".fg(p().accent), "Click ".fg(p().text), "Generate".fg(p().text).bold(), " (accept the terms if asked)".fg(p().dim)]));
            lines.push(Line::from(vec![Span::from(ind), "2. ".fg(p().accent), "Click ".fg(p().text), "Copy".fg(p().text).bold(), ": soloplay picks it up by itself".fg(p().dim)]));
            input_line(s, lines, "or paste the key here");
            push_btn(lines, buttons, "Open dashboard again", "open", vec![Span::from(ind)]);
        }
        2 => {
            lines.push(Line::from(format!("{ind}Spotify needs a small app of your own (one time, ~30 s):")).fg(p().dim));
            lines.push(Line::from(vec![Span::from(ind), "1. ".fg(p().accent), "App name ".fg(p().text), "soloplay".fg(p().text).bold(), ", any description".fg(p().dim)]));
            push_btn(lines, buttons, "Copy", "copy", vec![
                Span::from(ind),
                "2. ".fg(p().accent),
                "Redirect URI ".fg(p().text),
                s.cfg.redirect_uri.clone().fg(p().accent2).bold(),
                "  ".into(),
            ]);
            lines.push(Line::from(vec![Span::from(ind), "3. ".fg(p().accent), "Tick ".fg(p().text), "Web API".fg(p().text).bold(), ", accept the terms, ".fg(p().dim), "Save".fg(p().text).bold()]));
            lines.push(Line::from(vec![Span::from(ind), "4. ".fg(p().accent), "Copy the ".fg(p().text), "Client ID".fg(p().text).bold(), ": soloplay picks it up by itself".fg(p().dim)]));
            input_line(s, lines, "or paste the Client ID here");
            push_btn(lines, buttons, "Open dashboard again", "open", vec![Span::from(ind)]);
        }
        3 => {
            lines.push(Line::from(format!("{ind}A Spotify tab opened. Click Agree; this screen continues by itself.")).fg(p().dim));
            if s.step_started.elapsed() > Duration::from_secs(6) {
                lines.push(Line::from(""));
                lines.push(Line::from(format!("{ind}Browser says \"redirect_uri: Not matching configuration\"?")).fg(p().warn));
                lines.push(Line::from(vec![
                    Span::from(ind),
                    "Add exactly ".fg(p().dim),
                    s.cfg.redirect_uri.clone().fg(p().accent2).bold(),
                    " in your app's Settings".fg(p().dim),
                ]));
                lines.push(Line::from(format!("{ind}→ Redirect URIs, click Save, then try again.")).fg(p().dim));
                push_btn(lines, buttons, "Try again", "retry", vec![Span::from(ind)]);
            }
        }
        _ => {}
    }
}

fn input_line(s: &Setup, lines: &mut Vec<Line>, placeholder: &str) {
    let ind = "       ";
    let shown = if s.input.is_empty() {
        format!("{placeholder} (ctrl+shift+v)").fg(p().faint)
    } else {
        // Never echo a secret in full.
        let masked: String = if s.step == Step::Key && s.input.len() > 6 {
            format!("{}{}", s.input.chars().take(4).collect::<String>(), "•".repeat(s.input.chars().count().saturating_sub(4).min(40)))
        } else {
            s.input.clone()
        };
        masked.fg(p().text)
    };
    let clip = if s.clip_ok { "  ⧉ watching clipboard".fg(p().faint) } else { "".into() };
    lines.push(Line::from(vec![Span::from(ind), "› ".fg(p().accent), shown, "▏".fg(p().accent), clip]));
}

fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for word in s.split_whitespace() {
        let cur = out.last_mut().unwrap();
        if !cur.is_empty() && cur.len() + 1 + word.len() > w {
            out.push(word.to_owned());
        } else {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
    }
    out
}
