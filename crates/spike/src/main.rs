//! Milestone 0 spike: prove the two foundations of soloplay.
//!
//!   spike ws   [--data-dir DIR] [--play URI] [--secs N]
//!       Connect to a running Soloist's WebSocket API, print every event,
//!       optionally play a URI.
//!
//!   spike auth --client-id ID [--redirect URI]
//!       Spotify Web API login via PKCE with a loopback callback server,
//!       then read the profile and Liked Songs count. Tokens are never printed
//!       or saved.

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    };
    match args.first().map(String::as_str) {
        Some("ws") => {
            let dir = flag("--data-dir")
                .map(Into::into)
                .unwrap_or_else(|| dirs::data_dir().unwrap().join("soloist"));
            let secs = flag("--secs").map(|s| s.parse()).transpose()?.unwrap_or(8);
            ws(&dir, flag("--play"), secs).await
        }
        Some("auth") => {
            let id = flag("--client-id").context("--client-id is required")?;
            let redirect =
                flag("--redirect").unwrap_or_else(|| "http://127.0.0.1/callback".into());
            auth(&id, &redirect).await
        }
        _ => bail!("usage: spike ws [--data-dir DIR] [--play URI] [--secs N] | spike auth --client-id ID [--redirect URI]"),
    }
}

// ---------------------------------------------------------------- Soloist WS

async fn ws(dir: &std::path::Path, play: Option<String>, secs: u64) -> Result<()> {
    let addr = std::fs::read_to_string(dir.join("ws.addr"))
        .with_context(|| format!("no ws.addr in {} — is Soloist running with --ws?", dir.display()))?;
    let port = std::fs::read_to_string(dir.join("ws.port"))?;
    let url = format!("ws://{}:{}", addr.trim(), port.trim());

    let t0 = Instant::now();
    let (mut sock, _) = tokio_tungstenite::connect_async(&url).await?;
    println!("[{:>5}ms] connected to {url}", t0.elapsed().as_millis());

    let cmd = |c: Value| Message::text(c.to_string());
    sock.send(cmd(json!({"type":"command","command":"get_queue","limit":3}))).await?;
    if let Some(uri) = &play {
        sock.send(cmd(json!({"type":"command","command":"play","uri":uri}))).await?;
        println!("[{:>5}ms] -> play {uri}", t0.elapsed().as_millis());
    }

    let deadline = tokio::time::sleep(Duration::from_secs(secs));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            msg = sock.next() => {
                let Some(msg) = msg else { println!("socket closed"); break };
                let Message::Text(txt) = msg? else { continue };
                let v: Value = serde_json::from_str(&txt)?;
                println!("[{:>5}ms] {}", t0.elapsed().as_millis(), summarize(&v));
            }
        }
    }
    Ok(())
}

