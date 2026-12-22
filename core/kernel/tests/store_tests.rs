use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use evolutio::store::{Fate, Life, Store, now_iso8601};
use evolutio::wish::{ProbeReport, deliver_probe_report};
use evolutio::{RunMode, ServeWindowController, ServerConfig, start_servers};
use tempfile::TempDir;

#[test]
fn store_objects_lives_branching_saves_and_portraits() {
    let tmp = TempDir::new().unwrap();
    let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
    assert_eq!(store.all_lives().len(), 1);
    let first_id = store.current_life_id().to_string();
    assert_eq!(store.current_life().by, "first");
    assert_eq!(store.current_life().fate, Fate::Born);

    // Save on first life.
    store.save_world_state(&first_id, b"WORLD_SAVE_V1").unwrap();
    assert_eq!(
        store.load_world_state(&first_id).unwrap().as_deref(),
        Some(b"WORLD_SAVE_V1".as_slice())
    );

    // Commit a child life without its own save; load_world_state walks ancestor chain.
    let mut tree2 = store.current_life().tree.clone();
    let sha = store.put_object(b"console.log('v2');").unwrap();
    tree2.insert("game/extra.js".to_string(), sha.clone());
    // Deduplication check.
    assert_eq!(store.put_object(b"console.log('v2');").unwrap(), sha);

    let life2 = Life {
        id: "life-child-a".to_string(),
        parent: Some(first_id.clone()),
        wish: "add extra".to_string(),
        title: "Child A".to_string(),
        note: "Added extra".to_string(),
        by: "test-mind".to_string(),
        at: now_iso8601(),
        tree: tree2,
        fate: Fate::Born,
        litter: None,
    };
    store.append_life(life2).unwrap();
    store.set_current_life("life-child-a", true).unwrap();

    // Ancestor save lookup works.
    assert_eq!(
        store.load_world_state("life-child-a").unwrap().as_deref(),
        Some(b"WORLD_SAVE_V1".as_slice())
    );

    // Portrait save/load.
    store
        .save_portrait("life-child-a", b"\x89PNG\r\n\x1a\nFAKE", "png")
        .unwrap();
    let (p_bytes, mime) = store.load_portrait("life-child-a").unwrap().unwrap();
    assert_eq!(mime, "image/png");
    assert_eq!(p_bytes, b"\x89PNG\r\n\x1a\nFAKE");

    // Return to first life and verify working copy reverted.
    store.set_current_life(&first_id, true).unwrap();
    assert!(!store.genome_dir().join("game/extra.js").exists());
    assert_eq!(store.current_life_id(), first_id);
}

#[test]
fn store_repairs_torn_last_line_and_interrupted_writes() {
    let tmp = TempDir::new().unwrap();
    let first_id;
    let second_id = "life-good-2".to_string();
    {
        let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
        first_id = store.current_life_id().to_string();
        let tree = store.current_life().tree.clone();
        store
            .append_life(Life {
                id: second_id.clone(),
                parent: Some(first_id.clone()),
                wish: "second".to_string(),
                title: "Second".to_string(),
                note: "Good life".to_string(),
                by: "hand".to_string(),
                at: now_iso8601(),
                tree,
                fate: Fate::Born,
                litter: None,
            })
            .unwrap();
        store.set_current_life(&second_id, true).unwrap();
    }

    // Simulate a torn crash write at the end of lives.jsonl.
    let lives_path = tmp.path().join("lives.jsonl");
    {
        let mut f = OpenOptions::new().append(true).open(&lives_path).unwrap();
        f.write_all(br#"{"id":"life-torn","parent":"life-good-2","wish":"crash"#)
            .unwrap();
        f.sync_all().unwrap();
    }

    // Simulate an interrupted atomic write temp file and a corrupt `current` pointer.
    fs::write(tmp.path().join("genome/.main.js.tmp.deadbeef"), b"partial").unwrap();
    fs::write(tmp.path().join("current"), b"life-torn").unwrap();

    // Reopen store: must repair torn line, ignore leftover .tmp.*, and restore current to second_id.
    let reopened = Store::open(tmp.path().to_path_buf()).unwrap();
    assert_eq!(reopened.all_lives().len(), 2);
    assert_eq!(reopened.current_life_id(), second_id);

    // Ensure repaired lives.jsonl only contains valid JSON lines.
    let content = fs::read_to_string(&lives_path).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 2);
    for line in lines {
        serde_json::from_str::<Life>(line).expect("repaired line must be valid JSON");
    }

    // Snapshot ignores leftover `.tmp.` files.
    let tree = reopened
        .snapshot_dir_to_tree(&reopened.genome_dir())
        .unwrap();
    assert!(
        !tree.keys().any(|k| k.contains(".tmp.")),
        "leftover temp file must not enter tree"
    );
}

