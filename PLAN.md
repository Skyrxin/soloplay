# soloplay — plan

A fast, good-looking terminal Spotify player for Linux. Audio is played by
**Spotify Soloist** (Spotify's official headless client), so it works on the
newer accounts where ncspot / spotify_player / librespot fail with
`audio key error 0 1`. Full keyboard **and** mouse control.

Status: planning. Nothing is built yet.

---

## 1. Goals

- **Snappy:** first frame in < 50 ms, using cached data. Every keypress is
  handled within one frame. Idle CPU close to 0%.
- **Light:** soloplay should use under 25 MB of RAM. Soloist itself measured 11.6 MB.
- **Easy first run:** a single guided setup screen, roughly 2 minutes, no
  config files to edit. After that it just starts.
- **Equal mouse and keyboard support:** everything clickable is also bound to
  a key, and the reverse.
- **Public release:** anyone with Spotify Premium can install and use it.

Non-goals for v1: free (non-Premium) accounts, Windows or macOS,
a GUI. The core library is kept separate so a GUI can be added later.

---

## 2. What Spotify allows (researched 2026-12-04)

These limits shape the whole design.

| Fact | Consequence |
|---|---|
| A Soloist API key is made only in the dashboard (`/dashboard/soloist`) and is **per user**. It must not be shared or embedded. | Each user generates their own key. We can't ship one. |
| Soloist binaries **must not be redistributed**. Builds **expire after 90 days** (exit code 10). | We don't bundle Soloist. We fetch it from Spotify's official URL on the user's machine with their consent, and auto-update it. |
| Soloist logs in **only through Spotify Connect** (pick the device in a Spotify app once). It never opens a browser. | The setup screen has a "pair" step that detects the login live over the WebSocket. |
| Soloist's WebSocket API covers **playback only**: state push, queue, volume, seek, play URI. It has **no** library, search or playlists, and no token. | Library, search and playlists come from the **Web API**, which needs a separate OAuth login. |
| Web API apps made by individuals stay in **development mode**: 5 users, owner must have Premium, one dev client ID per developer. Since May 2025, extended quota is only for organizations with over 250k MAU. | One shared client ID for the public is impossible. **Each user creates their own dashboard app.** The setup screen makes this one guided step. |
| Redirect URIs must match **exactly**. Loopback `http://127.0.0.1` may use a dynamic port if registered without one. `localhost` is not allowed. | We own both ends, so a mismatch can't happen: the setup screen gives the exact string with a copy button and we always send that same string. This fixes the problem you hit with spotify_player. |
| PKCE without a client secret is supported. | No secret is ever requested or stored. |
| New dev-mode apps (Feb 2026 rules): search returns at most **10 results per page**. **Playlist items only for playlists you own or collaborate on.** Browse, recommendations and top-tracks are gone. | Search pages fetch in parallel. Followed playlists made by others show their name and cover and can be **played** by URI through Soloist, but their track list can't be loaded. Shown as a short note, not an error. |

We don't borrow another project's client ID (ncspot's, as spotify_player
does). It breaks Spotify's terms, and that app's redirect settings can change
without notice, which is the error you hit.

---

## 3. Install and first-run setup

### 3.1 Install: soloplay and Soloist in one step

One command installs both:
```
curl -fsSL https://<our-site>/install.sh | sh     # or: AUR / .deb / cargo install
```
The installer:
1. Downloads the `soloplay` binary from our GitHub releases.
2. Downloads **Soloist directly from Spotify's official URL**
   (`soloist-builds.spotifycdn.com/soloist_release_<arch>.tar.gz`) on the
   user's machine. We never host or repackage it; Spotify's terms forbid
   redistribution, and fetching it straight from Spotify follows them.
3. Installs both to `~/.local/bin` (no `sudo`), then runs `soloplay setup`.

Packages (AUR, .deb) do the same: our package fetches Soloist from Spotify
during install, as AUR's `spotify-soloist-bin` already does. `soloplay` also
re-downloads Soloist on its own when it is missing or within 14 days of its
90-day expiry, so the user never has to think about it.

### 3.2 Setup screen: paste once, approve once, tap once

```
soloplay setup
 ┌ Setup ─────────────────────────────────────────────────────┐
 │ ✓ Soloist 2.0.0.5 installed (expires in 89 days)            │
 │                                                             │
 │ 1. Soloist key   [Open dashboard ↗]                         │
 │    Click "Generate", then "Copy". soloplay picks it up      │
 │    automatically.                     ⠋ waiting for copy…   │
 │ 2. Spotify app   [Open create-app ↗]                        │
 │    Redirect URI: http://127.0.0.1/callback   [Copy]         │
 │    Copy the Client ID.                ⠋ waiting for copy…   │
 │ 3. Approve       browser opens automatically → click Agree  │
 │ 4. Pair          open Spotify on your phone, pick "soloplay"│
 └─────────────────────────────────────────────────────────────┘
```

**Pasting is optional: soloplay watches the clipboard.**
- While step 1 or 2 is open, and only then, soloplay checks the clipboard
  every 250 ms using `arboard` (works on Wayland and X11).
- When something shaped like a Soloist key or a 32-character Client ID
  appears, it fills the field, checks it, and moves on. The user only clicks
  **Copy** in the dashboard.
- It stops watching as soon as the field is filled, and never stores or
  sends anything it isn't looking for. Paste with `Ctrl+V` still works.
- There is **no way to connect the key straight from the dashboard**: Spotify
  offers no API or link for that. Watching the clipboard is the closest
  legitimate option.

**The browser approval happens straight after the Client ID:**
- As soon as the Client ID is checked, soloplay starts a tiny local server on
  `127.0.0.1` and opens the Spotify approval page in the browser. The login
  uses PKCE, so there's no client secret.
- The user clicks **Agree**. Spotify redirects back to soloplay, which takes
  the login code.
- The browser tab shows **"Done ✓ — you can close this tab"**. The terminal
  moves on to the next step by itself, with no click or keypress needed.
- The redirect address can't mismatch, because the setup screen shows the
  exact address with a Copy button and soloplay always sends that same one.
  The port is chosen at runtime, which Spotify allows for `127.0.0.1`.

**Pairing (the one thing that needs another device):**
- Soloist only logs in through Spotify Connect.
- soloplay starts Soloist and shows "open Spotify on your phone or desktop and
  pick **soloplay**".
- The moment Soloist reports it is logged in, the screen finishes.
- This happens once per machine. Soloist remembers the session afterwards.
- *Spike:* check whether any official flow (for example `--pair` together
  with a Web API "transfer playback" call) can skip the phone tap. If one
  exists, use it.

**What gets stored, and where:**
- The refresh token goes in the system keyring (Secret Service), with a
  `0600` file fallback.
- The Soloist key is saved with `soloist setup-api-key`, which reads it from
  stdin so it never appears on the command line.
- The client ID goes in the config file (it isn't secret).

**After setup:** later launches go straight to the player.
`soloplay setup` reruns any step. `soloplay doctor` checks everything.

### 3.3 soloplay owns Soloist

- **On launch:** soloplay starts Soloist as a child process with
  `--ws 127.0.0.1:0` and its own data folder, reads `ws.port`, and connects.
- **On quit:** soloplay stops Soloist cleanly (SIGTERM, then SIGKILL after 3 s).
- **Crash handling:** if Soloist crashes, soloplay restarts it with backoff
  and shows a small toast. Exit code 10 (expired) triggers an automatic update.
- **Existing instances:** if Soloist is already running (for example the old
  systemd service), soloplay offers to take it over, or attaches to it read-only.
- **Device name:** `soloplay-<hostname>`, which can be changed in settings.

## 4. Architecture

Rust workspace, async on tokio, one binary.

```
soloplay/
├─ crates/
│  ├─ core/        # no UI: shared by TUI now, GUI later
│  │  ├─ soloist/  # spawn/supervise daemon, read ws.port, WS client, typed events
│  │  ├─ webapi/   # PKCE auth, token refresh, typed endpoints, rate-limit/backoff
│  │  ├─ cache/    # on-disk library cache (redb), ETag/snapshot_id revalidation
│  │  ├─ search/   # nucleo fuzzy index over cached tracks/playlists/albums
│  │  ├─ lyrics/   # LRCLIB client, synced-line parser
│  │  └─ state.rs  # single AppState + Action enum (Elm-style update)
│  └─ tui/         # ratatui + crossterm frontend, mouse hit-testing, themes
├─ assets/themes/  # TOML theme presets
└─ PLAN.md
```

**Data flow (event-driven, no polling loops):**
```
Soloist WS ──events──┐
Web API responses ───┼──► Action channel ──► update(AppState) ──► dirty? ──► render
crossterm key/mouse ─┤
timers (progress) ───┘
```

**What keeps it fast:**
- **Playback state is pushed by Soloist** (`track_changed`, `position_sync`,
  `queue_changed`), so there's no Web API polling. That's the main reason
  spotify_player feels laggy and gets 429 errors. Progress is calculated
  locally from `{position_ms, timestamp_ms, speed}`.
- **Redraw only when something changed.** At most 30 fps while the progress
  bar moves, and 0 fps when paused and idle.
- **Cached library loads instantly from disk.** It's then rechecked in the
  background: playlists by `snapshot_id`, liked songs by count and newest
  timestamp. Only what changed is downloaded.
- **Fuzzy search runs locally** with `nucleo` (the Helix editor's matcher),
  which handles 10k+ items in microseconds. Typing never waits on the network.
- **Images are decoded off the UI thread** and cached as scaled images. Uses
  the kitty or sixel image protocols, with half-block characters as a fallback.
- **Release build settings:** `lto = "fat"`, `codegen-units = 1`,
  `panic = "abort"`, rustls instead of OpenSSL.

**Crates:**
- **UI:** `ratatui`, `crossterm`
- **Async and networking:** `tokio`, `tokio-tungstenite`, `reqwest` (rustls)
- **Data:** `serde`, `redb`
- **Search:** `nucleo`
- **Images:** `ratatui-image`, `image`, plus a small k-means for picking the
  accent color
- **Desktop integration:** `mpris-server` (zbus), `notify-rust`
- **Credentials:** `keyring`, `oauth2` or a hand-written PKCE flow
- **Other:** `directories`, `tracing`

---

## 5. UI

```
┌ soloplay ───────────────────────────────────────── ⌕ search (/) ─┐
│ ♥ Liked      916 │ Liked Tracks                          ⌕ fzf   │
│ ≡ Playlists  102 │ ▶ WAKIN UP FLEX          GTAVI          2:58 │
│ ◉ Albums         │   …                                         │
│ ✦ Artists        │                                             │
│ ♪ Queue          ├─────────────────────────────── Lyrics (L) ──┤
│ 🎙 Podcasts       │
│ ✎ Lyrics         │   ♪ synced line highlighted                 │
├──────────────────┴─────────────────────────────────────────────┤
│ ▓▓▓▓  WAKIN UP FLEX — GTAVI          ⇄  ⏮  ⏸  ⏭  ↻    🔊 ▮▮▮▯ │
│ ▓▓▓▓  ━━━━━━━━━━━━━━━●────────────────  1:12 / 2:58  · my-pc  │
└────────────────────────────────────────────────────────────────┘
```

**Mouse:**
- Click to select, double-click to play.
- Scroll lists.
- Click or drag the progress bar to seek.
- Click buttons, scroll on the volume control.
- Drag the pane splitters.
- Right-click for a context menu: queue, like, go to album or artist, copy link.

**Keyboard:**
- Vim-style and arrow keys both work. All keys can be rebound.
- `?` shows a cheat sheet.
- `Ctrl-P` opens a command palette that lists every action with its shortcut.

**Themes:**
- Presets: Catppuccin, Dracula, Gruvbox, Nord, Tokyo Night, plus one original theme.
- **Dynamic accent:** the highlight color is taken from the current album
  cover, with a check that keeps the contrast readable.

**Layouts:** responsive. Below about 80 columns it collapses to a single
pane plus a mini player.

---

## 6. Milestones

| # | Milestone | Done when |
|---|---|---|
| 0 | **Spike** (½–1 day) | A Rust program connects to Soloist's WS, prints events, plays a URI. PKCE login works against a fresh dashboard app. We find out whether dashboard prefill works. |
| 1 | **Core playback** | Now-playing bar, play/pause/seek/volume/next by key and mouse, live from WS. Soloist supervised and auto-started. |
| 2 | **Setup screen** | A fresh machine goes from nothing to playing music through the setup screen alone. Credentials go in the keyring. Soloist downloads and updates itself. |
| 3 | **Library + cache** | Liked songs, playlists, albums, artists from Web API with instant warm start. Followed third-party playlists handled with the note. |
| 4 | **Search** | Local fuzzy filter everywhere, plus Spotify search (10-per-page fetched in parallel). |
| 5 | **Polish** | Album art + dynamic accent, themes, lyrics (LRCLIB), MPRIS media keys, notifications, command palette, context menu. |
| 6 | **Release** | Binary releases (x86_64, aarch64), AUR/deb, README with GIF, `soloplay doctor` command that checks everything. |

---

## 7. Risks

- **Spotify changes Soloist or the Web API rules again.** Soloist is new
  (Aug 2026). Mitigation: keep the Soloist and Web API code in their own
  modules, and add `soloplay doctor`.
- **The 90-day Soloist expiry.** Auto-update has to be reliable. Warn 14 days
  ahead, and never leave the user without audio unexpectedly.
- **Soloist's terms on custom UIs.** The docs describe the WS API as being
  "for your own local integrations", and soloplay runs locally for the user.
  The binary must not be redistributed, so we download it from Spotify on the
  user's machine. Check the full Developer Terms before the public release.
- **Restricted playlist tracks.** Followed playlists by other people can't
  list their tracks in dev-mode apps. This is a real limit compared with
  ncspot, so it gets clear messaging in the UI.
- **Clipboard watching on unusual setups** (headless, some tiling Wayland
  compositors without a data-control protocol). Fallback: manual paste.

---

## 8. Decisions

- **Soloist lifecycle:** owned by soloplay. It starts with the app and stops
  when you quit. (decided 2026-12-04)
- **Install:** one step. Soloist is fetched from Spotify's official URL during
  install.
- **Rust:** 1.100.1 installed through rustup.
- **Podcasts tab:** yes. Saved shows, episode lists, resume position,
  played/unplayed marks. Planned for milestone 5.

## 9. Open questions

1. GPL-3.0 (like ncspot) or MIT/Apache-2.0?
2. Lyrics source: LRCLIB (free, open, no key) is the suggestion. OK?

---

## 10. Spike results (2026-12-04)

**Soloist WebSocket:** works.
- Connects in about 1–3 ms.
- On connect it sends `auth_state`, then `playback_state` within 1 ms and
  `queue_changed` within 45 ms.
- Commands are JSON like `{"type":"command","command":"get_queue","limit":3}`.
- Entity shape:
  - Title: `decorations.identity.name`
  - Artists: `decorations.creators[].entity.decorations.identity.name`
  - Album: `decorations.parent.entity`
  - Cover art: `decorations.visual_identity.cover[] {url,size}`, with sizes
    small, default and large.
- Not yet tested: `play` from soloplay, because it would have interrupted the
  user's music.

**PKCE login** with the user's own dashboard app works.
- Registered redirect `http://127.0.0.1:8989/login`: the browser callback
  arrives and the token exchange takes 188 ms. A refresh token is issued.

| Endpoint | Result |
|---|---|
| `/me` | 200, 172 ms |
| `/me/tracks` (Liked Songs) | 200, 125 ms, total 944 |
| `/me/playlists` | 200, 299 ms, total 75 (spotify_player showed 102 using ncspot's app; check the difference) |
| `/me/shows` | 200, 157 ms, total 2 (podcasts tab works) |
| `/me/player/devices` | 200, 84 ms, lists the Soloist device (`<hostname>[Speaker]`): the Web API can see Soloist, so "transfer playback" to it is possible |

**Redirect without a port** (`http://127.0.0.1/callback` with the port picked
at runtime): Spotify answered "Not matching configuration" on the first try.
It's unclear whether that address was saved in the dashboard. Retest it. If
it doesn't work, the setup screen uses a single fixed address,
`http://127.0.0.1:<fixed port>/callback`, and checks the port is free before
starting.

**Stale callbacks:** a callback from an old browser tab can arrive first, so
the callback server must ignore requests whose `state` doesn't match, instead
of failing.

## 11. Milestone 1 — done (2026-12-04)

`soloplay` (crates/tui) and `soloplay-core` (crates/core) work against the
live Soloist.

**Starting and stopping Soloist** (`core::daemon`)
- If no Soloist is running, soloplay starts its own (`--ws 127.0.0.1:0`) and
  logs in with the saved session, so no phone tap is needed.
- On quit it sends SIGTERM, then SIGKILL after 3 s.
- If soloplay itself is killed, `PR_SET_PDEATHSIG` stops Soloist too.
  Tested with `kill -9`: no orphaned Soloist.
- If Soloist crashes, it's restarted with backoff. Tested: back within 0.4 s.
- Exit code 10 shows a clear "expired" screen.
- If a Soloist is already running with the WebSocket on, soloplay attaches to
  it and leaves it running on quit.
- The old systemd `soloist.service` was disabled because soloplay owns
  Soloist now. Turn it back on with `systemctl --user enable --now soloist`.

**Session** (`core::session`)
- One background task holds the Soloist process and its WebSocket.
- The UI sends commands in and receives typed events out.
- Commands sent while disconnected are dropped.

**Player UI**
- Panels: now playing, Up Next (Soloist's queue), player bar with clickable
  controls, progress bar and volume bar, a help popup and error toasts.
- Optimistic updates: the screen changes before Soloist confirms.
- Progress is calculated locally from the position snapshot, so there's no
  polling.
- Redraws only on events, plus 4 fps while playing.

**Measured**
- Debug build: 4.5 MB RSS, 0.1% CPU while playing.
- Release binary: see `target/release`.

**Next: milestone 2 (setup screen).** Install/update Soloist from Spotify's
URL, key capture, PKCE login, pairing. The fixed redirect
`http://127.0.0.1:8989/login` works, while the port-less redirect failed, so
the setup screen uses a fixed address.

## 12. Milestone 2 — done (2026-12-04)

The setup screen (`crates/tui/src/setup.rs`) runs automatically when
something is missing, or on `soloplay setup`. `soloplay update` forces a fresh
Soloist download.

1. **Install Soloist.** Downloads the official tarball from
   `soloist-builds.spotifycdn.com` with a progress bar, unpacks it in memory,
   and checks that `--version` runs before atomically replacing the binary.
   It updates automatically when fewer than 14 days are left; Soloist counts a
   build from today as having 89 days left.
2. **Soloist key.**
   - Opens `/dashboard/soloist` in the browser.
   - Watches the clipboard (arboard, through XWayland on GNOME) and accepts
     the first new key-shaped text. Paste also works.
   - Saves the key with `soloist setup-api-key` through stdin. The key is
     masked on screen and never stored by soloplay.
   - Soloist doesn't check keys until login, so a wrong key shows up at pairing.
3. **Your app.**
   - Opens `/dashboard/create` and shows the redirect URI with a Copy button.
   - Watches the clipboard for the Client ID, which can be mixed with label
     text from the dashboard.
   - Saves it to `~/.config/soloplay/config.toml`.
4. **Log in.**
   - PKCE flow using a fixed redirect, `http://127.0.0.1:8989/login`.
   - The browser tab says "You're in" and the terminal moves on by itself.
   - Ignores replies from old tabs, handles Cancel, and has a retry button.
   - After 6 s it shows a tip for the "Not matching configuration" error.
   - The token is saved to `~/.config/soloplay/token.json` with mode 0600.
     *Keyring storage is deferred.*
5. **Pair.** Handled by the player's "Connect your Spotify account" screen,
   which finishes as soon as Soloist reports it's logged in.

**Tested in a sandboxed HOME:** a real download from Spotify, saving the key
through Soloist, pasting the Client ID with labels, the authorize URL
parameters, an old-tab reply, Cancel, retry, and Esc freeing port 8989.

**Not tested end to end:** a real Agree click, because it needs a person in
the browser. The same PKCE code was already proven in the spike.

## 13. Milestone 3 — done (2026-12-04)

**Endpoints your app can use** (dev mode, Feb 2026 rules), checked against
the real account:

| Endpoint | Result |
|---|---|
| `/me/tracks` | 946 |
| `/me/playlists` | 75; the field is now `items.total` |
| `/me/albums` | 132 |
| `/me/following` | 46 |
| `/me/shows` | 2 |
| `/shows/{id}/episodes` | works, includes `resume_point` |
| `/albums/{id}/tracks` | works |
| `/artists/{id}/albums` | **maximum limit 10** |
| `/playlists/{id}/items` | owned or collaborative only; anything else returns **403**, and the old `/tracks` path returns 403 too |
| `PUT /me/player/play` | works with `device_id` = Soloist's `.device_id`, the same UUID |

**Library** (`core::library`, `core::webapi`)
- The cache in `~/.cache/soloplay/library/` is read in about 2 ms at startup,
  so the first frame is already full.
- Sync runs all five sections in parallel and updates each as it arrives.
- Liked Songs are rechecked with one request (count and newest song) instead
  of 19 pages.
- Playlist songs are cached by `snapshot_id`. Album tracks are cached forever.
- Pages after the first are fetched four at a time. Rate limits (429) are
  retried with backoff, and an expired token (401) is refreshed.
- Followed playlists: soloplay shows Play plus an explanation. Once one is
  playing, its songs are listed from Soloist's queue.

**UI**
- Sidebar with the five sections and counts. Content list with breadcrumbs, a
  clickable ‹ back, and a scrollbar.
- Track columns adapt to the width and are measured in screen columns, so
  Arabic text and emoji line up. The playing track is marked ▶.
- Enter or double-click plays in context: the track starts within its
  playlist or album through the Web API, and falls back to Soloist playing
  just that URI.
- Right-click goes back. The mouse wheel moves the selection.
- Keys: `1`–`5` sections, `Tab` focus, `u` toggles Up Next, `g`/`G`,
  PgUp/PgDn, `Ctrl-D`/`Ctrl-U`.

**Measured:** cached library on screen in under 250 ms from launch, about
4 MB RSS, cold sync 3 s, warm sync about 0.25 s.

## 14. Milestone 4 — done (2026-12-04)

**Search** (`/`, or click "⌕ Search" in the sidebar)
- Library matches appear instantly, ranked by `nucleo-matcher` (the
  fzf-style engine Helix uses): up to 8 liked songs, 3 artists, 4 playlists,
  4 albums and 2 podcasts.
- Spotify search runs 250 ms after you stop typing: one request for
  `type=track,artist,album,playlist,show` with `limit=10` (the dev-mode
  maximum), about 0.7 s. Out-of-date replies are discarded by sequence number.
- Playing a library match starts it within Liked Songs; a Spotify result
  plays on its own. Enter moves from the box to the results, Esc leaves the
  box, and Backspace on an empty box goes back.

**Filter** (`f` on any list)
- Fuzzy-filters and ranks the current list as you type, shown in a line at
  the bottom with the match count. Enter plays or opens, Esc clears.
- The filter is per view, so each list keeps its own.

**Measured:** about 4.6 MB RSS; filtering 946 songs feels instant.

## 15. Milestone 5 results (polish)

- **Media keys / MPRIS** (`desktop.rs`): own thread + local runtime (mpris-server is !Send). Play/pause/next/prev/seek/volume/shuffle/loop from GNOME media widget, playerctl, keyboard media keys. Metadata incl. art URL. Verified over D-Bus.
- **Notifications**: on track change, sent once the cover is cached so it carries the art; replaces the previous one (same id). Toggle in palette / `notifications` in config.
- **Album art** (`art.rs`): ratatui-image, protocol detected at startup (kitty/sixel/iTerm2, else half-blocks). 640 px cover cached in ~/.cache/soloplay/art, decoded off the UI thread, card above Up Next when the column is ≥ 24 rows.
- **Themes** (`theme.rs`): soloplay, catppuccin, dracula, gruvbox, nord, tokyo-night (`t`); accent + accent2 from the cover's dominant saturated hue (`T` toggles). Saved to config.
- **Lyrics** (`core/lyrics.rs`): LRCLIB get → search fallback (±8 s duration), cached as JSON incl. "none found". Synced view keeps the current line a third down; plain lyrics fallback; instrumental. Only title/artist/album/duration are sent.
- **Command palette** (Ctrl+P, fuzzy) and **right-click row menu** (play, add to queue, find artist/album, copy open.spotify.com link). Right-click on empty space still goes back.
- **Podcast resume**: episodes play from `resume_point` via `position_ms` (skipped if < 10 s in or < 30 s left). Not live-tested (would interrupt the user's listening).
- **Memory**: the earlier "4.6 MB" figure was wrong; real RSS was ~41 MB at M4. Now 2 tokio workers + `mallopt(M_ARENA_MAX, 2)`: ~27 MB at start, ~41 MB steady after browsing, no growth over repeated use. Binary 10 MB (image decoding + zbus).
