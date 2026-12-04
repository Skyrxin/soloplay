//! Desktop integration: MPRIS (media keys, GNOME/KDE media widgets,
//! `playerctl`) and "now playing" notifications.
//!
//! The MPRIS server is single-threaded (Rc inside), so it runs on its own
//! thread with a local runtime and talks to the app over channels.

use mpris_server::{LoopStatus, Metadata, PlaybackStatus, Player, Time, TrackId};
use soloplay_core::{Command, Repeat, Status};
use tokio::sync::mpsc;

/// What MPRIS should show. Sent whenever it changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub uri: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub art_url: String,
    pub length_ms: u64,
    pub status: Status,
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub position_ms: u64,
}

impl NowPlaying {
    /// Same track and controls (position excluded).
    pub fn same_except_position(&self, o: &Self) -> bool {
        Self { position_ms: 0, ..self.clone() } == Self { position_ms: 0, ..o.clone() }
    }
}

pub struct Mpris {
    tx: mpsc::UnboundedSender<NowPlaying>,
}

impl Mpris {
    /// Start the MPRIS server. Commands from media keys arrive on the
    /// returned receiver. Returns None if the session bus isn't available.
    pub fn spawn() -> (Self, mpsc::UnboundedReceiver<Command>) {
        let (state_tx, mut state_rx) = mpsc::unbounded_channel::<NowPlaying>();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<Command>();
        std::thread::Builder::new()
            .name("mpris".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                let local = tokio::task::LocalSet::new();
                local.block_on(&rt, async move {
                    let player = match Player::builder("soloplay")
                        .identity("soloplay")
                        .desktop_entry("soloplay")
                        .can_play(true)
                        .can_pause(true)
                        .can_go_next(true)
                        .can_go_previous(true)
                        .can_seek(true)
                        .can_control(true)
                        .build()
                        .await
                    {
                        Ok(p) => p,
                        Err(e) => {
                            tracing::warn!("MPRIS unavailable: {e}");
                            return;
                        }
                    };
                    let cur = std::rc::Rc::new(std::cell::RefCell::new(NowPlaying::default()));
                    let send = |c: Command| {
                        let tx = cmd_tx.clone();
                        move |_: &Player| {
                            let _ = tx.send(c.clone());
                        }
                    };
                    player.connect_play(send(Command::Play(None)));
                    player.connect_pause(send(Command::Pause));
                    player.connect_stop(send(Command::Pause));
                    player.connect_next(send(Command::Next));
                    player.connect_previous(send(Command::Prev));
                    {
                        let tx = cmd_tx.clone();
                        let cur = cur.clone();
                        player.connect_play_pause(move |_| {
                            let playing = cur.borrow().status == Status::Playing;
                            let _ = tx.send(if playing { Command::Pause } else { Command::Play(None) });
                        });
                    }
                    {
                        let tx = cmd_tx.clone();
                        let cur = cur.clone();
                        player.connect_seek(move |_, offset| {
                            let pos = cur.borrow().position_ms as i64 + offset.as_millis();
                            let _ = tx.send(Command::Seek(pos.max(0) as u64));
                        });
                    }
                    {
                        let tx = cmd_tx.clone();
                        player.connect_set_position(move |_, _, t| {
                            let _ = tx.send(Command::Seek(t.as_millis().max(0) as u64));
                        });
                    }
                    {
                        let tx = cmd_tx.clone();
                        player.connect_set_volume(move |_, v| {
                            let _ = tx.send(Command::Volume((v.clamp(0.0, 1.0) * 100.0).round() as u8));
                        });
                    }
                    {
                        let tx = cmd_tx.clone();
                        player.connect_set_shuffle(move |_, on| {
                            let _ = tx.send(Command::Shuffle(on));
                        });
                    }
                    {
                        let tx = cmd_tx.clone();
                        player.connect_set_loop_status(move |_, l| {
                            let _ = tx.send(Command::Repeat(match l {
                                LoopStatus::None => Repeat::Off,
                                LoopStatus::Playlist => Repeat::Context,
                                LoopStatus::Track => Repeat::Track,
                            }));
                        });
                    }
                    tokio::task::spawn_local(player.run());

                    while let Some(np) = state_rx.recv().await {
                        let prev = cur.replace(np.clone());
                        player.set_position(Time::from_millis(np.position_ms as i64));
                        if prev.uri != np.uri || prev.title != np.title || prev.art_url != np.art_url {
                            let _ = player.set_metadata(metadata(&np)).await;
                        }
                        if prev.status != np.status {
                            let _ = player
                                .set_playback_status(match np.status {
                                    Status::Playing | Status::Buffering => PlaybackStatus::Playing,
                                    Status::Paused => PlaybackStatus::Paused,
                                    Status::Idle => PlaybackStatus::Stopped,
                                })
                                .await;
                        }
                        if prev.volume != np.volume {
                            let _ = player.set_volume(np.volume as f64 / 100.0).await;
                        }
                        if prev.shuffle != np.shuffle {
                            let _ = player.set_shuffle(np.shuffle).await;
                        }
                        if prev.repeat != np.repeat {
                            let _ = player
                                .set_loop_status(match np.repeat {
                                    Repeat::Off => LoopStatus::None,
                                    Repeat::Context => LoopStatus::Playlist,
                                    Repeat::Track => LoopStatus::Track,
                                })
                                .await;
                        }
                        // A jump in position (seek) must be signalled.
                        let expected = prev.position_ms;
                        if prev.uri == np.uri && np.position_ms.abs_diff(expected) > 3_000 {
                            let _ = player.seeked(Time::from_millis(np.position_ms as i64)).await;
                        }
                    }
                });
            })
            .ok();
        (Self { tx: state_tx }, cmd_rx)
    }

    pub fn update(&self, np: NowPlaying) {
        let _ = self.tx.send(np);
    }
}

fn metadata(np: &NowPlaying) -> Metadata {
    // Object paths allow only [A-Za-z0-9_].
    let id: String = np.uri.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let mut b = Metadata::builder()
        .title(np.title.clone())
        .artist(np.artists.clone())
        .album(np.album.clone())
        .length(Time::from_millis(np.length_ms as i64));
    if let Ok(tid) = TrackId::try_from(format!("/io/soloplay/track/{}", if id.is_empty() { "none" } else { &id })) {
        b = b.trackid(tid);
    }
    if !np.art_url.is_empty() {
        b = b.art_url(np.art_url.clone());
    }
    b.build()
}

/// Show (or replace) the "now playing" notification.
pub fn notify_track(np: &NowPlaying, icon: Option<&std::path::Path>, last_id: &std::sync::Arc<std::sync::atomic::AtomicU32>) {
    let np = np.clone();
    let icon = icon.map(|p| p.to_string_lossy().into_owned());
    let last_id = last_id.clone();
    tokio::task::spawn_blocking(move || {
        let mut n = notify_rust::Notification::new();
        n.appname("soloplay")
            .summary(&np.title)
            .body(&format!("{}\n{}", np.artists.join(", "), np.album))
            .timeout(notify_rust::Timeout::Milliseconds(4000))
            .hint(notify_rust::Hint::Transient(true));
        if let Some(i) = &icon {
            n.icon(i);
        } else {
            n.icon("audio-x-generic");
        }
        let prev = last_id.load(std::sync::atomic::Ordering::Relaxed);
        if prev != 0 {
            n.id(prev);
        }
        if let Ok(h) = n.show() {
            last_id.store(h.id(), std::sync::atomic::Ordering::Relaxed);
        }
    });
}
