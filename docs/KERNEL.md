# Evolutio kernel design

This document records the module layout, concurrency model, and internal seams of `core/kernel`. It complements the binding contracts in `docs/ARCHITECTURE.md` and `docs/DESIGN.md`.

## Module layout

Each module stays small and focused on one boundary:

- `main.rs`: CLI entry (`evolutio`, `evolutio serve`, `--data`, `--recover`, `--version`, `--self-test`), runtime startup, and mode dispatch.
- `lib.rs`: Shared application state (`AppState`), configuration, and test entry points so integration tests can boot the two servers without a window.
- `paths.rs`: Relative genome path normalization and rejection of traversal, encoded slashes, symlinks, absolute paths, drive prefixes, and Windows device names.
- `embed.rs` (+ `build.rs`): Build-time pure-Rust tar+gzip archive of `genome/` and `core/`, unpacked into the data folder on first run.
- `store.rs`: Content-addressed object store (`objects/<sha256>`), append-only `lives.jsonl` with crash repair on start, atomic `current`, `genome/` working tree, `saves/`, `nursery/`, `portraits/`, `minds.json`, and `limits.json`.
- `watcher.rs`: Debounced (400 ms) watcher on `<data>/genome/` for hand edits, suppressed during kernel writes, feeding edited trees through the same trial pipeline as wishes.
- `security.rs`: Two-origin token exchange (single-use tokens -> `HttpOnly; SameSite=Strict` cookies with distinct names), strict `Host` and `Origin` checks, and play/keeper CSP and framing headers.
- `secrets.rs`: OS keychain storage via `keyring` with automatic `0600` file fallback (`secrets.json`), reporting which backend is active and clearing any key when its mind's base URL changes.
- `minds.rs`: Unified streaming, cancellable interface for the four mind kinds (`anthropic`, `command`, `gemini`, `openai`), runtime model listing, and alphabetical local/environment discovery.
- `protocol.rs`: Streaming line-oriented tag parser tolerating arbitrary chunk boundaries, closing tags inside content, Unicode, and large files; malformed tags become feedback for the mind, never crashes or partial writes.
- `vendor.rs`: Exact-version jsDelivr npm fetch with path validation and size limit.
- `wish.rs`: Wish queue, prompt assembly, multi-round mind execution, trial orchestration (game + frame), retries (up to 4), litter of 3 and choice, ask/answer, stop, birth with pre-birth save, and the 8-second frame-alive rollback watchdog.
- `play_server.rs`: Play-origin Axum router, `/at/<id>/...` static serving, `/_probe.js` HTML injection, `/api/*` endpoints, and `/api/events` SSE stream.
- `keeper.rs`: Keeper-origin Axum router and embedded pages (`/minds`, `/limits`, `/recovery`, plus seam pages `/seeds`, `/core`), bundled Familjen Grotesk font, strict CSP (no inline script/style), light/dark Rheinberg styling.
- `window.rs`: `tao` 0.38 + `wry` 0.58 native window on the main thread, origin-locked navigation handler, keeper external-link handoff, and `Ctrl/Cmd+Shift+Backspace` recovery shortcut.

## Concurrency model

1. **Main thread (UI loop)**: `tao` requires its `EventLoop` and `wry` webview to live on the main thread (macOS AppKit and Linux GTK/WebKitGTK requirement). In native window mode, `main()` starts the Tokio runtime on a dedicated OS thread, waits on a oneshot channel until both loopback listeners are bound and the store is ready, then builds the window and enters `event_loop.run(...)`.
2. **Background runtime (Tokio multi-thread)**: Owns the two Axum servers (play and keeper), the single-writer wish coordinator task, the hand-edit watcher task, and the frame-alive watchdog task.
3. **Kernel-initiated navigation**: `tao::event_loop::EventLoopProxy<WindowEvent>` is wrapped behind a small `WindowControl` handle stored in `AppState`:
   - In native window mode, `POST /api/keeper {page}` mints a fresh one-time keeper auth token, constructs `http://127.0.0.1:<keeper_port>/_auth?token=...&next=/<page>`, and sends `WindowCommand::Navigate(url)` through the `EventLoopProxy`. The main thread receives `Event::UserEvent(WindowCommand::Navigate(url))` and calls `webview.load_url(&url)`. The keeper token never crosses into the play origin.
   - The keeper's Done button posts to the keeper's own `/api/done` endpoint, which sends `WindowCommand::Navigate(play_url)` back to the main thread.
   - `Ctrl/Cmd+Shift+Backspace` triggers a small IPC message (`"recover"`) from the webview (or keyboard event on the window) to the main thread, which navigates straight to the keeper recovery page without exposing the keeper URL or token to page JS.
   - In `serve` mode, `WindowControl` is a no-op handle: `POST /api/keeper` returns `{opened: false}` without side effects.
4. **Shared state synchronization**:
   - Store mutations and `lives.jsonl` appends go through a `parking_lot` / `std::sync::Mutex` (fast local I/O only, never held across `.await`).
   - Wish queue, active trial waiters, ask waiters, save waiters, and SSE broadcast channels use `tokio::sync` primitives (`mpsc`, `oneshot`, `broadcast`, `RwLock`, `CancellationToken`).

## Seams for later slices

- **Core rebuild (`<build/>` and `/core`)**: `<build/>` returns a plain-language message that rebuilding the core is not available yet; the keeper `/core` page explains the same. `cores/` directory layout is reserved in the store.
- **Seeds (`/seeds`)**: The keeper `/seeds` page is present as a clean seam; `by: "seed"` is already accepted in the `Life` schema.
