//! Typed view of the Soloist WebSocket API.
//!
//! Parsing is deliberately lenient (missing fields become defaults) so a new
//! Soloist build that adds fields never breaks the UI.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub uri: String,
    pub kind: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_ms: u64,
    /// (size, url) pairs: "small" | "default" | "large" | "xlarge".
    pub covers: Vec<(String, String)>,
}

impl Track {
    pub fn artists_joined(&self) -> String {
        self.artists.join(", ")
    }
    pub fn cover(&self, size: &str) -> Option<&str> {
        self.covers.iter().find(|(s, _)| s == size).map(|(_, u)| u.as_str())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Playing,
    Paused,
    Buffering,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    Context,
    Track,
}

impl Repeat {
    pub fn next(self) -> Self {
        match self {
            Repeat::Off => Repeat::Context,
            Repeat::Context => Repeat::Track,
            Repeat::Track => Repeat::Off,
        }
    }
}

/// Position snapshot; interpolate locally instead of polling.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Position {
    pub position_ms: u64,
    /// Wall-clock epoch ms at which `position_ms` was measured.
    pub timestamp_ms: i64,
    pub speed: f64,
}

impl Position {
    pub fn now(&self, playing: bool, duration_ms: u64) -> u64 {
        let mut p = self.position_ms as f64;
        if playing && self.timestamp_ms > 0 {
            let elapsed = (now_ms() - self.timestamp_ms).max(0) as f64;
            p += elapsed * if self.speed > 0.0 { self.speed } else { 1.0 };
        }
        let p = p.max(0.0) as u64;
        if duration_ms > 0 { p.min(duration_ms) } else { p }
    }
    pub fn fixed(position_ms: u64) -> Self {
        Self { position_ms, timestamp_ms: now_ms(), speed: 1.0 }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Actions {
    pub pause: bool,
    pub resume: bool,
    pub seek: bool,
    pub skip_next: bool,
    pub skip_prev: bool,
    pub seek_step_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playback {
    pub status: Status,
    pub item: Option<Track>,
    pub context_uri: Option<String>,
    pub context_name: Option<String>,
    pub position: Position,
    pub volume: u8,
    pub is_active: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub actions: Actions,
}

impl Playback {
    pub fn position_now(&self) -> u64 {
        let dur = self.item.as_ref().map(|t| t.duration_ms).unwrap_or(0);
        self.position.now(self.status == Status::Playing, dur)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AuthState {
    pub logged_in: bool,
    pub is_active: bool,
    pub device_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QueueEntry {
    pub uid: String,
    /// "context" | "queue" | "autoplay"
    pub source: String,
    pub track: Track,
}

/// Everything the session reports to the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Daemon started/attached and WebSocket connected.
    Connected { owned: bool },
    /// WebSocket dropped; the session is reconnecting/restarting.
    Disconnected(String),
    /// Soloist build expired (exit code 10). Needs an update.
    Expired,
    Auth(AuthState),
    State(Playback),
    TrackChanged(Option<Track>),
    StatusChanged(Status),
    VolumeChanged(u8),
    DeviceChanged { is_active: bool, device_name: String },
    ContextChanged { uri: Option<String>, name: Option<String> },
    OptionsChanged { shuffle: bool, repeat: Repeat },
    PositionSync(Position),
    Queue { previous: Vec<QueueEntry>, upcoming: Vec<QueueEntry> },
    /// Command accepted (not yet applied).
    CommandAccepted(String),
    Error(String),
}

/// Commands the UI can send.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Play(Option<String>),
    Pause,
    Next,
    Prev,
    Seek(u64),
    Volume(u8),
    Shuffle(bool),
    Repeat(Repeat),
    AddToQueue(String),
    Activate,
    GetState,
    GetQueue(u32),
}

impl Command {
    /// One or more WS frames (repeat needs two).
    pub fn to_frames(&self) -> Vec<Value> {
        let c = |name: &str| json!({"type": "command", "command": name});
        let with = |name: &str, k: &str, v: Value| {
            let mut o = c(name);
            o[k] = v;
            o
        };
        match self {
            Command::Play(None) => vec![c("play")],
            Command::Play(Some(uri)) => vec![with("play", "uri", json!(uri))],
            Command::Pause => vec![c("pause")],
            Command::Next => vec![c("skip_next")],
            Command::Prev => vec![c("skip_prev")],
            Command::Seek(ms) => vec![with("seek", "position_ms", json!(ms))],
            Command::Volume(v) => vec![with("set_volume", "volume", json!(v.min(&100)))],
            Command::Shuffle(on) => vec![with("set_shuffle", "enabled", json!(on))],
            Command::Repeat(r) => vec![
                with("set_repeat_context", "enabled", json!(*r == Repeat::Context)),
                with("set_repeat_track", "enabled", json!(*r == Repeat::Track)),
            ],
            Command::AddToQueue(uri) => vec![with("add_to_queue", "uri", json!(uri))],
            Command::Activate => vec![c("activate")],
            Command::GetState => vec![c("get_state")],
            Command::GetQueue(n) => vec![with("get_queue", "limit", json!(n))],
        }
    }
}

// ------------------------------------------------------------------ parsing

fn name_of(entity: &Value) -> String {
    entity["decorations"]["identity"]["name"].as_str().unwrap_or_default().to_owned()
}

pub fn parse_track(v: &Value) -> Option<Track> {
    let uri = v["uri"].as_str()?;
    let d = &v["decorations"];
    Some(Track {
        uri: uri.to_owned(),
        kind: v["entity_type"].as_str().unwrap_or_default().to_owned(),
        title: name_of(v),
        artists: d["creators"]
            .as_array()
            .map(|a| a.iter().map(|c| name_of(&c["entity"])).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default(),
        album: name_of(&d["parent"]["entity"]),
        duration_ms: d["playback"]["duration_ms"].as_u64().unwrap_or(0),
        covers: d["visual_identity"]["cover"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|c| Some((c["size"].as_str()?.to_owned(), c["url"].as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

fn parse_status(v: &Value) -> Status {
    match v.as_str() {
        Some("playing") => Status::Playing,
        Some("paused") => Status::Paused,
        Some("buffering") => Status::Buffering,
        _ => Status::Idle,
    }
}

fn parse_repeat(v: &Value) -> Repeat {
    match v.as_str() {
        Some("context") => Repeat::Context,
        Some("track") => Repeat::Track,
        _ => Repeat::Off,
    }
}

fn parse_position(v: &Value) -> Position {
    Position {
        position_ms: v["position_ms"].as_u64().unwrap_or(0),
        timestamp_ms: v["timestamp_ms"].as_i64().unwrap_or(0),
        speed: v["speed"].as_f64().unwrap_or(1.0),
    }
}

fn parse_actions(v: &Value) -> Actions {
    let has = |k: &str| v.get(k).is_some();
    Actions {
        pause: has("pause"),
        resume: has("resume") || has("play"),
        seek: has("seek"),
        skip_next: has("skip_next"),
        skip_prev: has("skip_prev"),
        seek_step_ms: v["seek_forward"]["step_ms"].as_u64().unwrap_or(15_000),
    }
}

fn parse_queue(v: &Value) -> Vec<QueueEntry> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    Some(QueueEntry {
                        uid: e["uid"].as_str().unwrap_or_default().to_owned(),
                        source: e["source"].as_str().unwrap_or_default().to_owned(),
                        track: parse_track(&e["item"])?,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_playback(v: &Value) -> Playback {
    Playback {
        status: parse_status(&v["status"]),
        item: parse_track(&v["item"]),
        context_uri: v["context"]["uri"].as_str().map(str::to_owned),
        context_name: Some(name_of(&v["context"])).filter(|s| !s.is_empty()),
        position: parse_position(&v["position"]),
        volume: v["volume"].as_u64().unwrap_or(0).min(100) as u8,
        is_active: v["is_active"].as_bool().unwrap_or(false),
        shuffle: v["options"]["shuffle"].as_bool().unwrap_or(false),
        repeat: parse_repeat(&v["options"]["repeat"]),
        actions: parse_actions(&v["available_actions"]),
    }
}

/// Parse one server frame. Unknown types are ignored (None).
pub fn parse_event(v: &Value) -> Option<Event> {
    Some(match v["type"].as_str()? {
        "auth_state" => Event::Auth(AuthState {
            logged_in: v["logged_in"].as_bool().unwrap_or(false),
            is_active: v["is_active"].as_bool().unwrap_or(false),
            device_name: v["device_name"].as_str().unwrap_or_default().to_owned(),
        }),
        "playback_state" => Event::State(parse_playback(v)),
        "track_changed" => Event::TrackChanged(parse_track(&v["item"])),
        "playback_changed" => Event::StatusChanged(parse_status(&v["status"])),
        "volume_changed" => Event::VolumeChanged(v["volume"].as_u64().unwrap_or(0).min(100) as u8),
        "device_changed" => Event::DeviceChanged {
            is_active: v["is_active"].as_bool().unwrap_or(false),
            device_name: v["device_name"].as_str().unwrap_or_default().to_owned(),
        },
        "context_changed" => Event::ContextChanged {
            uri: v["context"]["uri"].as_str().map(str::to_owned),
            name: Some(name_of(&v["context"])).filter(|s| !s.is_empty()),
        },
        "options_changed" => Event::OptionsChanged {
            shuffle: v["options"]["shuffle"].as_bool().unwrap_or(false),
            repeat: parse_repeat(&v["options"]["repeat"]),
        },
        "position_sync" => Event::PositionSync(parse_position(&v["position"])),
        "queue_changed" | "queue" => Event::Queue {
            previous: parse_queue(&v["previous"]),
            upcoming: parse_queue(&v["upcoming"]),
        },
        "command_result" => Event::CommandAccepted(v["command"].as_str().unwrap_or_default().to_owned()),
        "error" => Event::Error(v["message"].as_str().unwrap_or("unknown error").to_owned()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_playback_state() {
        let v: Value = serde_json::from_str(r#"{
          "type":"playback_state","status":"playing",
          "item":{"uri":"spotify:track:6VUt","entity_type":"track","decorations":{
             "identity":{"name":"Work (feat. Madd)"},
             "creators":[{"entity":{"uri":"spotify:artist:a","entity_type":"artist","decorations":{"identity":{"name":"Shobee"}}}},
                         {"entity":{"uri":"spotify:artist:b","entity_type":"artist","decorations":{"identity":{"name":"Madd"}}}}],
             "parent":{"entity":{"uri":"spotify:album:x","entity_type":"album","decorations":{"identity":{"name":"HOWLS"}}}},
             "visual_identity":{"cover":[{"url":"https://i/s","size":"small"},{"url":"https://i/l","size":"large"}]},
             "playback":{"duration_ms":196000}}},
          "context":{"uri":"spotify:user:me:collection","decorations":{"identity":{"name":"Liked Songs"}}},
          "position":{"position_ms":172495,"timestamp_ms":1796418061321,"speed":1},
          "volume":100,"is_active":true,
          "options":{"shuffle":false,"repeat":"off"},
          "available_actions":{"pause":{},"seek":{},"seek_forward":{"step_ms":15000},"skip_next":{},"skip_prev":{}}
        }"#).unwrap();
        let Some(Event::State(p)) = parse_event(&v) else { panic!() };
        let t = p.item.unwrap();
        assert_eq!(t.title, "Work (feat. Madd)");
        assert_eq!(t.artists_joined(), "Shobee, Madd");
        assert_eq!(t.album, "HOWLS");
        assert_eq!(t.duration_ms, 196000);
        assert_eq!(t.cover("large"), Some("https://i/l"));
        assert_eq!(p.context_name.as_deref(), Some("Liked Songs"));
        assert_eq!(p.status, Status::Playing);
        assert!(p.actions.pause && p.actions.skip_next && !p.actions.resume);
    }

    #[test]
    fn position_interpolates_and_clamps() {
        let p = Position { position_ms: 1000, timestamp_ms: now_ms() - 500, speed: 1.0 };
        let now = p.now(true, 10_000);
        assert!((1450..=1700).contains(&now), "{now}");
        assert_eq!(p.now(false, 10_000), 1000);
        assert_eq!(p.now(true, 1200), 1200);
    }

    #[test]
    fn repeat_needs_two_frames() {
        let f = Command::Repeat(Repeat::Track).to_frames();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0]["enabled"], json!(false));
        assert_eq!(f[1]["command"], json!("set_repeat_track"));
        assert_eq!(f[1]["enabled"], json!(true));
    }
}
