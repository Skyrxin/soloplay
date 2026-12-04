#!/bin/sh
# soloplay installer: puts the soloplay binary in ~/.local/bin (no root).
# Soloist itself is downloaded from Spotify by `soloplay` on first run.
set -eu

REPO="Skyrxin/soloplay"
DEST="${SOLOPLAY_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf '\033[1;35m›\033[0m %s\n' "$*"; }
die() { printf '\033[1;31m✗\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(uname -s)" = Linux ] || die "soloplay runs on Linux only."
case "$(uname -m)" in
  x86_64|amd64) ARCH=x86_64 ;;
  *) die "No build for $(uname -m) yet (x86_64 only for now)." ;;
esac
command -v curl >/dev/null || die "curl is needed."
command -v tar >/dev/null || die "tar is needed."

say "Finding the latest release…"
TAG=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n1)
[ -n "$TAG" ] || die "Couldn't find a release."
NAME="soloplay-${TAG#v}-$ARCH-linux"
BASE="https://github.com/$REPO/releases/download/$TAG"

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
say "Downloading soloplay $TAG…"
curl -fsSL "$BASE/$NAME.tar.gz" -o "$TMP/$NAME.tar.gz"
curl -fsSL "$BASE/SHA256SUMS" -o "$TMP/SHA256SUMS"
( cd "$TMP" && grep " $NAME.tar.gz\$" SHA256SUMS | sha256sum -c - >/dev/null ) || die "Checksum mismatch, not installing."
tar -xzf "$TMP/$NAME.tar.gz" -C "$TMP"

mkdir -p "$DEST"
install -m 755 "$TMP/$NAME/soloplay" "$DEST/soloplay"
say "Installed $DEST/soloplay"

case ":$PATH:" in
  *":$DEST:"*) ;;
  *) say "Add $DEST to your PATH, e.g.:  echo 'export PATH=\"$DEST:\$PATH\"' >> ~/.profile" ;;
esac
say "Run \`soloplay\` to set up and play."
