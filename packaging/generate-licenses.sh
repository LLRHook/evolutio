#!/usr/bin/env bash
set -euo pipefail

# Deterministically generate THIRD-PARTY-LICENSES from Cargo.lock across all
# shipped targets plus the bundled Familjen Grotesk typeface (SIL OFL 1.1).

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/THIRD-PARTY-LICENSES}"
CARGO_ABOUT_BIN="${CARGO_ABOUT:-$(command -v cargo-about || true)}"

if [[ -z "$CARGO_ABOUT_BIN" || ! -x "$CARGO_ABOUT_BIN" ]]; then
  echo "error: cargo-about not found (install cargo-about 0.9.3 or set CARGO_ABOUT)" >&2
  exit 1
fi

TMP="$(mktemp "${TMPDIR:-/tmp}/evolutio-licenses.XXXXXX")"
trap 'rm -f "$TMP"' EXIT

(cd "$ROOT" && "$CARGO_ABOUT_BIN" generate --locked --fail about.hbs -o "$TMP")

{
  cat "$TMP"
  printf '\n================================================================================\n'
  printf 'SIL Open Font License 1.1 (OFL-1.1)\n'
  printf '================================================================================\n\n'
  printf 'Used by:\n- Familjen Grotesk typeface (core/kernel/assets/fonts/FamiljenGrotesk.woff2)\n\n'
  cat "$ROOT/core/kernel/assets/fonts/OFL.txt"
  printf '\n'
} | tr -d '\r' > "$OUT"
