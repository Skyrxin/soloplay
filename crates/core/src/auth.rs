//! Spotify Web API login: Authorization Code + PKCE with a loopback callback.
//! No client secret is ever used or stored.

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read as _;
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const SCOPES: &str = "user-read-private user-library-read user-library-modify \
    playlist-read-private playlist-read-collaborative user-follow-read \
    user-read-playback-state user-modify-playback-state user-read-currently-playing \
    user-read-recently-played user-top-read user-read-playback-position";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    /// Epoch seconds.
    pub expires_at: i64,
    pub scope: String,
    pub client_id: String,
}

impl Tokens {
    pub fn expired(&self) -> bool {
        crate::model::now_ms() / 1000 >= self.expires_at - 60
    }
}

fn token_path() -> Result<PathBuf> {
    Ok(crate::config::config_dir()?.join("token.json"))
}

/// Saved tokens, only if they belong to `client_id`.
pub fn load(client_id: &str) -> Option<Tokens> {
    let t: Tokens = serde_json::from_slice(&std::fs::read(token_path().ok()?).ok()?).ok()?;
    (t.client_id == client_id).then_some(t)
}

/// Save with mode 0600 (owner read/write only).
pub fn save(t: &Tokens) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let p = token_path()?;
    std::fs::create_dir_all(p.parent().unwrap())?;
    let tmp = p.with_extension("json.tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    std::io::Write::write_all(&mut f, &serde_json::to_vec_pretty(t)?)?;
    std::fs::rename(tmp, p)?;
    Ok(())
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: i64,
    #[serde(default)]
    scope: String,
}

/// Run the browser login. `open_url` is called with the authorize URL
/// (the caller opens the browser). Resolves when the browser comes back.
/// Ignores stale callbacks from old tabs (wrong `state`).
pub async fn login(client_id: &str, redirect_uri: &str, open_url: impl FnOnce(&str)) -> Result<Tokens> {
    let redirect = url::Url::parse(redirect_uri).context("invalid redirect URI")?;
    if redirect.host_str() != Some("127.0.0.1") {
        bail!("the redirect URI must start with http://127.0.0.1");
    }
    let port = redirect.port().unwrap_or(80);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .with_context(|| format!("port {port} is in use (another login window open?)"))?;

    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let verifier = b64.encode(random_bytes::<64>()?);
    let challenge = b64.encode(Sha256::digest(verifier.as_bytes()));
    let state = b64.encode(random_bytes::<16>()?);

    let mut auth = url::Url::parse("https://accounts.spotify.com/authorize")?;
    auth.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect.as_str())
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &challenge)
        .append_pair("state", &state)
        .append_pair("scope", SCOPES);
    open_url(auth.as_str());

    let code = loop {
        let (mut conn, _) = listener.accept().await?;
        let mut buf = vec![0u8; 8192];
        let n = conn.read(&mut buf).await.unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]);
        let Some(path) = req.split_whitespace().nth(1) else { continue };
        let Ok(cb) = url::Url::parse(&format!("http://127.0.0.1{path}")) else { continue };
        if cb.path() != redirect.path() {
            let _ = conn.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").await;
            continue;
        }
        let q: std::collections::HashMap<_, _> = cb.query_pairs().into_owned().collect();
        if q.get("state") != Some(&state) {
            let _ = respond(&mut conn, PAGE_STALE).await;
            continue;
        }
        if let Some(err) = q.get("error") {
            let _ = respond(&mut conn, PAGE_FAIL).await;
            bail!(if err == "access_denied" { "you clicked Cancel in the browser".to_owned() } else { format!("Spotify said: {err}") });
        }
        let Some(code) = q.get("code") else { continue };
        let _ = respond(&mut conn, PAGE_OK).await;
        break code.clone();
    };

    let r = token_request(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", redirect.as_str()),
        ("client_id", client_id),
        ("code_verifier", &verifier),
    ])
    .await?;
    let t = Tokens {
        refresh_token: r.refresh_token.ok_or_else(|| anyhow!("Spotify sent no refresh token"))?,
        access_token: r.access_token,
        expires_at: crate::model::now_ms() / 1000 + r.expires_in,
        scope: r.scope,
        client_id: client_id.to_owned(),
    };
    Ok(t)
}

pub async fn refresh(t: &Tokens) -> Result<Tokens> {
    let r = token_request(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &t.refresh_token),
        ("client_id", &t.client_id),
    ])
    .await?;
    Ok(Tokens {
        access_token: r.access_token,
        // Spotify may rotate the refresh token.
        refresh_token: r.refresh_token.unwrap_or_else(|| t.refresh_token.clone()),
        expires_at: crate::model::now_ms() / 1000 + r.expires_in,
        scope: if r.scope.is_empty() { t.scope.clone() } else { r.scope },
        client_id: t.client_id.clone(),
    })
}

/// Load saved tokens and refresh them if needed (saving the result).
pub async fn valid_tokens(client_id: &str) -> Result<Tokens> {
    let t = load(client_id).context("not logged in")?;
    if !t.expired() {
        return Ok(t);
    }
    let t = refresh(&t).await?;
    save(&t)?;
    Ok(t)
}

async fn token_request(form: &[(&str, &str)]) -> Result<TokenResponse> {
    let resp = reqwest::Client::new().post("https://accounts.spotify.com/api/token").form(form).send().await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        bail!("token request failed ({status}): {body}");
    }
    Ok(serde_json::from_str(&body)?)
}

/// The logged-in user's display name (also proves the token works).
pub async fn display_name(access_token: &str) -> Result<String> {
    let v: serde_json::Value = reqwest::Client::new()
        .get("https://api.spotify.com/v1/me")
        .bearer_auth(access_token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(v["display_name"].as_str().or(v["id"].as_str()).unwrap_or("you").to_owned())
}

async fn respond(conn: &mut tokio::net::TcpStream, body: &str) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    conn.write_all(resp.as_bytes()).await
}

const PAGE_OK: &str = concat!(
    "<!doctype html><meta charset=utf-8><title>soloplay</title>",
    "<style>body{font:18px system-ui,sans-serif;background:#14121c;color:#e8e6f0;display:grid;place-items:center;height:92vh;margin:0}div{text-align:center}b{color:#b48cff;font-size:28px}</style>",
    "<div><b>&#10003; You're in</b><p>Go back to your terminal. soloplay is already continuing.</p><p style=color:#888>You can close this tab.</p></div>",
    "<script>setTimeout(()=>window.close(),1200)</script>"
);
const PAGE_FAIL: &str = "<!doctype html><meta charset=utf-8><title>soloplay</title><div style='font:18px system-ui;padding:40px'>Login was cancelled. Go back to the terminal to try again.</div>";
const PAGE_STALE: &str = "<!doctype html><meta charset=utf-8><title>soloplay</title><div style='font:18px system-ui;padding:40px'>This tab is from an older login. Close it and use the newest one.</div>";

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

