//! Start, attach to, and stop the Soloist daemon.
//!
//! soloplay owns Soloist: it is started with the app and stopped on quit.
//! If a Soloist is already running with the WebSocket API on (e.g. the old
//! systemd service), we attach to it instead and leave it running on quit.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::{Child, Command};

/// Soloist exits with this code when its build has expired.
pub const EXIT_EXPIRED: i32 = 10;

#[derive(Clone, Debug)]
pub struct DaemonConfig {
    pub bin: PathBuf,
    pub data_dir: PathBuf,
    pub device_name: String,
    pub cache_mb: u32,
    pub log_file: PathBuf,
}

impl DaemonConfig {
    /// Build from the user config. Fails if Soloist isn't installed.
    pub fn from_config(cfg: &crate::Config) -> Result<Self> {
        let bin = find_soloist().context(
            "Soloist is not installed. Run `soloplay setup` to download it from Spotify.",
        )?;
        let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
        let host = host.trim();
        let default_name = if host.is_empty() { "soloplay".into() } else { format!("soloplay-{host}") };
        Ok(Self {
            bin,
            data_dir: crate::config::soloist_data_dir()?,
            device_name: cfg.device_name.clone().unwrap_or(default_name),
            cache_mb: 300,
            log_file: crate::config::cache_dir()?.join("soloist.log"),
        })
    }
}

/// The Soloist binary: on PATH, or where soloplay installs it.
pub fn find_soloist() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|d| d.join("soloist"))
        .chain(crate::config::default_soloist_bin().ok())
        .find(|p| p.is_file())
}

pub enum Daemon {
    /// We started it; we stop it.
    Owned(Child),
    /// Someone else started it; we leave it alone.
    Attached { pid: i32 },
}

impl Daemon {
    pub fn is_owned(&self) -> bool {
        matches!(self, Daemon::Owned(_))
    }

    /// Wait until the process exits; returns its exit code (None = signal).
    /// For attached daemons this polls the pid.
    pub async fn exited(&mut self) -> Option<i32> {
        match self {
            Daemon::Owned(child) => child.wait().await.ok().and_then(|s| s.code()),
            Daemon::Attached { pid } => {
                while pid_alive(*pid) {
                    tokio::time::sleep(Duration::from_millis(1000)).await;
                }
                None
            }
        }
    }

    /// Stop an owned daemon: SIGTERM, then SIGKILL after 3 s. Attached: no-op.
    pub async fn stop(&mut self) {
        if let Daemon::Owned(child) = self {
            if let Some(pid) = child.id() {
                unsafe { libc::kill(pid as i32, libc::SIGTERM) };
                if tokio::time::timeout(Duration::from_secs(3), child.wait()).await.is_ok() {
                    return;
                }
            }
            let _ = child.kill().await;
        }
    }
}

/// WebSocket URL from the files Soloist writes into its data dir.
pub fn ws_url(data_dir: &Path) -> Option<String> {
    let addr = std::fs::read_to_string(data_dir.join("ws.addr")).ok()?;
    let port = std::fs::read_to_string(data_dir.join("ws.port")).ok()?;
    let (addr, port) = (addr.trim(), port.trim());
    (!addr.is_empty() && !port.is_empty()).then(|| format!("ws://{addr}:{port}"))
}

fn running_pid(data_dir: &Path) -> Option<i32> {
    let pid: i32 = std::fs::read_to_string(data_dir.join("soloist.pid")).ok()?.trim().parse().ok()?;
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    (comm.trim() == "soloist" && pid_alive(pid)).then_some(pid)
}

fn pid_alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Attach to a running Soloist, or start one. Returns once the WS port is up.
pub async fn ensure(cfg: &DaemonConfig) -> Result<(Daemon, String)> {
    if let Some(pid) = running_pid(&cfg.data_dir) {
        match ws_url(&cfg.data_dir) {
            Some(url) => return Ok((Daemon::Attached { pid }, url)),
            None => bail!(
                "Soloist (pid {pid}) is already running without the WebSocket API. \
                 Stop it (e.g. `systemctl --user stop soloist`) and start soloplay again."
            ),
        }
    }

    // Stale files from a crash would make us connect to a dead port.
    for f in ["ws.port", "ws.addr"] {
        let _ = std::fs::remove_file(cfg.data_dir.join(f));
    }
    if let Some(dir) = cfg.log_file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(&cfg.log_file)?;

    let mut cmd = Command::new(&cfg.bin);
    cmd.arg("--device-name").arg(&cfg.device_name)
        .arg("--ws").arg("127.0.0.1:0")
        .arg("--cache-size").arg(cfg.cache_mb.to_string())
        .arg("--data-dir").arg(&cfg.data_dir)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true);
    // If soloplay dies without cleaning up (SIGKILL, terminal closed), the
    // kernel sends Soloist SIGTERM so audio never keeps playing orphaned.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let mut child = cmd.spawn().with_context(|| format!("failed to start {}", cfg.bin.display()))?;

    // Wait for the WS port file (normally < 100 ms).
    for _ in 0..200 {
        if let Some(status) = child.try_wait()? {
            if status.code() == Some(EXIT_EXPIRED) {
                bail!(Expired);
            }
            bail!(
                "Soloist exited during startup ({status}). See {}",
                cfg.log_file.display()
            );
        }
        if let Some(url) = ws_url(&cfg.data_dir) {
            return Ok((Daemon::Owned(child), url));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = child.kill().await;
    bail!("Soloist did not open its WebSocket within 10 s. See {}", cfg.log_file.display())
}

/// Marker error: the Soloist build has expired.
#[derive(Debug)]
pub struct Expired;
impl std::fmt::Display for Expired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Soloist build has expired; update it")
    }
}
impl std::error::Error for Expired {}
