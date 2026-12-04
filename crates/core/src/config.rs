//! ~/.config/soloplay/config.toml and other well-known paths.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const DEFAULT_REDIRECT_URI: &str = "http://127.0.0.1:8989/login";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Client ID of the user's own Spotify dashboard app (not a secret).
    pub client_id: Option<String>,
    /// Must match the app's Redirect URI exactly.
    pub redirect_uri: String,
    /// Spotify Connect name shown in Spotify apps.
    pub device_name: Option<String>,
    /// soloplay, catppuccin, dracula, gruvbox, nord, tokyo-night
    pub theme: String,
    /// Tint the accent color from the current album art.
    pub dynamic_accent: bool,
    /// Desktop notification when the track changes.
    pub notifications: bool,
    /// Show album art (needs a terminal with kitty/sixel/iTerm2 graphics for
    /// full quality; otherwise drawn with half-blocks).
    pub album_art: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            client_id: None,
            redirect_uri: DEFAULT_REDIRECT_URI.into(),
            device_name: None,
            theme: "soloplay".into(),
            dynamic_accent: true,
            notifications: true,
            album_art: true,
        }
    }
}

pub fn config_dir() -> Result<PathBuf> {
    Ok(dirs::config_dir().context("no config dir")?.join("soloplay"))
}

pub fn cache_dir() -> Result<PathBuf> {
    Ok(dirs::cache_dir().context("no cache dir")?.join("soloplay"))
}

/// Where soloplay installs Soloist when it isn't already on PATH.
pub fn default_soloist_bin() -> Result<PathBuf> {
    Ok(dirs::home_dir().context("no home dir")?.join(".local/bin/soloist"))
}

pub fn soloist_data_dir() -> Result<PathBuf> {
    Ok(dirs::data_dir().context("no data dir")?.join("soloist"))
}

impl Config {
    fn path() -> Result<PathBuf> {
        Ok(config_dir()?.join("config.toml"))
    }

    pub fn load() -> Result<Self> {
        match std::fs::read_to_string(Self::path()?) {
            Ok(s) => toml::from_str(&s).context("config.toml is invalid"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self) -> Result<()> {
        let p = Self::path()?;
        std::fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(tmp, p)?;
        Ok(())
    }
}

/// True if Soloist already has an API key saved in its data dir.
pub fn soloist_key_saved() -> bool {
    soloist_data_dir().is_ok_and(|d| d.join("credentials/api_key").is_file())
}

/// A Spotify client ID: exactly 32 lowercase hex chars.
pub fn looks_like_client_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Pull a client ID out of pasted text (the dashboard copy may include labels).
pub fn extract_client_id(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .find(|w| looks_like_client_id(w))
        .map(str::to_owned)
}

/// Heuristic for a Soloist API key on the clipboard: one token, no spaces,
/// plausible length and charset, and not a client ID or a URL.
pub fn looks_like_api_key(s: &str) -> bool {
    let s = s.trim();
    (16..=512).contains(&s.len())
        && !s.contains("://")
        && !looks_like_client_id(s)
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:+/=~".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_id_detection() {
        assert!(looks_like_client_id("0123456789abcdef0123456789abcdef"));
        assert!(!looks_like_client_id("0123456789abcdef0123456789abcde"));
        assert_eq!(
            extract_client_id("Client ID\n0123456789abcdef0123456789abcdef\n").as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(extract_client_id("hello world"), None);
    }

    #[test]
    fn api_key_heuristic() {
        assert!(looks_like_api_key("sk_live_Abc123def456GHI789jkl"));
        assert!(!looks_like_api_key("0123456789abcdef0123456789abcdef"));
        assert!(!looks_like_api_key("http://127.0.0.1:8989/login"));
        assert!(!looks_like_api_key("two words here and more words"));
        assert!(!looks_like_api_key("short"));
    }
}
