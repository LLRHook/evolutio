use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use evolutio::minds::StreamLimits;
use evolutio::store::{Fate, Life, Store, now_iso8601};
use evolutio::wish::{ProbeReport, deliver_probe_report};
use evolutio::{RunMode, ServeWindowController, ServerConfig, start_servers};
use reqwest::header::{COOKIE, ORIGIN, REFERER};
use tempfile::TempDir;

/// A game page is open: it has sent a heartbeat and keeps its event stream. With only the heartbeat
/// it would count as gone after 2.5 s, which a slow computer takes to get here.
fn open_page(state: &evolutio::AppState, life: &str) {
    state.record_frame_alive(Some(life));
    state
        .sse_clients
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

fn base_cfg(dir: &TempDir, watcher: bool) -> ServerConfig {
    ServerConfig {
        data_dir: dir.path().to_path_buf(),
        mode: RunMode::Serve,
        allow_keychain: false,
        fixed_play_port: None,
        fixed_keeper_port: None,
        vendor_mirror: None,
        vendor_timeout: Duration::from_secs(5),
        mind_limits: StreamLimits::default(),
        trial_timeout: Duration::from_secs(5),
        watchdog_timeout: Duration::from_secs(2),
        enable_watcher: watcher,
    }
}

#[test]
fn store_objects_lives_branching_saves_previous_and_folder_lock() {
    let tmp = TempDir::new().unwrap();
    let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
    assert_eq!(store.all_lives().len(), 1);
    let first_id = store.current_life_id().to_string();

    // B9: Second open on the same data folder MUST be refused while locked.
    let second_err = Store::open(tmp.path().to_path_buf())
        .err()
        .expect("second open must fail with lock error");
    assert!(
        second_err.contains("already open"),
        "unexpected lock error: {second_err}"
    );

    // B6: Saving rotates previous save to previous.bin.
    store.save_world_state(&first_id, b"WORLD_SAVE_V1").unwrap();
    store.save_world_state(&first_id, b"WORLD_SAVE_V2").unwrap();
    assert_eq!(
        store.load_world_state(&first_id).unwrap().as_deref(),
        Some(b"WORLD_SAVE_V2".as_slice())
    );
    assert_eq!(
        fs::read(
            tmp.path()
                .join("saves")
                .join(&first_id)
                .join("previous.bin")
        )
        .unwrap(),
        b"WORLD_SAVE_V1"
    );

    // Unknown life save/load refused (B6/B14).
    assert!(store.save_world_state("life-unknown", b"x").is_err());
    assert!(store.load_world_state("/etc/passwd").is_err());

    // Commit child life and verify ancestor save lookup.
    let mut tree2 = store.current_life().tree.clone();
    let sha = store.put_object(b"console.log('v2');").unwrap();
    tree2.insert("game/extra.js".to_string(), sha.clone());
    assert_eq!(store.put_object(b"console.log('v2');").unwrap(), sha);

    store
        .append_life(Life {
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
            core_modified: false,
            custom_core_id: None,
        })
        .unwrap();
    store.set_current_life("life-child-a", true).unwrap();

    assert_eq!(
        store.load_world_state("life-child-a").unwrap().as_deref(),
        Some(b"WORLD_SAVE_V2".as_slice())
    );

    // Portrait save/load.
    store
        .save_portrait("life-child-a", b"\x89PNG\r\n\x1a\nFAKE", "png")
        .unwrap();
    let (p_bytes, mime) = store.load_portrait("life-child-a").unwrap().unwrap();
    assert_eq!(mime, "image/png");
    assert_eq!(p_bytes, b"\x89PNG\r\n\x1a\nFAKE");

    // B7: Unrecorded hand edit in genome/ is preserved as Fate::Kept before overwriting genome/ on return!
    fs::write(
        store.genome_dir().join("game/extra.js"),
        b"// my hand draft",
    )
    .unwrap();
    store.set_current_life(&first_id, true).unwrap();
    let kept = store
        .all_lives()
        .iter()
        .find(|l| l.fate == Fate::Kept)
        .expect("unrecorded hand edit must be preserved as Fate::Kept");
    let kept_bytes = store
        .read_life_file(&kept.id, "game/extra.js")
        .unwrap()
        .unwrap();
    assert_eq!(kept_bytes, b"// my hand draft");
}

#[test]
fn store_skips_damaged_middle_line_keeps_later_lives_and_files_before_current() {
    let tmp = TempDir::new().unwrap();
    let first_id;
    let l2 = "life-two".to_string();
    let l3 = "life-three".to_string();
    {
        let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
        first_id = store.current_life_id().to_string();
        let tree = store.current_life().tree.clone();
        store
            .append_life(Life {
                id: l2.clone(),
                parent: Some(first_id.clone()),
                wish: "two".to_string(),
                title: "Two".to_string(),
                note: "Good".to_string(),
                by: "hand".to_string(),
                at: now_iso8601(),
                tree: tree.clone(),
                fate: Fate::Born,
                litter: None,
                core_modified: false,
                custom_core_id: None,
            })
            .unwrap();
        // Inject a damaged middle line (simulating a torn write followed by later valid appends).
        let lives_path = tmp.path().join("lives.jsonl");
        {
            let mut f = OpenOptions::new().append(true).open(&lives_path).unwrap();
            f.write_all(br#"{"id":"life-corrupt-mid","broken"#).unwrap();
            f.write_all(b"\n").unwrap();
            f.sync_all().unwrap();
        }
        store
            .append_life(Life {
                id: l3.clone(),
                parent: Some(l2.clone()),
                wish: "three".to_string(),
                title: "Three".to_string(),
                note: "After damaged line".to_string(),
                by: "hand".to_string(),
                at: now_iso8601(),
                tree,
                fate: Fate::Born,
                litter: None,
                core_modified: false,
                custom_core_id: None,
            })
            .unwrap();
        store.set_current_life(&l3, true).unwrap();
    }

    // Reopen: B8 MUST skip the damaged middle line while keeping life-three AND backing up lives.jsonl!
    let reopened = Store::open(tmp.path().to_path_buf()).unwrap();
    assert_eq!(
        reopened.all_lives().len(),
        3,
        "later valid life must survive"
    );
    assert!(reopened.has_life(&l3));
    assert_eq!(reopened.current_life_id(), l3);
    let has_backup = fs::read_dir(tmp.path()).unwrap().flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .starts_with("lives.jsonl.bak.")
    });
    assert!(has_backup, "repair must keep a backup copy");

    // B8: Files-first, current-last — if materialization fails (e.g. symlink in genome/), current MUST NOT move!
    #[cfg(unix)]
    let mut reopened = reopened;
    #[cfg(unix)]
    {
        let symlink_dest = tmp.path().join("outside");
        fs::write(&symlink_dest, b"x").unwrap();
        let target_in_genome = reopened.genome_dir().join("game/main.js");
        let _ = fs::remove_file(&target_in_genome);
        std::os::unix::fs::symlink(&symlink_dest, &target_in_genome).unwrap();

        let err = reopened.set_current_life(&first_id, true);
        assert!(
            err.is_err(),
            "symlink in genome/ should fail materialization"
        );
        assert_eq!(
            reopened.current_life_id(),
            l3,
            "current must NOT move when materializing fails"
        );
        let _ = fs::remove_file(&target_in_genome);
    }

    // B8: Opening on a read-only data folder (simulating full disk) must succeed without writes!
    drop(reopened);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let orig_perms = fs::metadata(tmp.path()).unwrap().permissions();
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let ro_res = Store::open(tmp.path().to_path_buf());
        fs::set_permissions(tmp.path(), orig_perms).unwrap();
        let ro_store =
            ro_res.expect("existing store must open even when folder is unwritable/full");
        assert_eq!(ro_store.current_life_id(), l3);
    }
}

