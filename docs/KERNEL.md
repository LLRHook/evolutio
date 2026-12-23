# Evolutio kernel design

This document records the module layout, concurrency model, and internal seams of `core/kernel`. It complements the binding contracts in `docs/ARCHITECTURE.md` and `docs/DESIGN.md`.

## Module layout

- `main.rs`: CLI entry (`evolutio`, `evolutio serve`, `--data`, `--recover`, `--version`, `--self-test`), self-launching supervisor handoff (`core_rebuild::run_launcher_if_needed` / `run_launcher_loop`), stuck-page monitor, close-save handoff, and mode dispatch.
- `lib.rs`: Shared application state (`AppState`), unified rate tracker, `FailedAttempt` resumable state, dual-origin startup, and test entry points.
- `paths.rs`: Relative genome path normalization, ignored worktree file filter (dotfiles, editor backups, OS metadata), and rejection of traversal, encoded slashes, symlinks, absolute paths, drive prefixes, and Windows device names.
- `security.rs`: Play origin (`127.0.0.1:<port>`, single-use token -> `HttpOnly; SameSite=Strict` cookie + `Clear-Site-Data` recovery) and Keeper origin (`localhost:<port>`, zero cookies, fragment token -> `X-Evolutio-Keeper` header), strict `Host`/`Origin` checks, `Service-Worker` refusal, and CSP/framing headers.
- `csp_stream.rs`: TCP `AsyncWrite` wrapper around `hyper` HTTP/1.1 connections guaranteeing no response (including hyper-generated 400/413/414/431 errors) leaves without the origin's CSP and security headers.
- `proxy.rs`: Localhost-only refusing HTTP/CONNECT proxy for the native webview, immediately returning `403 Forbidden` for all non-loopback or foreign-port traffic.
- `embed.rs` (+ `build.rs`): Build-time pure-Rust tar+gzip archive of `genome/`, `core/`, `Cargo.toml`, and `Cargo.lock` (invalidated by `EVOLUTIO_BUILD_CONTENT_HASH`), unpacked into the data folder on first run.
- `store/` (`mod.rs`, `types.rs`, `saves.rs`, `io.rs`): Exclusive folder lock (`.lock`), content-addressed objects, append-only `lives.jsonl` (skipping damaged lines with backup, read-only start on full disk, truncate on failed append), atomic writes with temp cleanup and rename retry, files-before-`current` activation, `Fate::Kept` preservation of unrecorded hand edits, per-life saves up to 64 MiB with `previous.bin` rotation, portraits (`webp`/`png`), `pending_watchdog.json`, and startup nursery cleanup.
- `watcher.rs`: Debounced (400 ms) hand-edit watcher ignoring dotfiles/backups, detecting offline edits at startup and edits during quiet windows.
- `secrets.rs`: OS keychain storage via `keyring` 3 with `0600`-at-creation file fallback (`secrets.json`), bound to `base_url`.
- `minds/` (`mod.rs`, `http.rs`, `sse.rs`, `command.rs`, `discover.rs`): Redirect-free HTTP streaming (`openai`, `anthropic`, `gemini`) with thinking/reasoning events, SSE keep-alive comments, Anthropic prompt cache markers (`cache_control: {"type": "ephemeral"}`), mid-stream error/block/refusal/truncation detection, unified reply timeout (default 600 s), and reply size cap; shell-free `command` runner (`stream-json --include-partial-messages` for Claude CLI, full path resolution, `CREATE_NO_WINDOW` on Windows, stripping inherited `CLAUDECODE` vars); alphabetical discovery offering only proven-locked-down CLI presets.
- `protocol/` (`mod.rs`, `idle.rs`, `tags.rs`): Streaming line-oriented tag parser ignoring `<think>` blocks, exposing opening `<write>`/`<change>` tags immediately for live progress reporting, handling multi-tag lines, inline `<old>/<new>`, multiple pairs per `<change>`, outer code-fence stripping in `<write>`, unclosed-tag guards, arbitrary byte/UTF-8 splits, and large files.
- `vendor.rs`: Exact-version jsDelivr npm fetch refusing `%`, honouring cancellation and timeout, with 5 MiB cap.
- `wish/` (`mod.rs`, `grow.rs`, `birth.rs`, `actions.rs`, `trial.rs`): Single active wish + queue, concurrent litter growth with serialized trials, one-line-per-file genome map with unchanging prompt prefix first and capped partial reads, live action reporting without prematurely overwriting the mind's own `<say>` (20 s quiet window), 1x automatic network-fault retry, B1 failed-action `<done>` suppression, hidden-window trial pausing, slow-machine known-good baseline comparison (never burning candidate tries when the host is equally slow), resumable failed attempts (`continueLast: true` for "Try again"), stuck-page detection + webview recreation, persistent 8 s frame-alive rollback watchdog, hand-edit rebase on concurrent birth, and unified hourly mind-call limit.
- `core_rebuild.rs`: Opt-in in-game core rebuilds (`<build/>` + Keeper `/core`), pre-build capability checks (engine-only needs only Rust + `wasm32-unknown-unknown`; full kernel rebuilds check platform C linker and native headers before starting and inform both the player and mind), pinned `rustup-init` (`1.29.4`) SHA-256-verified private `<data>/toolchain/` download, content-hashed staging with fresh timestamps and workspace crate fingerprint invalidation, engine-only `core/vita` WebAssembly builds without restart, kernel rebuilds verified with `--self-test`, self-launching supervisor with 20-second alive checks, crash/hang/two-failure fallback, upgrade ownership rules (unmodified-core versions always run on the installed release's core; player-changed cores stay active with a one-time notice in Keeper -> Core when a new release also changed the core), and `store.json` downgrade protection refusing older binaries against newer data folders with zero disk writes.
- `seeds.rs`: Export any life to a single gzipped-tar `.evolutio` file with or without its living world (excluding `memory/player.md` unless explicitly requested and including only changed `core/` files), and untrusted seed inspection and growth enforcing compressed/uncompressed/entry/file size caps, symlink/hardlink refusal, path normalization, separate explicit permission for any foreign `core/` code (never built or run automatically on import), and creation of a new root lineage (`parent: None`, `by: "seed"`) without replacing the player's own game or saves.
- `play_server/` (`mod.rs`, `api.rs`, `assets.rs`): Play-origin Axum router, `Cache-Control: no-store` on genome/engine assets, hardened `PUT /api/portrait`, `/_probe.js` (capture-phase + resource-timing load failure detection, truly-visible text/SVG/varied-canvas check rejecting blank screens and hidden text, up to 30 s wait for first picture + 3 s stability watch from that picture, hidden pause), `/_frame_guard.js` (automatic tab reload on rollback in `serve` mode), 64 MiB `/api/save?life=<id>`, and SSE stream.
- `keeper/` (`mod.rs`, `pages.rs`, `api.rs`): Keeper-origin Axum router, cookie-free fragment-token auth, embedded Familjen Grotesk + strict CSP pages (`/minds`, `/limits`, `/recovery`, `/seeds`, `/core`), plain-language guided AI connection wizard with "Other (advanced)" path, Recovery with round portraits and plain-word version makers, Seeds export/inspect/grow UI, Core rebuild permission & toolchain UI, and authenticated `/api/open-external`.
- `window.rs`: `tao` 0.38 + `wry` 0.58 native window on the main thread, ephemeral (`with_incognito(true)`), refusing proxy, WebView2 data directory on Windows, full webview destruction & recreation (`WindowCommand::Recreate`), clean relaunch exit (`WindowCommand::ExitForRelaunch`), and native recovery shortcut (`gtk_window().connect_key_press_event` on Linux; `muda` native menu + macOS Edit menu on macOS/Windows).

## Concurrency model

1. **Main thread (UI loop)**: `tao` owns `EventLoop<WindowCommand>` and `Option<WebView>`. Kernel-initiated navigation (`Navigate`), stuck/watchdog recovery (`Recreate`), core relaunch (`ExitForRelaunch`), and keeper-approved external links (`OpenExternal`) cross via `EventLoopProxy<WindowCommand>`.
2. **Background runtime (Tokio multi-thread)**: Owns both `CspEnforcingStream` HTTP servers, the refusing proxy, wish coordinator, concurrent litter tasks (serialized on `trial_mutex` during browser trials), hand-edit watcher, persistent watchdog, and stuck-page monitor.
3. **Store locking**: Fast synchronous `Mutex<Store>` never held across `.await` or OS keychain calls.

## World persistence & birth save-handoff contract

These play-origin and keeper-origin endpoints implement the kernel half of "A world is never lost" in `docs/ARCHITECTURE.md`:

- `GET /api/status` returns `{ version, life, fresh, frameGeneration, mind, wish, saveError, limits, mode }`:
  - `fresh` is `true` only while there is exactly one life and no world save exists.
  - `saveError` is a plain player-facing sentence (never a file path) when a live `PUT /api/save` failed, and `null` once a save succeeds.
  - `wish` reports `phase: "save-held"` with a plain `reason` while a birth is waiting for its save (persisted in `held_birth.json` across restarts).
- `GET /api/save` and `GET /api/save?which=previous` (optional `&life=<id>`):
  - `200 OK` (`application/octet-stream`, `Cache-Control: no-store`) when the save exists and reads cleanly.
  - `204 No Content` only when no save file exists.
  - `500 Internal Server Error` with a plain sentence when a save file exists on disk but cannot be read.
- `PUT /api/save?life=<id>[&request=<req>]`:
  - `204 No Content` on success (clears `saveError`, rotates prior distinct `latest.bin` to `previous.bin`, records spaced checkpoints under `saves/moments/`, and satisfies any matching birth save request).
  - `507 Insufficient Storage` (full disk) or `500 Internal Server Error` with a plain sentence (no filesystem paths) on failure; sets `saveError` in `/api/status` and holds any pending birth.
- `POST /api/save/answer` with JSON `{ "request": "<req>", "result": "nothing" | "failed", "reason": "<optional plain sentence>" }`:
  - Companion to `PUT /api/save` used by the bridge when the running game answers a `status` SSE event (`{ saveRequest: true, request: "<req>" }`) with nothing to save (`"nothing"`) or a save failure (`"failed"`).
  - `"nothing"` lets the birth proceed cleanly; `"failed"` (or 10 seconds of silence) holds the birth in `phase: "save-held"`.
- `POST /api/birth` with JSON `{ "action": "retry" | "proceed" }`:
  - While `phase == "save-held"`, `"retry"` sends a fresh save request and waits up to 10 seconds again; `"proceed"` completes the birth without a fresh save. `POST /api/wish/stop` cancels the held birth cleanly.
- `GET /api/held-wish` (`200 { text, litter }` or `204`), `PUT /api/held-wish` (`{ text, litter }`), `DELETE /api/held-wish` (`204`):
  - Kernel-persisted held wish (`held_wish.json`) for wishes made before a mind is connected, surviving window close and restart.
- `GET /api/recovery` & `POST /api/recovery/restore-moment` (`{ "moment": "<id>" }`):
  - Lists saved world moments (birth saves, spaced ~10 min / ~1 hr / ~1 day / ~1 week checkpoints, and moments replaced during recovery, bounded by a fixed total byte budget) with `ageSecs`, and brings any moment back while preserving the replaced moment.
