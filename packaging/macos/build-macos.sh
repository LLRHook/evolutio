#!/usr/bin/env bash
set -euo pipefail

# Build a macOS Evolutio.app bundle and zipped archive (+ .dmg when hdiutil is present).
# Version is read directly from the workspace Cargo.toml (single source of truth).

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BIN="${1:-$ROOT/target/release/evolutio}"
OUT_DIR="${2:-$ROOT/dist}"
ARCH="${3:-arm64}"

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
WORK="$(mktemp -d "${TMPDIR:-/tmp}/evolutio-macos.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

APP="$WORK/Evolutio.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

install -m 0755 "$BIN" "$APP/Contents/MacOS/evolutio"
install -m 0644 "$ROOT/packaging/icons/evolutio.icns" "$APP/Contents/Resources/evolutio.icns"
install -m 0644 "$ROOT/core/kernel/assets/fonts/OFL.txt" "$APP/Contents/Resources/FamiljenGrotesk-OFL.txt"
install -m 0644 "$ROOT/LICENSE" "$APP/Contents/Resources/LICENSE"
install -m 0644 "$ROOT/THIRD-PARTY-LICENSES" "$APP/Contents/Resources/THIRD-PARTY-LICENSES"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>Evolutio</string>
  <key>CFBundleDisplayName</key>
  <string>Evolutio</string>
  <key>CFBundleIdentifier</key>
  <string>org.evolutio.app</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleExecutable</key>
  <string>evolutio</string>
  <key>CFBundleIconFile</key>
  <string>evolutio.icns</string>
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF

# Sign the finished .app bundle ad hoc so Apple Silicon macOS accepts the bundle structure
# rather than rejecting it as damaged, then verify before zipping or creating the DMG.
if [[ "$(uname -s)" == "Darwin" ]] || command -v codesign >/dev/null 2>&1; then
  codesign --force --deep --sign - "$APP"
  codesign --verify --deep --strict --verbose=2 "$APP"
fi

ZIP_OUT="$OUT_DIR/Evolutio-${VERSION}-macos-${ARCH}.app.zip"
rm -f "$ZIP_OUT"
if command -v ditto >/dev/null 2>&1; then
  ditto -c -k --sequesterRsrc --keepParent "$APP" "$ZIP_OUT"
else
  (cd "$WORK" && zip -qr "$ZIP_OUT" Evolutio.app)
fi
echo "Built $ZIP_OUT"

if command -v hdiutil >/dev/null 2>&1; then
  DMG_STAGE="$WORK/dmg"
  mkdir -p "$DMG_STAGE"
  if command -v ditto >/dev/null 2>&1; then
    ditto "$APP" "$DMG_STAGE/Evolutio.app"
  else
    cp -R "$APP" "$DMG_STAGE/"
  fi
  ln -s /Applications "$DMG_STAGE/Applications"
  DMG_OUT="$OUT_DIR/Evolutio-${VERSION}-macos-${ARCH}.dmg"
  rm -f "$DMG_OUT"
  hdiutil create -volname "Evolutio ${VERSION}" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_OUT"
  echo "Built $DMG_OUT"
fi