#[tokio::test]
async fn save_api_binds_to_life_refuses_candidates_and_accepts_large_saves() {
    let tmp = TempDir::new().unwrap();
    let running = start_servers(base_cfg(&tmp, false), Arc::new(ServeWindowController))
        .await
        .unwrap();

    let life_a = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    let life_b = "life-b-test".to_string();
    {
        let mut store = running.state.store.lock().unwrap();
        let tree = store.current_life().tree.clone();
        store
            .append_life(Life {
                id: life_b.clone(),
                parent: Some(life_a.clone()),
                wish: "b".into(),
                title: "B".into(),
                note: "B".into(),
                by: "hand".into(),
                at: now_iso8601(),
                tree,
                fate: Fate::Born,
                litter: None,
                core_modified: false,
                custom_core_id: None,
            })
            .unwrap();
        store.set_current_life(&life_b, false).unwrap();
    }

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let auth = client.get(&running.play_url).send().await.unwrap();
    let cookie = auth
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let base = format!("http://127.0.0.1:{}", running.play_addr.port());

    // Save A's world.
    let r = client
        .put(format!("{base}/api/save?life={life_a}"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &base)
        .body("WORLD-A")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);

    // Return to A, then send a late unload save belonging to B -> must NOT overwrite A's save!
    running
        .state
        .store
        .lock()
        .unwrap()
        .set_current_life(&life_a, false)
        .unwrap();
    let r_late_b = client
        .put(format!("{base}/api/save?life={life_b}"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &base)
        .body("WORLD-B-LATE")
        .send()
        .await
        .unwrap();
    assert_eq!(r_late_b.status(), 204);

    let got_a = client
        .get(format!("{base}/api/save?life={life_a}"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(got_a, "WORLD-A", "late save for B must not overwrite A");

    // Save from a trial candidate Referer (/at/cand-1/game/) MUST be refused 403!
    let r_cand = client
        .put(format!("{base}/api/save?life={life_a}"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &base)
        .header(REFERER, format!("{base}/at/cand-1/game/"))
        .body("CANDIDATE-OVERWRITE")
        .send()
        .await
        .unwrap();
    assert_eq!(r_cand.status(), 403);

    // Save larger than Axum's 2 MiB default (e.g. 3 MiB) MUST succeed (64 MiB limit)!
    let big = vec![0x5Au8; 3 * 1024 * 1024];
    let r_big = client
        .put(format!("{base}/api/save?life={life_b}"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &base)
        .body(big.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r_big.status(), 204, "3 MiB save must succeed");

    running.shutdown.cancel();
}

#[tokio::test]
async fn hand_edit_watcher_ignores_dotfiles_and_detects_offline_edits() {
    let tmp = TempDir::new().unwrap();

    // First initialize store, close it, then make an offline edit in genome/ while closed!
    let initial_id = {
        let store = Store::open(tmp.path().to_path_buf()).unwrap();
        let id = store.current_life_id().to_string();
        fs::write(
            store.genome_dir().join("game/offline.txt"),
            b"edited while closed",
        )
        .unwrap();
        // Also drop a .DS_Store dotfile that MUST be ignored!
        fs::write(store.genome_dir().join(".DS_Store"), b"finder-junk").unwrap();
        id
    };

    let running = start_servers(base_cfg(&tmp, true), Arc::new(ServeWindowController))
        .await
        .unwrap();

    let mut events = running.state.events_tx.subscribe();

    // Subscribe before spawning so we never miss the immediate offline-edit trial event.
    let probe_state = running.state.clone();
    let mut probe_rx = probe_state.events_tx.subscribe();
    tokio::spawn(async move {
        while let Ok(ev) = probe_rx.recv().await {
            if ev.event == "trial" {
                let trial_id = ev.data["trialId"].as_str().unwrap().to_string();
                let cand = ev.data["candidate"].as_str().unwrap().to_string();
                let kind = ev.data["kind"].as_str().unwrap().to_string();
                deliver_probe_report(
                    &probe_state,
                    ProbeReport {
                        trial_id,
                        candidate: cand,
                        kind,
                        status: Some("done".into()),
                        visibility_state: Some("visible".into()),
                        ok: true,
                        visible: Some(true),
                        errors: vec![],
                        frames: 120,
                        first_picture_ms: Some(120),
                        elapsed_ms: Some(3120),
                        no_picture_timeout: false,
                        portrait: None,
                    },
                )
                .await;
            } else if ev.event == "status"
                && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
            {
                let req = ev.data["request"].as_str().unwrap_or("");
                let _ =
                    evolutio::wish::deliver_save_answer(&probe_state, req, "nothing", None).await;
            }
        }
    });

    // Connect frame -> watcher detects the offline edit automatically!
    open_page(&running.state, &initial_id);

    let hand_ev = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "hand" {
                break ev;
            }
        }
    })
    .await
    .expect("offline hand edit should be detected once frame connects");

    assert_eq!(hand_ev.data["ok"], serde_json::json!(true));
    {
        let store = running.state.store.lock().unwrap();
        assert_eq!(store.current_life().by, "hand");
        assert!(store.current_life().tree.contains_key("game/offline.txt"));
        assert!(
            !store.current_life().tree.contains_key(".DS_Store"),
            ".DS_Store must be ignored"
        );
    }

    // Touching .DS_Store or backup file `main.js~` must NOT trigger a new hand version.
    let count_before = running.state.store.lock().unwrap().all_lives().len();
    let genome_dir = running.state.store.lock().unwrap().genome_dir();
    fs::write(genome_dir.join(".DS_Store"), b"changed").unwrap();
    fs::write(genome_dir.join("game/main.js~"), b"backup").unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        running.state.store.lock().unwrap().all_lives().len(),
        count_before,
        "dotfiles and editor backups must not create hand lives"
    );

    // Finding 17: A player's own hand edit under core/ MUST set core_modified = true
    // and survive into the next wish's candidate (never overwritten by the built-in core).
    let species_path = genome_dir.join("core/vita/src/species.rs");
    let orig_species = fs::read_to_string(&species_path).unwrap();
    fs::write(
        &species_path,
        format!("{orig_species}\n// my own hand core edit\n"),
    )
    .unwrap();
    let hand_core_ev = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "hand" {
                break ev;
            }
        }
    })
    .await
    .expect("hand core edit should be recorded");
    assert_eq!(hand_core_ev.data["ok"], serde_json::json!(true));
    {
        let store = running.state.store.lock().unwrap();
        assert_eq!(store.current_life().by, "hand");
        assert!(
            store.current_life().core_modified,
            "hand edit under core/ must set core_modified = true (Finding 17)"
        );
        let cand_dir = store.create_candidate_from_current("cand-f17").unwrap();
        let cand_species = fs::read_to_string(cand_dir.join("core/vita/src/species.rs")).unwrap();
        assert!(
            cand_species.contains("my own hand core edit"),
            "next wish candidate must preserve the player's hand edit under core/"
        );
    }

    running.shutdown.cancel();
}

