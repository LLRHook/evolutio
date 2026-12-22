# Evolutio kernel design

This document records the module layout, concurrency model, and internal seams of `core/kernel`. It complements the binding contracts in `docs/ARCHITECTURE.md` and `docs/DESIGN.md`.

## Module layout

- `main.rs`: CLI entry (`evolutio`, `evolutio serve`, `--data`, `--recover`, `--version`, `--self-test`), stuck-page monitor, close-save handoff, and mode dispatch.
- `lib.rs`: Shared application state (`AppState`), unified rate tracker, dual-origin startup, and test entry points.
- `paths.rs`: Relative genome path normalization, ignored worktree file filter (dotfiles, editor backups, OS metadata), and rejection of traversal, encoded slashes, symlinks, absolute paths, drive prefixes, and Windows device names.
- `security.rs`: Play origin (`127.0.0.1:<port>`, single-use token -> `HttpOnly; SameSite=Strict` cookie + `Clear-Site-Data` recovery) and Keeper origin (`localhost:<port>`, zero cookies, fragment token -> `X-Evolutio-Keeper` header), strict `Host`/`Origin` checks, `Service-Worker` refusal, and CSP/framing headers.
- `csp_stream.rs`: TCP `AsyncWrite` wrapper around `hyper` HTTP/1.1 connections guaranteeing no response (including hyper-generated 400/413/414/431 errors) leaves without the origin's CSP and security headers.
- `proxy.rs`: Localhost-only refusing HTTP/CONNECT proxy for the native webview, immediately returning `403 Forbidden` for all non-loopback or foreign-port traffic.
- `embed.rs` (+ `build.rs`): Build-time pure-Rust tar+gzip archive of `genome/` and `core/`, unpacked into the data folder on first run.
- `store/` (`mod.rs`, `types.rs`, `saves.rs`, `io.rs`): Exclusive folder lock (`.lock`), content-addressed objects, append-only `lives.jsonl` (skipping damaged lines with backup, read-only start on full disk, truncate on failed append), atomic writes with temp cleanup and rename retry, files-before-`current` activation, `Fate::Kept` preservation of unrecorded hand edits, per-life saves up to 64 MiB with `previous.bin` rotation, `pending_watchdog.json`, and startup nursery cleanup.
- `watcher.rs`: Debounced (400 ms) hand-edit watcher ignoring dotfiles/backups, detecting offline edits at startup and edits during quiet windows.
- `secrets.rs`: OS keychain storage via `keyring` 3 with `0600`-at-creation file fallback (`secrets.json`), bound to `base_url`.
- `minds/` (`mod.rs`, `http.rs`, `sse.rs`, `command.rs`, `discover.rs`): Redirect-free HTTP streaming (`openai`, `anthropic`, `gemini`) with mid-stream error/block/refusal/truncation detection, idle timeout, reply size cap; shell-free `command` runner (full path resolution, `CREATE_NO_WINDOW` on Windows); alphabetical discovery offering only proven-locked-down CLI presets.
- `protocol/` (`mod.rs`, `idle.rs`, `tags.rs`): Streaming line-oriented tag parser ignoring `<think>` blocks, handling multi-tag lines, inline `<old>/<new>`, multiple pairs per `<change>`, outer code-fence stripping in `<write>`, unclosed-tag guards, arbitrary byte/UTF-8 splits, and large files.
- `vendor.rs`: Exact-version jsDelivr npm fetch refusing `%`, honouring cancellation and timeout, with 5 MiB cap.
- `wish/` (`mod.rs`, `grow.rs`, `birth.rs`, `actions.rs`, `trial.rs`): Single active wish + queue, concurrent litter growth with serialized trials, B1 failed-action `<done>` suppression, hidden-window trial pausing, stuck-page detection + webview recreation, persistent 8 s frame-alive rollback watchdog, hand-edit rebase on concurrent birth, and unified hourly mind-call limit.
- `play_server/` (`mod.rs`, `api.rs`, `assets.rs`): Play-origin Axum router, `/_probe.js` (capture-phase + resource-timing load failure detection, visibility check, hidden pause), `/_frame_guard.js` (automatic tab reload on rollback in `serve` mode), 64 MiB `/api/save?life=<id>`, and SSE stream.
- `keeper/` (`mod.rs`, `pages.rs`, `api.rs`): Keeper-origin Axum router, cookie-free fragment-token auth, embedded Familjen Grotesk + strict CSP pages (`/minds`, `/limits`, `/recovery`, `/seeds`, `/core`), exact command-argument list UI, and authenticated `/api/open-external`.
- `window.rs`: `tao` 0.38 + `wry` 0.58 native window on the main thread, ephemeral (`with_incognito(true)`), refusing proxy, WebView2 data directory on Windows, full webview destruction & recreation (`WindowCommand::Recreate`), and native recovery shortcut (`gtk_window().connect_key_press_event` on Linux; `muda` native menu + macOS Edit menu on macOS/Windows).

## Concurrency model

1. **Main thread (UI loop)**: `tao` owns `EventLoop<WindowCommand>` and `Option<WebView>`. Kernel-initiated navigation (`Navigate`), stuck/watchdog recovery (`Recreate`), and keeper-approved external links (`OpenExternal`) cross via `EventLoopProxy<WindowCommand>`.
2. **Background runtime (Tokio multi-thread)**: Owns both `CspEnforcingStream` HTTP servers, the refusing proxy, wish coordinator, concurrent litter tasks (serialized on `trial_mutex` during browser trials), hand-edit watcher, persistent watchdog, and stuck-page monitor.
3. **Store locking**: Fast synchronous `Mutex<Store>` never held across `.await` or OS keychain calls.

## Seams for later slices

- **Core rebuild (`<build/>` and `/core`)**: `<build/>` reports that rebuilding the core is not available yet; `/core` explains the same; `cores/` is reserved.
- **Seeds (`/seeds`)**: Present as a clean seam; `by: "seed"` is supported in `Life`.
