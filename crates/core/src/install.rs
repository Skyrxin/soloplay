//! Install and update Soloist straight from Spotify's official CDN.
//!
//! Spotify's terms forbid redistributing Soloist, so soloplay never ships
//! it: the user's own machine downloads it from Spotify.

use anyhow::{Context, Result, bail};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const DOWNLOADS_PAGE: &str =
    "https://developer.spotify.com/documentation/soloist/reference/downloads-and-updates";
/// Builds stop working 90 days after their build date; Soloist itself counts
/// a build from today as having 89 days left, so match that.
pub const LIFETIME_DAYS: i64 = 89;
/// Update automatically when fewer days than this remain.
pub const UPDATE_WHEN_DAYS_LEFT: i64 = 14;

pub fn download_url() -> Result<String> {
    // Only x86_64 is verified; the other names follow the documented pattern.
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "arm64",
        "arm" => "armv7",
        other => bail!("Soloist has no build for {other}"),
    };
    Ok(format!("https://soloist-builds.spotifycdn.com/soloist_release_{arch}.tar.gz"))
}

#[derive(Clone, Debug)]
pub struct Installed {
    pub path: PathBuf,
    pub version: String,
    /// Days since the Unix epoch of the build date.
    pub build_day: i64,
}

impl Installed {
    pub fn days_left(&self) -> i64 {
        LIFETIME_DAYS - (today() - self.build_day)
    }
    pub fn needs_update(&self) -> bool {
        self.days_left() < UPDATE_WHEN_DAYS_LEFT
    }
}

/// Inspect an installed Soloist via `--version`, e.g.
/// `soloist 2.0.0.5 build 1796407327 (20261204) (g9ed23c064a) (linux/x86_64)`.
pub fn inspect(bin: &Path) -> Option<Installed> {
    let out = std::process::Command::new(bin).arg("--version").output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    parse_version(&s).map(|(version, build_day)| Installed { path: bin.to_owned(), version, build_day })
}

fn parse_version(s: &str) -> Option<(String, i64)> {
    let version = s.split_whitespace().nth(1)?.to_owned();
    let date = s
        .split(['(', ')'])
        .find(|t| t.len() == 8 && t.bytes().all(|b| b.is_ascii_digit()))?;
    let (y, m, d) = (date[..4].parse().ok()?, date[4..6].parse().ok()?, date[6..].parse().ok()?);
    Some((version, days_from_civil(y, m, d)))
}

fn today() -> i64 {
    crate::model::now_ms() / 86_400_000
}

/// Howard Hinnant's days-from-civil algorithm (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Download the latest build and atomically install the `soloist` binary at
/// `dest`. `progress(done, total)` is called as bytes arrive.
pub async fn install(dest: &Path, mut progress: impl FnMut(u64, Option<u64>)) -> Result<Installed> {
    let url = download_url()?;
    let mut resp = reqwest::get(&url).await?.error_for_status().context("download failed")?;
    let total = resp.content_length();
    let mut buf = Vec::with_capacity(total.unwrap_or(16 << 20) as usize);
    while let Some(chunk) = resp.chunk().await? {
        buf.extend_from_slice(&chunk);
        progress(buf.len() as u64, total);
    }

    let dest = dest.to_owned();
    tokio::task::spawn_blocking(move || -> Result<Installed> {
        let dir = dest.parent().context("bad install path")?;
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(".soloist.download");
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(&buf[..]));
        let mut found = false;
        for entry in archive.entries()? {
            let mut entry = entry?;
            if entry.path()?.file_name().is_some_and(|n| n == "soloist") {
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes)?;
                std::fs::write(&tmp, bytes)?;
                found = true;
                break;
            }
        }
        if !found {
            bail!("the Soloist archive has no `soloist` binary");
        }
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        // Check it runs before replacing a working binary.
        let installed = inspect(&tmp).context("the downloaded Soloist does not run on this system")?;
        std::fs::rename(&tmp, &dest)?;
        Ok(Installed { path: dest, ..installed })
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_version_line() {
        let (v, day) = parse_version(
            "soloist 2.0.0.5 build 1796407327 (20261204) (g9ed23c064a) (linux/x86_64)\n",
        )
        .unwrap();
        assert_eq!(v, "2.0.0.5");
        assert_eq!(day, days_from_civil(2026, 12, 4));
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
    }
}
