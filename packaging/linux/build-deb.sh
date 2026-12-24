#!/usr/bin/env bash
set -euo pipefail

# Build a Debian/Ubuntu .deb package for Evolutio using only standard tar, gzip, and ar.
# Version is read directly from the workspace Cargo.toml (single source of truth).

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BIN="${1:-$ROOT/target/release/evolutio}"
OUT_DIR="${2:-$ROOT/dist}"
ARCH="${3:-amd64}"

if [[ ! -f "$BIN" ]]; then
  echo "error: binary not found at $BIN" >&2
  exit 1
fi

VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$ROOT/Cargo.toml" | head -n 1)"
if [[ -z "$VERSION" ]]; then
  echo "error: could not parse version from $ROOT/Cargo.toml" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/evolutio-deb.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

DATA="$WORK/data"
CTRL="$WORK/control"
mkdir -p \
  "$DATA/usr/bin" \
  "$DATA/usr/share/applications" \
  "$DATA/usr/share/icons/hicolor/scalable/apps" \
  "$DATA/usr/share/doc/evolutio" \
  "$CTRL"

install -m 0755 "$BIN" "$DATA/usr/bin/evolutio"
install -m 0644 "$ROOT/packaging/linux/evolutio.desktop" "$DATA/usr/share/applications/evolutio.desktop"
install -m 0644 "$ROOT/packaging/icon.svg" "$DATA/usr/share/icons/hicolor/scalable/apps/evolutio.svg"
for sz in 16 32 48 64 128 256 512; do
  if [[ -f "$ROOT/packaging/icons/evolutio-${sz}.png" ]]; then
    mkdir -p "$DATA/usr/share/icons/hicolor/${sz}x${sz}/apps"
    install -m 0644 "$ROOT/packaging/icons/evolutio-${sz}.png" \
      "$DATA/usr/share/icons/hicolor/${sz}x${sz}/apps/evolutio.png"
  fi
done
install -m 0644 "$ROOT/core/kernel/assets/fonts/OFL.txt" "$DATA/usr/share/doc/evolutio/FamiljenGrotesk-OFL.txt"
install -m 0644 "$ROOT/LICENSE" "$DATA/usr/share/doc/evolutio/copyright"
install -m 0644 "$ROOT/THIRD-PARTY-LICENSES" "$DATA/usr/share/doc/evolutio/THIRD-PARTY-LICENSES"

INSTALLED_KB="$(du -sk "$DATA" | awk '{print $1}')"

cat > "$CTRL/control" <<EOF
Package: evolutio
Version: ${VERSION}
Section: games
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_KB}
Depends: libgtk-3-0, libwebkit2gtk-4.1-0
Recommends: gstreamer1.0-plugins-good
Maintainer: Evolutio Contributors <131478441+LLRHook@users.noreply.github.com>
Description: A game about evolution that rebuilds itself from your wishes
 Evolutio pairs a real WebAssembly artificial life simulation with any AI
 mind you connect, letting the game itself evolve safely from plain words.
EOF

printf '2.0\n' > "$WORK/debian-binary"
tar --owner=0 --group=0 --numeric-owner -czf "$WORK/control.tar.gz" -C "$CTRL" .
tar --owner=0 --group=0 --numeric-owner -czf "$WORK/data.tar.gz" -C "$DATA" .

OUT_DEB="$OUT_DIR/evolutio_${VERSION}_${ARCH}.deb"
rm -f "$OUT_DEB"
(cd "$WORK" && ar rcs "$OUT_DEB" debian-binary control.tar.gz data.tar.gz)

echo "Built $OUT_DEB"