/// One readable line per event; full JSON only for unknown types.
fn summarize(v: &Value) -> String {
    let ty = v["type"].as_str().unwrap_or("?");
    let name = |e: &Value| {
        format!(
            "{} — {}",
            e["decorations"]["identity"]["name"].as_str().unwrap_or("?"),
            e["decorations"]["creators"]
                .as_array()
                .map(|c| c.iter().filter_map(|a| a["entity"]["decorations"]["identity"]["name"].as_str()).collect::<Vec<_>>().join(", "))
                .unwrap_or_default()
        )
    };
    match ty {
        "playback_state" => format!(
            "playback_state status={} vol={} pos={}ms item=\"{}\"",
            v["status"], v["volume"], v["position"]["position_ms"], name(&v["item"])
        ),
        "track_changed" => format!("track_changed \"{}\"", name(&v["item"])),
        "queue_changed" | "queue" => {
            let up = v["upcoming"].as_array().map(|a| a.len()).unwrap_or(0);
            format!("{ty} upcoming={up} first=\"{}\"", name(&v["upcoming"][0]["item"]))
        }
        _ => format!("{ty} {}", truncate(&v.to_string(), 220)),
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.len() <= n { s.into() } else { format!("{}…", &s[..s.floor_char_boundary(n)]) }
}

// ---------------------------------------------------------------- PKCE auth

async fn auth(client_id: &str, redirect: &str) -> Result<()> {
    let mut redirect = url::Url::parse(redirect)?;
    if redirect.host_str() != Some("127.0.0.1") {
        bail!("redirect must be a 127.0.0.1 loopback URI");
    }
    // Registered without a port => Spotify lets us pick one at runtime.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", redirect.port().unwrap_or(0))).await?;
    let port = listener.local_addr()?.port();
    redirect.set_port(Some(port)).map_err(|_| anyhow!("bad redirect"))?;

    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let verifier = b64.encode(random_bytes::<64>()?);
    let challenge = b64.encode(Sha256::digest(verifier.as_bytes()));
    let state = b64.encode(random_bytes::<16>()?);

    let mut authorize = url::Url::parse("https://accounts.spotify.com/authorize")?;
    authorize.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect.as_str())
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &challenge)
        .append_pair("state", &state)
        .append_pair("scope", "user-library-read playlist-read-private playlist-read-collaborative user-read-playback-state user-modify-playback-state user-read-private");

    println!("redirect_uri = {redirect}");
    println!("opening browser… (if nothing opens, visit:)\n{authorize}\n");
    let _ = open::that_detached(authorize.as_str());

    // Wait for the single callback request.
    let (code, waited) = loop {
        let t = Instant::now();
        let (mut conn, _) = listener.accept().await?;
        let mut buf = vec![0u8; 8192];
        let n = conn.read(&mut buf).await?;
        let req = String::from_utf8_lossy(&buf[..n]);
        let Some(path) = req.split_whitespace().nth(1) else { continue };
        let cb = url::Url::parse(&format!("http://127.0.0.1{path}"))?;
        if cb.path() != redirect.path() {
            let _ = conn.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").await;
            continue;
        }
        let q: std::collections::HashMap<_, _> = cb.query_pairs().into_owned().collect();
        let ok = q.get("state") == Some(&state) && q.contains_key("code");
        let body = if ok {
            "<!doctype html><meta charset=utf-8><title>soloplay</title><body style='font:20px system-ui;background:#111;color:#eee;display:grid;place-items:center;height:90vh'><div>Done &#10003; &mdash; you can close this tab and go back to the terminal.</div><script>setTimeout(()=>window.close(),1500)</script>"
        } else {
            "<!doctype html><meta charset=utf-8><body style='font:20px system-ui'>Login failed. Check the terminal."
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = conn.write_all(resp.as_bytes()).await;
        if let Some(err) = q.get("error") {
            bail!("Spotify returned error: {err}");
        }
        if !ok {
            // Stale tab from an earlier login, or a browser prefetch: ignore and keep waiting.
            let keys: Vec<_> = q.keys().map(String::as_str).collect();
            let state_ok = q.get("state") == Some(&state);
            println!("  (ignored callback: params={keys:?}, state_matches={state_ok})");
            continue;
        }
        break (q["code"].clone(), t.elapsed());
    };
    let _ = waited;
    println!("✓ got authorization code from browser");

    let http = reqwest::Client::new();
    let t = Instant::now();
    let tok: Value = http
        .post("https://accounts.spotify.com/api/token")
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("client_id", client_id),
            ("code_verifier", verifier.as_str()),
        ])
        .send().await?
        .json().await?;
    let access = tok["access_token"].as_str()
        .ok_or_else(|| anyhow!("token exchange failed: {tok}"))?;
    println!(
        "✓ token exchange in {}ms (refresh_token: {}, expires_in: {}s, scopes: {})",
        t.elapsed().as_millis(),
        if tok["refresh_token"].is_string() { "yes" } else { "no" },
        tok["expires_in"],
        tok["scope"].as_str().unwrap_or("")
    );

    for (label, url) in [
        ("profile", "https://api.spotify.com/v1/me"),
        ("liked songs", "https://api.spotify.com/v1/me/tracks?limit=1"),
        ("playlists", "https://api.spotify.com/v1/me/playlists?limit=1"),
        ("saved shows", "https://api.spotify.com/v1/me/shows?limit=1"),
        ("devices", "https://api.spotify.com/v1/me/player/devices"),
    ] {
        let t = Instant::now();
        let r = http.get(url).bearer_auth(access).send().await?;
        let status = r.status();
        let v: Value = r.json().await.unwrap_or(Value::Null);
        let detail = match label {
            "profile" => format!("{} ({})", v["display_name"], v["id"]),
            "devices" => v["devices"].as_array().map(|d| {
                d.iter().map(|x| format!("{}[{}]", x["name"].as_str().unwrap_or("?"), x["type"].as_str().unwrap_or("?"))).collect::<Vec<_>>().join(", ")
            }).unwrap_or_default(),
            _ => format!("total={}", v["total"]),
        };
        println!("  {label:<12} {status} {:>4}ms  {detail}", t.elapsed().as_millis());
    }
    Ok(())
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

use std::io::Read as _;
