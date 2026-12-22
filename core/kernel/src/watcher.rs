use std::sync::Arc;
use std::time::Duration;

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::AppState;

/// Spawns a debounced (400 ms) watcher on `<data>/genome/` to pick up hand edits.
pub fn spawn_hand_edit_watcher(state: Arc<AppState>, cancel: CancellationToken) {
    let genome_dir = {
        let store = state.store.lock().unwrap();
        store.genome_dir()
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<()>();

    std::thread::Builder::new()
        .name("evolutio-watcher".to_string())
        .spawn(move || {
            let tx_cb = tx.clone();
            let mut watcher: RecommendedWatcher =
                match notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
                    if let Ok(ev) = res {
                        // Ignore pure metadata/access events.
                        if ev.kind.is_modify() || ev.kind.is_create() || ev.kind.is_remove() {
                            let _ = tx_cb.send(());
                        }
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

            // Keep watcher alive until cancellation.
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(250));
            }
        })
        .ok();

    tokio::spawn(async move {
        while rx.recv().await.is_some() {
            // Debounce: wait 400 ms after the last filesystem event.
            loop {
                tokio::select! {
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

            let suppressed = {
                let store = state.store.lock().unwrap();
                store.is_watch_suppressed()
            };
            if suppressed {
                continue;
            }

            // Hand off to the wish/trial pipeline so hand edits are tried identically to wishes.
            state.handle_hand_edit().await;
        }
    });
}