/// Covers Decision D5 (`current` write failure restores files + removes switching.json)
/// and kills L8 mutation `f12` (`materialize_life` failure restores previous genome/ files).
#[test]
fn failed_current_pointer_write_restores_genome_and_clears_switching_marker() {
    // 1. Kills mutation f12: target life has an object that cannot be read -> materialize_life fails
    //    after already writing an earlier file; genome/ MUST be restored to previous version and
    //    switching.json MUST be removed.
    {
        let tmp = TempDir::new().unwrap();
        let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
        let own = store.current_life_id().to_string();
        let mut bad_tree = store.current_life().tree.clone();
        bad_tree.insert(
            "game/aaa_overwritten.js".into(),
            store.put_object(b"BAD").unwrap(),
        );
        bad_tree.insert(
            "game/zzz_missing.js".into(),
            "0000000000000000000000000000000000000000000000000000000000000000".into(),
        );
        let mut bad_life = store.current_life().clone();
        bad_life.id = "life-missing-obj".into();
        bad_life.parent = Some(own.clone());
        bad_life.tree = bad_tree;
        store.append_life(bad_life).unwrap();

        assert!(
            store.set_current_life("life-missing-obj", true).is_err(),
            "switch with missing object must fail"
        );
        assert_eq!(store.current_life_id(), own);
        assert!(
            !store.has_unrecorded_genome_changes(),
            "failed materialize_life MUST restore previous genome/ (kills f12)"
        );
        assert!(
            !store.genome_dir().join("game/aaa_overwritten.js").exists(),
            "partially written file from failed switch must be cleaned up"
        );
        assert!(!tmp.path().join("switching.json").exists());
    }

    // 2. Decision D5: writing `current` fails (L8 `switch_marker_left`) -> restore files & clear marker
    //    so the failed switch never silently takes effect on the next start!
    {
        let tmp = TempDir::new().unwrap();
        let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
        let own = store.current_life_id().to_string();
        let mut new_tree = store.current_life().tree.clone();
        new_tree.insert("game/new_ver.js".into(), store.put_object(b"NEW").unwrap());
        let mut l = store.current_life().clone();
        l.id = "life-new".into();
        l.parent = Some(own.clone());
        l.tree = new_tree;
        store.append_life(l).unwrap();

        fs::remove_file(tmp.path().join("current")).unwrap();
        fs::create_dir(tmp.path().join("current")).unwrap();
        fs::write(tmp.path().join("current/block"), b"x").unwrap();

        assert!(store.set_current_life("life-new", true).is_err());
        assert_eq!(store.current_life_id(), own);
        assert!(
            !store.has_unrecorded_genome_changes(),
            "failed write of `current` must restore previous genome/ files (D5)"
        );
        assert!(
            !tmp.path().join("switching.json").exists(),
            "failed write of `current` must remove switching.json (D5)"
        );
        drop(store);

        fs::remove_dir_all(tmp.path().join("current")).unwrap();
        fs::write(tmp.path().join("current"), &own).unwrap();
        let reopened = Store::open(tmp.path().to_path_buf()).unwrap();
        assert_eq!(
            reopened.current_life_id(),
            own,
            "next start must stay on own version, never switching to failed target"
        );
    }
}

