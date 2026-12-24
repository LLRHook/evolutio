#!/usr/bin/env bash
set -euo pipefail

# Build a Linux AppDir and AppImage for Evolutio.
# Version is read directly from the workspace Cargo.toml (single source of truth).
# Uses appimagetool if available on PATH (or via APPIMAGETOOL env var); otherwise
# builds a self-extracting portable AppDir / AppImage wrapper when APPIMAGE_FALLBACK=1.

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BIN="${1:-$ROOT/target/release/evolutio}"
OUT_DIR="${2:-$ROOT/dist}"
ARCH="${3:-x86_64}"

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
WORK="$(mktemp -d "${TMPDIR:-/tmp}/evolutio-appimage.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

APPDIR="$WORK/Evolutio.AppDir"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
  "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
  "$APPDIR/usr/share/doc/evolutio"

install -m 0755 "$BIN" "$APPDIR/usr/bin/evolutio"
install -m 0644 "$ROOT/packaging/linux/evolutio.desktop" "$APPDIR/evolutio.desktop"
install -m 0644 "$ROOT/packaging/linux/evolutio.desktop" "$APPDIR/usr/share/applications/evolutio.desktop"
install -m 0644 "$ROOT/packaging/icons/evolutio-256.png" "$APPDIR/evolutio.png"
install -m 0644 "$ROOT/packaging/icons/evolutio-256.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/evolutio.png"
install -m 0644 "$ROOT/packaging/icon.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/evolutio.svg"
ln -sf evolutio.png "$APPDIR/.DirIcon"
install -m 0644 "$ROOT/core/kernel/assets/fonts/OFL.txt" "$APPDIR/usr/share/doc/evolutio/FamiljenGrotesk-OFL.txt"
install -m 0644 "$ROOT/LICENSE" "$APPDIR/usr/share/doc/evolutio/LICENSE"
install -m 0644 "$ROOT/THIRD-PARTY-LICENSES" "$APPDIR/usr/share/doc/evolutio/THIRD-PARTY-LICENSES"

cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
BIN="$HERE/usr/bin/evolutio"

if command -v ldd >/dev/null 2>&1; then
  MISSING="$(ldd "$BIN" 2>/dev/null | awk '/=> not found/ {print $1}' | tr '\n' ' ')"
  if [ -n "$MISSING" ]; then
    echo "Evolutio cannot start because a required system library is not installed: ${MISSING}" >&2
    echo "The AppImage uses your system's WebKitGTK 4.1 and GTK 3 libraries. Install them and try again:" >&2
    echo "  Debian / Ubuntu: sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0" >&2
    echo "  Fedora:          sudo dnf install webkit2gtk4.1 gtk3" >&2
    echo "  Arch Linux:      sudo pacman -S webkit2gtk-4.1 gtk3" >&2
    exit 1
  fi
fi

exec "$BIN" "$@"
EOF
chmod 0755 "$APPDIR/AppRun"

OUT_APPIMAGE="$OUT_DIR/Evolutio-${VERSION}-${ARCH}.AppImage"
TOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"

if [[ -n "$TOOL" && -x "$TOOL" ]]; then
  ARCH="$ARCH" "$TOOL" --appimage-extract-and-run "$APPDIR" "$OUT_APPIMAGE" 2>/dev/null \
    || ARCH="$ARCH" "$TOOL" "$APPDIR" "$OUT_APPIMAGE"
  echo "Built $OUT_APPIMAGE (via appimagetool)"
else
  echo "error: appimagetool not found on PATH (set APPIMAGETOOL or install appimagetool)" >&2
  exit 1
fi
