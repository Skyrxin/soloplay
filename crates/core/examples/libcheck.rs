use soloplay_core::{Config, library::*, webapi::WebApi};
use std::time::Instant;
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::load()?;
    let t = Instant::now();
    let api = WebApi::connect(cfg.client_id.as_deref().unwrap()).await?;
    let me = user_id(&api).await?;
    println!("connect+me {:>5}ms", t.elapsed().as_millis());
    let t = Instant::now();
    let (liked, pls, albums, artists, shows) = tokio::try_join!(
        fetch_liked(&api, &[]), fetch_playlists(&api, &me), fetch_albums(&api), fetch_artists(&api), fetch_shows(&api))?;
    println!("all sections in parallel {:>5}ms: liked={} playlists={} (listable {}) albums={} artists={} shows={}",
        t.elapsed().as_millis(), liked.len(), pls.len(), pls.iter().filter(|p| p.listable).count(), albums.len(), artists.len(), shows.len());
    let t = Instant::now(); let again = fetch_liked(&api, &liked).await?; println!("liked revalidate (unchanged) {:>5}ms n={}", t.elapsed().as_millis(), again.len());
    if let Some(p) = pls.iter().find(|p| p.listable) { let t=Instant::now(); let r=fetch_playlist(&api,p).await?; println!("owned playlist '{}' {:>5}ms -> {}", p.name, t.elapsed().as_millis(), match r {PlaylistTracks::Tracks(v)=>format!("{} tracks",v.len()),_=>"restricted".into()}); }
    if let Some(p) = pls.iter().find(|p| !p.listable) { let t=Instant::now(); let r=fetch_playlist(&api,p).await?; println!("followed playlist '{}' {:>5}ms -> {:?}", p.name, t.elapsed().as_millis(), matches!(r, PlaylistTracks::Restricted)); }
    if let Some(a) = albums.first() { let t=Instant::now(); let v=fetch_album_tracks(&api,a).await?; println!("album '{}' {:>5}ms -> {} tracks", a.name, t.elapsed().as_millis(), v.len()); }
    if let Some(a) = artists.first() { let t=Instant::now(); let v=fetch_artist_albums(&api,a).await?; println!("artist '{}' {:>5}ms -> {} releases", a.name, t.elapsed().as_millis(), v.len()); }
    if let Some(s) = shows.first() { let t=Instant::now(); let v=fetch_episodes(&api,s).await?; println!("show '{}' {:>5}ms -> {} episodes", s.name, t.elapsed().as_millis(), v.len()); }
    println!("soloist device id: {:?}", soloist_device_id().map(|d| d[..8].to_owned()));
    let lib = Library { user_id: me, liked, playlists: pls, albums, artists, shows };
    let t = Instant::now(); store_cached("library.json", &lib); println!("cache write {:>5}ms", t.elapsed().as_millis());
    let t = Instant::now(); let l = load_library(); println!("cache read {:>5}µs ({} liked)", t.elapsed().as_micros(), l.liked.len());
    Ok(())
}
