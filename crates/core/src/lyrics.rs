//! Lyrics from LRCLIB (lrclib.net): free, open, no API key.
//! Only the track title, artist, album and length are sent.

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lyrics {
    /// (start ms, line), sorted. Empty if only plain lyrics exist.
    pub synced: Vec<(u64, String)>,
    pub plain: Vec<String>,
    pub instrumental: bool,
}

impl Lyrics {
    /// Index of the synced line playing at `ms`.
    pub fn line_at(&self, ms: u64) -> Option<usize> {
        let i = self.synced.partition_point(|(t, _)| *t <= ms);
        i.checked_sub(1)
    }
}

const UA: &str = concat!("soloplay/", env!("CARGO_PKG_VERSION"), " (terminal music player)");

/// Look up lyrics. `Ok(None)` = LRCLIB has none for this track.
pub async fn fetch(title: &str, artists: &[String], album: &str, duration_ms: u64) -> Result<Option<Lyrics>> {
    let key: String = format!("{}-{}-{}", artists.first().map(String::as_str).unwrap_or(""), title, duration_ms / 1000)
        .chars()
        .map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
        .collect();
    let cache = crate::config::cache_dir()?.join("lyrics").join(format!("{key}.json"));
    if let Ok(b) = tokio::fs::read(&cache).await {
        if let Ok(v) = serde_json::from_slice::<Option<Lyrics>>(&b) {
            return Ok(v);
        }
    }
    let http = reqwest::Client::builder().user_agent(UA).timeout(std::time::Duration::from_secs(10)).build()?;
    let mut u = url::Url::parse("https://lrclib.net/api/get")?;
    u.query_pairs_mut()
        .append_pair("track_name", title)
        .append_pair("artist_name", artists.first().map(String::as_str).unwrap_or(""))
        .append_pair("album_name", album)
        .append_pair("duration", &(duration_ms / 1000).to_string());
    let resp = http.get(u).send().await?;
    let found = if resp.status() == reqwest::StatusCode::NOT_FOUND {
        // Fall back to a looser search (album/duration mismatches are common).
        let mut s = url::Url::parse("https://lrclib.net/api/search")?;
        s.query_pairs_mut()
            .append_pair("track_name", title)
            .append_pair("artist_name", artists.first().map(String::as_str).unwrap_or(""));
        let list: Vec<serde_json::Value> = http.get(s).send().await?.error_for_status()?.json().await?;
        list.into_iter()
            .filter(|v| v["duration"].as_f64().is_none_or(|d| (d - duration_ms as f64 / 1000.0).abs() < 8.0))
            .max_by_key(|v| v["syncedLyrics"].is_string())
    } else {
        Some(resp.error_for_status()?.json::<serde_json::Value>().await?)
    };
    let lyrics = found.map(|v| Lyrics {
        synced: v["syncedLyrics"].as_str().map(parse_lrc).unwrap_or_default(),
        plain: v["plainLyrics"].as_str().map(|s| s.lines().map(str::to_owned).collect()).unwrap_or_default(),
        instrumental: v["instrumental"].as_bool().unwrap_or(false),
    });
    if let Some(dir) = cache.parent() {
        let _ = tokio::fs::create_dir_all(dir).await;
    }
    let _ = tokio::fs::write(&cache, serde_json::to_vec(&lyrics)?).await;
    Ok(lyrics)
}

/// Parse LRC lines like `[01:02.34] text` (multiple stamps per line allowed).
pub fn parse_lrc(s: &str) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    for line in s.lines() {
        let mut rest = line.trim();
        let mut stamps = Vec::new();
        while let Some(r) = rest.strip_prefix('[') {
            let Some(end) = r.find(']') else { break };
            let tag = &r[..end];
            rest = &r[end + 1..];
            let Some((m, sec)) = tag.split_once(':') else { continue };
            let (Ok(m), Ok(sec)) = (m.parse::<u64>(), sec.parse::<f64>()) else { continue };
            stamps.push(m * 60_000 + (sec * 1000.0).round() as u64);
        }
        for t in stamps {
            out.push((t, rest.trim().to_owned()));
        }
    }
    out.sort_by_key(|(t, _)| *t);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_and_finds_lines() {
        let l = Lyrics {
            synced: parse_lrc("[00:29.05] Everybody wanna ride\n[00:32.69] Makin' money\n[ar:Lil Peep]\n[01:00.00][02:00.00] chorus"),
            ..Default::default()
        };
        assert_eq!(l.synced.len(), 4);
        assert_eq!(l.synced[0], (29_050, "Everybody wanna ride".into()));
        assert_eq!(l.line_at(1_000), None);
        assert_eq!(l.line_at(30_000), Some(0));
        assert_eq!(l.line_at(33_000), Some(1));
        assert_eq!(l.line_at(130_000), Some(3));
    }
}
