# Releasing Evolutio

This guide describes how to cut, verify, and publish a release of Evolutio.

## Single source of truth for the version

The release version lives in one place: `[workspace.package].version` in [Cargo.toml](../Cargo.toml).

Every binary (`evolutio --version`, `/api/status`), every packaging script (`packaging/linux/build-deb.sh`, `packaging/linux/build-appimage.sh`, `packaging/macos/build-macos.sh`, `packaging/windows/build-windows.ps1`), and the GitHub Release workflow (`.github/workflows/release.yml`) read that single value directly. The release workflow refuses to proceed if the Git tag does not match `v<version>`.

## Before the first public push or any release

Run a full privacy and secret check over the repository and Git history before pushing publicly:

1. Confirm no API keys, tokens, credentials, private emails, hostnames, or local filesystem paths appear in tracked files or commit messages.
2. Confirm `THIRD-PARTY-LICENSES` is up to date with `Cargo.lock` (`bash packaging/generate-licenses.sh`) and bundled in every release package alongside `core/kernel/assets/fonts/OFL.txt`.
3. Confirm a licence decision has been made by the project owner before publishing if you intend to grant reuse rights; until then, do not add or imply a licence file.

## Pre-release verification

Run formatting, linting, tests, and end-to-end suites locally on a clean checkout:

```bash
cargo fmt --all --check
cargo xtask wasm
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p evolutio
node tests/browser/run_all.mjs "$PWD/target/debug/evolutio" /tmp/evolutio-browser-check
node tests/browser/l1_native.mjs "$PWD/target/debug/evolutio" /tmp/evolutio-native-check
```

For Linux package verification, build the release binary and both packages, unpack them into clean temporary folders, and verify `--version`, `--self-test`, and `serve`:

```bash
cargo xtask build --release
bash packaging/linux/build-deb.sh "$PWD/target/release/evolutio" "$PWD/dist" amd64
bash packaging/linux/build-appimage.sh "$PWD/target/release/evolutio" "$PWD/dist" x86_64
```

## Cutting a release

1. Update `[workspace.package].version` in `Cargo.toml` (for example, `0.1.0`).
2. Update `CHANGELOG.md` to date the release section and summarize player-visible changes.
3. Commit the release preparation commit on `main` and push it once CI is green on all four platforms (`ubuntu-latest`, `windows-latest`, `macos-15`, `macos-15-intel`). Linux release packages are built on `ubuntu-22.04` for broader GLIBC compatibility.
4. Create an annotated tag matching `Cargo.toml`:
   ```bash
   git tag -a v0.1.0 -m "Evolutio 0.1.0"
   git push origin v0.1.0
   ```
5. Pushing `v*` triggers `.github/workflows/release.yml`, which:
   - Verifies that the tag matches `[workspace.package].version` in `Cargo.toml`.
   - Builds and runs `--self-test` on Linux (`x86_64`), Windows (`x86_64`), macOS Apple Silicon (`arm64`), and macOS Intel (`x86_64`).
   - Produces:
     - `evolutio_<version>_amd64.deb`
     - `Evolutio-<version>-x86_64.AppImage`
     - `Evolutio-<version>-windows-x86_64-setup.exe`
     - `Evolutio-<version>-windows-x86_64-portable.zip`
     - `Evolutio-<version>-macos-arm64.dmg` and `.app.zip`
     - `Evolutio-<version>-macos-x86_64.dmg` and `.app.zip`
   - Generates `SHA256SUMS.txt` covering all release files.
   - Attaches GitHub build provenance attestations (`actions/attest-build-provenance`).
   - Creates the GitHub Release with all artifacts and checksums attached.

## Recovery entries across platforms

- **Linux (`.deb` and `.AppImage`)**: `packaging/linux/evolutio.desktop` includes a **Recover Evolutio** desktop action (`Exec=evolutio --recover`).
- **Windows (`-setup.exe`)**: `packaging/windows/evolutio.iss` installs an **Evolutio Recovery** Start Menu shortcut (`--recover`).
- **macOS (`.dmg` / `.app.zip`)**: No separate recovery app entry is shipped; automatic fallback after two unfinished starts (persisted before launch by the built-in launcher) covers recovery without a command line, and `evolutio --recover` remains available from Terminal.

## Unsigned / unnotarised releases

Windows release binaries are currently unsigned, and macOS `.app` bundles are ad-hoc signed (`codesign --force --deep --sign -` and verified with `codesign --verify --deep --strict`) without Apple notarisation. The `README.md` documents honestly what Windows SmartScreen and macOS 15 Sequoia Gatekeeper will show and the exact steps players take to open Evolutio. When Developer ID / Authenticode signing certificates are added later, update the packaging jobs and `README.md` together.
