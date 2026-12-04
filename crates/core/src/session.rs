//! One background task that owns the Soloist daemon and its WebSocket.
//!
//! The UI talks to it through [`Session`] (commands in) and an event
//! receiver (events out). It reconnects, restarts a crashed daemon with
//! backoff, and stops an owned daemon on shutdown.

use crate::daemon::{self, DaemonConfig, Expired};
use crate::model::{Command, Event, parse_event};
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

enum Request {
    Cmd(Command),
    Shutdown(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct Session {
    tx: mpsc::UnboundedSender<Request>,
}

impl Session {
    pub fn start(cfg: DaemonConfig) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (etx, erx) = mpsc::unbounded_channel();
        tokio::spawn(run(cfg, rx, etx));
        (Self { tx }, erx)
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(Request::Cmd(cmd));
    }

    /// Stop the daemon if we own it, and end the session.
    pub async fn shutdown(&self) {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(Request::Shutdown(tx)).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(5), rx).await;
        }
    }
}

async fn run(
    cfg: DaemonConfig,
    mut req: mpsc::UnboundedReceiver<Request>,
    ev: mpsc::UnboundedSender<Event>,
) {
    let mut backoff = Duration::from_millis(250);
    loop {
        // 1. Start or attach.
        let (mut daemon, url) = match daemon::ensure(&cfg).await {
            Ok(x) => x,
            Err(e) => {
                if e.is::<Expired>() {
                    let _ = ev.send(Event::Expired);
                } else {
                    let _ = ev.send(Event::Disconnected(format!("{e:#}")));
                }
                tracing::warn!("soloist: {e:#}");
                if wait_or_shutdown(&mut req, backoff).await {
                    return;
                }
                backoff = (backoff * 2).min(Duration::from_secs(10));
                continue;
            }
        };

        // 2. Connect (the port can take a moment to accept).
        let mut sock = None;
        for _ in 0..20 {
            match tokio_tungstenite::connect_async(&url).await {
                Ok((s, _)) => {
                    sock = Some(s);
                    break;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
        let Some(sock) = sock else {
            let _ = ev.send(Event::Disconnected(format!("could not connect to {url}")));
            daemon.stop().await;
            if wait_or_shutdown(&mut req, backoff).await {
                return;
            }
            backoff = (backoff * 2).min(Duration::from_secs(10));
            continue;
        };
        let (mut wr, mut rd) = sock.split();
        let _ = ev.send(Event::Connected { owned: daemon.is_owned() });
        backoff = Duration::from_millis(250);
        let _ = wr.send(text(&Command::GetQueue(50).to_frames()[0])).await;

        // 3. Pump until something breaks.
        let reason = loop {
            tokio::select! {
                msg = rd.next() => match msg {
                    Some(Ok(Message::Text(t))) => {
                        match serde_json::from_str(&t).ok().as_ref().and_then(parse_event) {
                            Some(e) => { let _ = ev.send(e); }
                            None => tracing::debug!("unhandled ws frame: {t}"),
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break "Soloist closed the connection".to_owned(),
                    Some(Err(e)) => break format!("WebSocket error: {e}"),
                    Some(Ok(_)) => {}
                },
                r = req.recv() => match r {
                    Some(Request::Cmd(c)) => {
                        for f in c.to_frames() {
                            if let Err(e) = wr.send(text(&f)).await {
                                let _ = ev.send(Event::Error(format!("send failed: {e}")));
                            }
                        }
                    }
                    Some(Request::Shutdown(done)) => {
                        let _ = wr.close().await;
                        daemon.stop().await;
                        let _ = done.send(());
                        return;
                    }
                    None => { daemon.stop().await; return; }
                },
                code = daemon.exited() => {
                    if code == Some(daemon::EXIT_EXPIRED) {
                        let _ = ev.send(Event::Expired);
                    }
                    break format!("Soloist exited (code {code:?})");
                }
            }
        };
        tracing::warn!("session: {reason}");
        let _ = ev.send(Event::Disconnected(reason));
        if wait_or_shutdown(&mut req, backoff).await {
            daemon.stop().await;
            return;
        }
    }
}

fn text(v: &serde_json::Value) -> Message {
    Message::text(v.to_string())
}

/// Sleep for `d`, but return true early if a shutdown was requested.
/// Commands arriving while disconnected are dropped with an error event.
async fn wait_or_shutdown(req: &mut mpsc::UnboundedReceiver<Request>, d: Duration) -> bool {
    let sleep = tokio::time::sleep(d);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return false,
            r = req.recv() => match r {
                Some(Request::Shutdown(done)) => { let _ = done.send(()); return true; }
                None => return true,
                Some(Request::Cmd(_)) => {}
            }
        }
    }
}