#[tokio::test]
async fn hand_edit_watcher_commits_passing_edit_and_preserves_failing_edit() {
    let tmp = TempDir::new().unwrap();
    let cfg = ServerConfig {
        data_dir: tmp.path().to_path_buf(),
        mode: RunMode::Serve,
        allow_keychain: false,
        fixed_play_port: None,
        fixed_keeper_port: None,
        vendor_mirror: None,
        trial_timeout: Duration::from_secs(5),
        watchdog_timeout: Duration::from_secs(2),
        enable_watcher: true,
    };
    let running = start_servers(cfg, Arc::new(ServeWindowController))
        .await
        .unwrap();

    // Wait briefly for initial suppress window (1500ms) to expire and mark frame alive.
    running
        .state
        .record_frame_alive(Some(running.state.store.lock().unwrap().current_life_id()));
    tokio::time::sleep(Duration::from_millis(1600)).await;

    let mut events = running.state.events_tx.subscribe();
    let genome_dir = running.state.store.lock().unwrap().genome_dir();

    // 1. Hand edit that passes trial.
    let state_probe = running.state.clone();
    let probe_task = tokio::spawn(async move {
        let mut rx = state_probe.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                let trial_id = ev.data["trialId"].as_str().unwrap().to_string();
                let cand = ev.data["candidate"].as_str().unwrap().to_string();
                let kind = ev.data["kind"].as_str().unwrap().to_string();
                deliver_probe_report(
                    &state_probe,
                    ProbeReport {
                        trial_id,
                        candidate: cand,
                        kind,
                        ok: true,
                        errors: vec![],
                        frames: 120,
                        portrait: None,
                    },
                )
                .await;
                break;
            }
        }
    });

    fs::write(genome_dir.join("game/hand_note.txt"), b"edited by hand").unwrap();

    let hand_ev = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "hand" {
                break ev;
            }
        }
    })
    .await
    .expect("hand event timeout");
    probe_task.await.unwrap();

    assert_eq!(hand_ev.data["ok"], serde_json::json!(true));
    let life_after_good = {
        let store = running.state.store.lock().unwrap();
        assert_eq!(store.current_life().by, "hand");
        store.current_life_id().to_string()
    };

    // 2. Hand edit that FAILS trial: files must stay as written, current must NOT move.
    let state_probe2 = running.state.clone();
    let probe_task2 = tokio::spawn(async move {
        let mut rx = state_probe2.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                let trial_id = ev.data["trialId"].as_str().unwrap().to_string();
                let cand = ev.data["candidate"].as_str().unwrap().to_string();
                let kind = ev.data["kind"].as_str().unwrap().to_string();
                deliver_probe_report(
                    &state_probe2,
                    ProbeReport {
                        trial_id,
                        candidate: cand,
                        kind,
                        ok: false,
                        errors: vec!["SyntaxError: unexpected token".to_string()],
                        frames: 0,
                        portrait: None,
                    },
                )
                .await;
                break;
            }
        }
    });

    let broken_src = b"export const broken = {{{;";
    fs::write(genome_dir.join("game/hand_note.txt"), broken_src).unwrap();

    let hand_fail = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "hand" {
                break ev;
            }
        }
    })
    .await
    .expect("hand fail event timeout");
    probe_task2.await.unwrap();

    assert_eq!(hand_fail.data["ok"], serde_json::json!(false));
    assert!(
        hand_fail.data["reason"]
            .as_str()
            .unwrap()
            .contains("SyntaxError")
    );
    // Current life did not change, and user's file on disk was NOT overwritten.
    assert_eq!(
        running.state.store.lock().unwrap().current_life_id(),
        life_after_good
    );
    assert_eq!(
        fs::read(genome_dir.join("game/hand_note.txt")).unwrap(),
        broken_src
    );

    running.shutdown.cancel();
}
