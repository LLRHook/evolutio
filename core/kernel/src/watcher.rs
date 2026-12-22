use std::sync::Arc;
use std::time::Duration;

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::paths::is_ignored_worktree_name;
use crate::store::now_epoch_ms;

/// Spawns a debounced (400 ms) watcher on `<data>/genome/` to pick up hand edits.
/// Also checks for edits made while Evolutio was closed or during a kernel-write quiet window,
/// and ignores dotfiles, editor backups, and OS metadata files.
pub fn spawn_hand_edit_watcher(state: Arc<AppState>, cancel: CancellationToken) {
    let genome_dir = {
        let store = state.store.lock().unwrap();
        store.genome_dir()
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<()>();

    let cancel_thread = cancel.clone();
    std::thread::Builder::new()
        .name("evolutio-watcher".to_string())
        .spawn(move || {
            let tx_cb = tx.clone();
            let mut watcher: RecommendedWatcher =
                match notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
                    if let Ok(ev) = res
                        && (ev.kind.is_modify() || ev.kind.is_create() || ev.kind.is_remove())
                        && event_has_non_ignored_path(&ev)
                    {
                        let _ = tx_cb.send(());
                    }
                }) {
                    Ok(w) => w,
                    Err(e) => {
                        tracing::warn!("hand-edit watcher unavailable: {e}");
                        return;
                    }
                };

            if let Err(e) = watcher.watch(&genome_dir, RecursiveMode::Recursive) {
                tracing::warn!("failed watching genome directory: {e}");
                return;
            }

            while !cancel_thread.is_cancelled() {
                std::thread::sleep(Duration::from_millis(250));
            }
        })
        .ok();

    let state_startup = state.clone();
    let cancel_startup = cancel.clone();
    tokio::spawn(async move {
        // Check for offline hand edits once a frame connects (wait up to 15s for initial frame).
        let has_offline = {
            let store = state_startup.store.lock().unwrap();
            store.has_unrecorded_genome_changes()
        };
        if has_offline {
            for _ in 0..60 {
                if cancel_startup.is_cancelled() {
                    return;
                }
                if state_startup.is_frame_connected() {
                    state_startup.handle_hand_edit().await;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    });

    tokio::spawn(async move {
        while rx.recv().await.is_some() {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    more = rx.recv() => {
                        if more.is_none() {
                            return;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(400)) => {
                        break;
                    }
                }
            }

            // If we are inside the kernel-write quiet window, wait until it ends and THEN diff!
            let until = {
                let store = state.store.lock().unwrap();
                store.suppress_watch_until_ms()
            };
            let now = now_epoch_ms();
            if now < until {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_millis(until - now + 50)) => {}
                }
            }

            let changed = {
                let store = state.store.lock().unwrap();
                store.has_unrecorded_genome_changes()
            };
            if changed {
                state.handle_hand_edit().await;
            }
        }
    });
}

fn event_has_non_ignored_path(ev: &Event) -> bool {
    if ev.paths.is_empty() {
        return false;
    }
    ev.paths.iter().any(|p| {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        !is_ignored_worktree_name(name)
    })
}
