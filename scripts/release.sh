#!/bin/sh
# Build release artifacts into dist/: .deb, .rpm, tarball, SHA256SUMS.
# Binary targets glibc 2.28 (Debian 10+, Ubuntu 20.04+, RHEL 8+) via zig.
set -eu
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
TRIPLE=x86_64-unknown-linux-gnu
OUT=dist
rm -rf "$OUT"; mkdir -p "$OUT"

# Don't embed build-machine paths (e.g. /home/<user>/.cargo/...) in the binary.
# rustc applies the last matching prefix, so the most specific comes last.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/home --remap-path-prefix=$(pwd)=/soloplay --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
cargo zigbuild --release -p soloplay --target "$TRIPLE.2.28"
BIN="target/$TRIPLE/release/soloplay"

cargo deb -p soloplay --target "$TRIPLE" --no-build --no-strip -o "$OUT/"
cargo generate-rpm -p crates/tui --target "$TRIPLE" -o "$OUT/"

NAME="soloplay-$VERSION-x86_64-linux"
mkdir -p "$OUT/$NAME"
cp "$BIN" README.md LICENSE "$OUT/$NAME/"
tar -C "$OUT" -czf "$OUT/$NAME.tar.gz" "$NAME"
rm -rf "$OUT/$NAME"
cp install.sh "$OUT/"

( cd "$OUT" && sha256sum ./*.deb ./*.rpm ./*.tar.gz install.sh | sed 's| \./| |' > SHA256SUMS )
ls -la "$OUT"
