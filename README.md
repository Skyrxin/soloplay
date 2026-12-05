# soloplay

[![CI](https://github.com/Skyrxin/soloplay/actions/workflows/ci.yml/badge.svg)](https://github.com/Skyrxin/soloplay/actions/workflows/ci.yml)

A fast terminal Spotify player you can drive with the mouse or the keyboard.
Playback is handled by **Spotify Soloist**, Spotify's official headless
player, so the audio comes straight from Spotify. There's no reverse-engineered
streaming, and nothing breaks when Spotify changes its protocol.

![soloplay in a full-screen terminal: library, Liked Songs, album art and Up Next](screenshots/soloplay_fullscreen.png)

<p align="center">
  <img src="screenshots/soloplay.png" alt="soloplay in a small terminal window, with the album cover in the player bar" width="640"><br>
  <sub>In a smaller window the cover moves into the player bar.</sub>
</p>

- **Your library:** Liked Songs, playlists, albums, artists and podcasts, cached
  so they open instantly.
- **Search:** fuzzy search over your library as you type, then Spotify-wide
  results a moment later. `f` filters any list.
- **Mouse everywhere:** click, double-click, right-click menus, a draggable
  progress bar and volume, and wheel scrolling.
- **Album art** in the terminal (kitty, sixel and iTerm2 graphics, or colored
  blocks elsewhere). By default the accent color follows the cover.
- **Synced lyrics** from [LRCLIB](https://lrclib.net).
- **Media keys** and the GNOME/KDE media widget (MPRIS), plus desktop
  notifications.
- **Six themes, a command palette (`Ctrl+P`) and Up Next.**
- **Small:** one 10 MB binary using about 30–40 MB of RAM.

## Requirements

- **Spotify Premium.** Soloist plays only for Premium accounts.
- Linux on x86_64 with glibc 2.28 or newer (Debian 10+, Ubuntu 20.04+, Fedora,
  Arch, …).
- A free Spotify developer account (the setup screen walks you through it).

## Install

Download the file for your system from the
[latest release](https://github.com/Skyrxin/soloplay/releases/latest):

| System | Command |
|---|---|
| Debian, Ubuntu, Kali, Mint, Pop!_OS | `sudo apt install ./soloplay_*_amd64.deb` |
| Fedora, openSUSE, RHEL | `sudo dnf install ./soloplay-*.x86_64.rpm` |
| Anything else | `curl -fsSL https://raw.githubusercontent.com/Skyrxin/soloplay/main/install.sh \| sh` |

The script installs a single binary to `~/.local/bin` and needs no root.

Soloist isn't included in any of these packages, because Spotify doesn't allow
redistributing it. soloplay downloads it from Spotify the first time you run
it, and again before each build expires (builds last 90 days).

## First run

Run `soloplay`. Setup takes about two minutes, and soloplay opens each page
for you:

1. **Soloist:** downloaded from Spotify.
2. **Soloist API key:** a dashboard page opens. Click *Copy* and soloplay picks
   the key up from the clipboard by itself.
3. **Your Spotify app:** the "create app" page opens. Spotify limits each app
   to 5 users, so everyone makes their own. For the redirect URI, press
   `Ctrl+Y` in soloplay to copy `http://127.0.0.1:8989/login` and paste it.
   Save, then copy the Client ID; soloplay picks it up from the clipboard.
4. **Sign in:** click *Agree* in the browser and you're done.
5. **Pick soloplay as the playback device once** from any Spotify app: phone,
   desktop or web player.

Run `soloplay doctor` at any time to check every part of the setup.

## Keys

| | |
|---|---|
| `space` | play / pause |
| `n` `p` | next / previous |
| `←` `→` (`shift` for bigger steps) | seek |
| `+` `-` `m` | volume, mute |
| `s` `r` | shuffle, repeat |
| `/` | search |
| `f` | filter the current list |
| `y` | lyrics |
| `t` `T` | theme, album-art accent |
| `u` | Up Next |
| `1`–`5` | Liked, Playlists, Albums, Artists, Podcasts |
| `Ctrl+P` | command palette |
| `?` | all keys |
| `q` | quit (also stops Soloist) |

With the mouse: double-click to play or open, right-click for a menu, drag the
progress and volume bars, and scroll over the progress bar to seek.

## Configuration

`~/.config/soloplay/config.toml`:

```toml
theme = "soloplay"       # catppuccin, dracula, gruvbox, nord, tokyo-night
dynamic_accent = true    # accent color from the album art
notifications = true
album_art = true
device_name = "soloplay-myhost"   # name shown in Spotify Connect
```

## Known limits

These come from Spotify's rules for developer apps, not from soloplay:

- **Followed playlists can't be listed.** You can only list songs in your own
  and collaborative playlists. Followed playlists still play, and while one
  plays its songs appear in Up Next.
- **Search results are capped.** Spotify-wide search returns 10 results per type.

## Building

```sh
cargo build --release -p soloplay
```

`scripts/release.sh` builds the `.deb`, `.rpm` and tarball. It needs
`cargo-zigbuild`, `cargo-deb`, `cargo-generate-rpm` and Zig.

To publish a release, bump `version` in `Cargo.toml`, commit, then
`git tag v0.2.0 && git push origin v0.2.0`. GitHub Actions builds every
package and attaches it to the release.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

soloplay isn't affiliated with or endorsed by Spotify. Spotify and Soloist are
trademarks of Spotify AB.