/// A name Evolutio cannot store must not cost the edits beside it, and is not deleted either.
#[test]
fn a_refused_name_never_loses_the_hand_edits_beside_it() {
    let tmp = TempDir::new().unwrap();
    let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
    let life = store.current_life_id().to_string();
    let game = tmp.path().join("genome/game");
    fs::write(game.join("aux.js"), b"// not a name Windows can store").unwrap();
    assert!(!store.has_unrecorded_genome_changes());
    fs::write(game.join("mine.js"), b"// mine").unwrap();
    assert!(store.has_unrecorded_genome_changes());

    let kept = store.preserve_unrecorded_genome_edits().unwrap().unwrap();
    store.set_current_life(&life, true).unwrap();
    assert!(!game.join("mine.js").exists());
    assert!(game.join("aux.js").is_file());
    let mine = store.read_life_file(&kept, "game/mine.js").unwrap();
    assert_eq!(mine.as_deref(), Some(b"// mine".as_slice()));
}

/// The same for names that are no text or contain a backslash, and for a file that cannot be read.
#[cfg(unix)]
#[test]
fn an_awkward_file_never_loses_the_hand_edits_beside_it() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    let odd: [&[u8]; 3] = [b"a\\b.js", b"caf\xe9.js", b"locked.js"];
    for name in odd {
        let tmp = TempDir::new().unwrap();
        let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
        let life = store.current_life_id().to_string();
        let game = tmp.path().join("genome/game");
        let awkward = game.join(std::ffi::OsStr::from_bytes(name));
        // Not every file system can hold such a name.
        if fs::write(&awkward, b"// odd").is_err() {
            continue;
        }
        if name == b"locked.js" {
            fs::set_permissions(&awkward, fs::Permissions::from_mode(0o000)).unwrap();
            if fs::read(&awkward).is_ok() {
                continue; // The administrator can read everything.
            }
        }
        fs::write(game.join("mine.js"), b"// mine").unwrap();
        store.set_current_life(&life, true).unwrap();
        assert!(!game.join("mine.js").exists());
        assert!(awkward.symlink_metadata().is_ok(), "{awkward:?} must stay");
        let kept = store.all_lives().last().unwrap().id.clone();
        let mine = store.read_life_file(&kept, "game/mine.js").unwrap();
        assert_eq!(mine.as_deref(), Some(b"// mine".as_slice()), "{awkward:?}");
    }
}
