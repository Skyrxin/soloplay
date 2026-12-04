//! The user's library: fetch from the Web API, cache on disk, revalidate.
//!
//! Startup reads the cache (a few ms) so the UI is full on the first
//! frame; fresh data then arrives section by section in the background.

use crate::model::Track;
use crate::webapi::{WebApi, status_of};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Section {
    Liked,
    Playlists,
    Albums,
    Artists,
    Podcasts,
}

impl Section {
    pub const ALL: [Section; 5] = [Section::Liked, Section::Playlists, Section::Albums, Section::Artists, Section::Podcasts];
    pub fn label(self) -> &'static str {
        match self {
            Section::Liked => "Liked Songs",
            Section::Playlists => "Playlists",
            Section::Albums => "Albums",
            Section::Artists => "Artists",
            Section::Podcasts => "Podcasts",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub uri: String,
    pub name: String,
    pub owner: String,
    pub total: u32,
    pub snapshot_id: String,
    /// Owned or collaborative: only these can list their songs in dev mode.
    pub listable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Album {
    pub id: String,
    pub uri: String,
    pub name: String,
    pub artists: Vec<String>,
    pub year: String,
    pub total: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Artist {
    pub id: String,
    pub uri: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Show {
    pub id: String,
    pub uri: String,
    pub name: String,
    pub publisher: String,
    pub total: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Episode {
    pub uri: String,
    pub name: String,
    pub duration_ms: u64,
    pub release_date: String,
    pub resume_ms: u64,
    pub fully_played: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Library {
    pub user_id: String,
    pub liked: Vec<Track>,
    pub playlists: Vec<Playlist>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub shows: Vec<Show>,
}

impl Library {
    pub fn count(&self, s: Section) -> usize {
        match s {
            Section::Liked => self.liked.len(),
            Section::Playlists => self.playlists.len(),
            Section::Albums => self.albums.len(),
            Section::Artists => self.artists.len(),
            Section::Podcasts => self.shows.len(),
        }
    }
    pub fn liked_uri(&self) -> String {
        format!("spotify:user:{}:collection", self.user_id)
    }
}

// ------------------------------------------------------------------ cache

fn cache_path(name: &str) -> Result<PathBuf> {
    Ok(crate::config::cache_dir()?.join("library").join(name))
}

pub fn load_cached<T: for<'de> Deserialize<'de>>(name: &str) -> Option<T> {
    serde_json::from_slice(&std::fs::read(cache_path(name).ok()?).ok()?).ok()
}

pub fn store_cached<T: Serialize>(name: &str, v: &T) {
    let r = (|| -> Result<()> {
        let p = cache_path(name)?;
        std::fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(v)?)?;
        std::fs::rename(tmp, p)?;
        Ok(())
    })();
    if let Err(e) = r {
        tracing::warn!("cache write {name}: {e:#}");
    }
}

pub fn load_library() -> Library {
    load_cached("library.json").unwrap_or_default()
}

// ------------------------------------------------------------------ parsing

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

fn names(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().map(|x| s(&x["name"])).collect()).unwrap_or_default()
}

/// A Web API track or episode object.
pub fn parse_track(t: &Value) -> Option<Track> {
    let uri = t["uri"].as_str()?;
    if t.is_null() || uri.starts_with("spotify:local:") {
        return None;
    }
    let images = if t["album"].is_object() { &t["album"]["images"] } else { &t["images"] };
    Some(Track {
        uri: uri.to_owned(),
        kind: s(&t["type"]),
        title: s(&t["name"]),
        artists: if t["artists"].is_array() { names(&t["artists"]) } else { vec![s(&t["show"]["name"])] },
        album: if t["album"].is_object() { s(&t["album"]["name"]) } else { s(&t["show"]["name"]) },
        duration_ms: t["duration_ms"].as_u64().unwrap_or(0),
        covers: images
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|i| {
                        let w = i["width"].as_u64().unwrap_or(0);
                        let size = if w >= 600 { "large" } else if w >= 300 { "default" } else { "small" };
                        Some((size.to_owned(), i["url"].as_str()?.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default(),
    })
}

fn parse_playlist(p: &Value, me: &str) -> Option<Playlist> {
    let owner_id = s(&p["owner"]["id"]);
    // Newer responses call the count `items`, older ones `tracks`.
    let total = p["items"]["total"].as_u64().or(p["tracks"]["total"].as_u64()).unwrap_or(0) as u32;
    Some(Playlist {
        id: p["id"].as_str()?.to_owned(),
        uri: s(&p["uri"]),
        name: s(&p["name"]),
        owner: p["owner"]["display_name"].as_str().map(str::to_owned).unwrap_or(owner_id.clone()),
        total,
        snapshot_id: s(&p["snapshot_id"]),
        listable: owner_id == me || p["collaborative"].as_bool().unwrap_or(false),
    })
}

fn parse_album(a: &Value) -> Option<Album> {
    Some(Album {
        id: a["id"].as_str()?.to_owned(),
        uri: s(&a["uri"]),
        name: s(&a["name"]),
        artists: names(&a["artists"]),
        year: s(&a["release_date"]).chars().take(4).collect(),
        total: a["total_tracks"].as_u64().unwrap_or(0) as u32,
    })
}

fn parse_artist(a: &Value) -> Option<Artist> {
    Some(Artist { id: a["id"].as_str()?.to_owned(), uri: s(&a["uri"]), name: s(&a["name"]) })
}

fn parse_show(sh: &Value) -> Option<Show> {
    Some(Show {
        id: sh["id"].as_str()?.to_owned(),
        uri: s(&sh["uri"]),
        name: s(&sh["name"]),
        publisher: s(&sh["publisher"]),
        total: sh["total_episodes"].as_u64().unwrap_or(0) as u32,
    })
}

fn parse_episode(e: &Value) -> Option<Episode> {
    Some(Episode {
        uri: e["uri"].as_str()?.to_owned(),
        name: s(&e["name"]),
        duration_ms: e["duration_ms"].as_u64().unwrap_or(0),
        release_date: s(&e["release_date"]),
        resume_ms: e["resume_point"]["resume_position_ms"].as_u64().unwrap_or(0),
        fully_played: e["resume_point"]["fully_played"].as_bool().unwrap_or(false),
    })
}

// ------------------------------------------------------------------ fetching

pub async fn user_id(api: &WebApi) -> Result<String> {
    Ok(s(&api.get("me").await?["id"]))
}

/// Liked songs. Skips the full download when the newest entry and the count
/// match the cache.
pub async fn fetch_liked(api: &WebApi, cached: &[Track]) -> Result<Vec<Track>> {
    let head = api.get("me/tracks?limit=1").await?;
    let total = head["total"].as_u64().unwrap_or(0) as usize;
    let newest = head["items"][0]["track"]["uri"].as_str().unwrap_or_default();
    if total == cached.len() && cached.first().is_some_and(|t| t.uri == newest) {
        return Ok(cached.to_vec());
    }
    let items = api.all_pages("me/tracks").await?;
    Ok(items.iter().filter_map(|i| parse_track(&i["track"])).collect())
}

pub async fn fetch_playlists(api: &WebApi, me: &str) -> Result<Vec<Playlist>> {
    let items = api.all_pages("me/playlists").await?;
    Ok(items.iter().filter_map(|p| parse_playlist(p, me)).collect())
}

pub async fn fetch_albums(api: &WebApi) -> Result<Vec<Album>> {
    let items = api.all_pages("me/albums").await?;
    Ok(items.iter().filter_map(|i| parse_album(&i["album"])).collect())
}

pub async fn fetch_artists(api: &WebApi) -> Result<Vec<Artist>> {
    let items = api.all_cursor("me/following?type=artist", "artists").await?;
    let mut v: Vec<Artist> = items.iter().filter_map(parse_artist).collect();
    v.sort_by_key(|a| a.name.to_lowercase());
    Ok(v)
}

pub async fn fetch_shows(api: &WebApi) -> Result<Vec<Show>> {
    let items = api.all_pages("me/shows").await?;
    Ok(items.iter().filter_map(|i| parse_show(&i["show"])).collect())
}

/// Result of opening a playlist.
#[derive(Clone, Debug, PartialEq)]
pub enum PlaylistTracks {
    Tracks(Vec<Track>),
    /// Spotify refuses to list songs of playlists the user doesn't own.
    Restricted,
}

#[derive(Serialize, Deserialize)]
struct CachedPlaylist {
    snapshot_id: String,
    tracks: Vec<Track>,
}

pub async fn fetch_playlist(api: &WebApi, p: &Playlist) -> Result<PlaylistTracks> {
    let key = format!("playlist-{}.json", p.id);
    if let Some(c) = load_cached::<CachedPlaylist>(&key) {
        if c.snapshot_id == p.snapshot_id && !p.snapshot_id.is_empty() {
            return Ok(PlaylistTracks::Tracks(c.tracks));
        }
    }
    match api.all_pages(&format!("playlists/{}/items", p.id)).await {
        Ok(items) => {
            let tracks: Vec<Track> = items.iter().filter_map(|i| parse_track(&i["item"]).or_else(|| parse_track(&i["track"]))).collect();
            store_cached(&key, &CachedPlaylist { snapshot_id: p.snapshot_id.clone(), tracks: tracks.clone() });
            Ok(PlaylistTracks::Tracks(tracks))
        }
        Err(e) if status_of(&e) == Some(403) => Ok(PlaylistTracks::Restricted),
        Err(e) => Err(e),
    }
}

pub async fn fetch_album_tracks(api: &WebApi, a: &Album) -> Result<Vec<Track>> {
    let key = format!("album-{}.json", a.id);
    if let Some(t) = load_cached::<Vec<Track>>(&key) {
        return Ok(t); // albums don't change
    }
    let items = api.all_pages(&format!("albums/{}/tracks", a.id)).await?;
    let tracks: Vec<Track> = items
        .iter()
        .filter_map(|t| {
            let mut tr = parse_track(t)?;
            tr.album = a.name.clone();
            Some(tr)
        })
        .collect();
    store_cached(&key, &tracks);
    Ok(tracks)
}

pub async fn fetch_artist_albums(api: &WebApi, a: &Artist) -> Result<Vec<Album>> {
    // New apps may fetch at most 10 per page here.
    let items = api.all_pages_by(&format!("artists/{}/albums?include_groups=album,single", a.id), 10).await?;
    let mut v: Vec<Album> = items.iter().filter_map(parse_album).collect();
    v.sort_by(|x, y| y.year.cmp(&x.year));
    v.dedup_by(|x, y| x.name == y.name);
    Ok(v)
}

pub async fn fetch_episodes(api: &WebApi, sh: &Show) -> Result<Vec<Episode>> {
    let items = api.all_pages(&format!("shows/{}/episodes", sh.id)).await?;
    Ok(items.iter().filter_map(parse_episode).collect())
}

/// Start `context_uri` on Soloist at `offset_uri` (a track/episode inside
/// it), through the Web API. Soloist's device id is the same as its
/// `.device_id` file.
pub async fn play_context(api: &WebApi, device_id: &str, context_uri: &str, offset_uri: Option<&str>, position_ms: Option<u64>) -> Result<()> {
    let mut body = json!({ "context_uri": context_uri });
    if let Some(o) = offset_uri {
        body["offset"] = json!({ "uri": o });
    }
    if let Some(ms) = position_ms {
        body["position_ms"] = json!(ms);
    }
    api.put(&format!("me/player/play?device_id={device_id}"), Some(&body)).await?;
    Ok(())
}

pub fn soloist_device_id() -> Option<String> {
    let p = crate::config::soloist_data_dir().ok()?.join(".device_id");
    Some(std::fs::read_to_string(p).ok()?.trim().to_owned()).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_playlist_with_new_items_field() {
        let p = json!({"id":"x","uri":"spotify:playlist:x","name":"Mix","owner":{"id":"me","display_name":"Rain"},
                       "items":{"total":198},"snapshot_id":"s1","collaborative":false});
        let pl = parse_playlist(&p, "me").unwrap();
        assert_eq!(pl.total, 198);
        assert!(pl.listable);
        assert!(!parse_playlist(&p, "someone").unwrap().listable);
    }

    #[test]
    fn parses_track_and_episode() {
        let t = json!({"uri":"spotify:track:1","type":"track","name":"Song","duration_ms":1000,
            "artists":[{"name":"A"},{"name":"B"}],"album":{"name":"Al","images":[{"url":"u","width":640}]}});
        let tr = parse_track(&t).unwrap();
        assert_eq!(tr.artists_joined(), "A, B");
        assert_eq!(tr.cover("large"), Some("u"));
        assert!(parse_track(&json!({"uri":"spotify:local:x","name":"l"})).is_none());
        let e = json!({"uri":"spotify:episode:1","name":"Ep","duration_ms":5,"release_date":"2026-01-01",
            "resume_point":{"resume_position_ms":3,"fully_played":false}});
        assert_eq!(parse_episode(&e).unwrap().resume_ms, 3);
    }
}

// ------------------------------------------------------------------ search

#[derive(Clone, Debug, Default)]
pub struct SearchResults {
    pub tracks: Vec<Track>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub playlists: Vec<Playlist>,
    pub shows: Vec<Show>,
}

impl SearchResults {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.artists.is_empty() && self.albums.is_empty() && self.playlists.is_empty() && self.shows.is_empty()
    }
}

/// Search all of Spotify (new apps get at most 10 per type).
pub async fn search(api: &WebApi, query: &str, me: &str) -> Result<SearchResults> {
    let mut u = url::Url::parse("https://api.spotify.com/v1/search")?;
    u.query_pairs_mut()
        .append_pair("q", query)
        .append_pair("type", "track,artist,album,playlist,show")
        .append_pair("limit", "10");
    let v = api.get(u.as_str()).await?;
    let items = |k: &str| v[k]["items"].as_array().cloned().unwrap_or_default();
    Ok(SearchResults {
        tracks: items("tracks").iter().filter_map(parse_track).collect(),
        artists: items("artists").iter().filter_map(parse_artist).collect(),
        albums: items("albums").iter().filter_map(parse_album).collect(),
        playlists: items("playlists").iter().filter_map(|p| parse_playlist(p, me)).collect(),
        shows: items("shows").iter().filter_map(parse_show).collect(),
    })
}
