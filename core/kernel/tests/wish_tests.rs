use std::fs;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use evolutio::store::{Fate, Limits, MindConfig, MindKind, MindsFile};
use evolutio::vendor::{fetch_vendor_file, validate_exact_package};
use evolutio::wish::{
    ProbeReport, answer_wish, choose_litter, deliver_probe_report, enqueue_wish, stop_wish,
};
use evolutio::{RunMode, ServeWindowController, ServerConfig, start_servers};
use tempfile::TempDir;
use tokio::net::TcpListener;

fn write_script(dir: &TempDir, name: &str, body: &str) -> String {
    let path = dir.path().join(name);
    fs::write(&path, body).unwrap();
    path.to_string_lossy().into_owned()
}

fn configure_command_mind(state: &Arc<evolutio::AppState>, script_path: &str) {
    let store = state.store.lock().unwrap();
    let cfg = MindConfig {
        id: "cmd-test".into(),
        name: "Scripted Mind".into(),
        kind: MindKind::Command,
        base_url: String::new(),
        model: String::new(),
        command: "python3".into(),
        args: vec![script_path.to_string()],
        timeout_secs: 30,
    };
    store
        .save_minds(&MindsFile {
            active: Some("cmd-test".into()),
            minds: vec![cfg],
        })
        .unwrap();
}

fn make_cfg(dir: &TempDir, watchdog: Duration) -> ServerConfig {
    ServerConfig {
        data_dir: dir.path().to_path_buf(),
        mode: RunMode::Serve,
        allow_keychain: false,
        fixed_play_port: None,
        fixed_keeper_port: None,
        vendor_mirror: None,
        trial_timeout: Duration::from_secs(5),
        watchdog_timeout: watchdog,
        enable_watcher: false,
    }
}

#[tokio::test]
async fn wish_fails_clearly_when_no_frame_is_connected() {
    let tmp = TempDir::new().unwrap();
    let script = write_script(
        &tmp,
        "ok.py",
        "import sys; sys.stdin.read(); print('<done title=\"Ok\">Done.</done>')\n",
    );
    let running = start_servers(
        make_cfg(&tmp, Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    configure_command_mind(&running.state, &script);

    let mut rx = running.state.events_tx.subscribe();
    let _wish = enqueue_wish(&running.state, "add stars".into(), 1).await;

    let ev = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let e = rx.recv().await.unwrap();
            if e.event == "failed" {
                break e;
            }
        }
    })
    .await
    .expect("must fail when no frame is connected");

    assert!(
        ev.data["reason"]
            .as_str()
            .unwrap()
            .contains("No game window is connected")
    );
    running.shutdown.cancel();
}

#[tokio::test]
async fn wish_retry_ask_answer_queue_stop_build_seam_and_watchdog() {
    let tmp = TempDir::new().unwrap();
    // Script inspects conversation in stdin to handle multiple scenarios:
    // - "ask-wish": asks a question first, then finishes after receiving <answer>.
    // - "retry-wish": writes broken file first, sees <try failed>, fixes it on round 2.
    // - "build-wish": calls <build/> then finishes.
    // - "broken-frame": edits frame/main.js and finishes.
    // - "slow-wish": sleeps so we can cancel it with stop_wish.
    let script = write_script(
        &tmp,
        "mind.py",
        r#"
import sys, time
prompt = sys.stdin.read()
if "slow-wish" in prompt:
    print("<say>Working slowly...</say>", flush=True)
    time.sleep(10)
    print('<done title="Slow">Done</done>')
elif "ask-wish" in prompt:
    if "<answer>blue</answer>" in prompt:
        print('<write path="game/color.txt">\nblue\n</write>\n<done title="Blue">Made it blue.</done>')
    else:
        print("<ask>What colour?</ask>")
elif "retry-wish" in prompt:
    if "<try failed>" in prompt:
        print('<write path="game/good.txt">\nfixed\n</write>\n<done title="Fixed">Repaired after trial.</done>')
    else:
        print('<write path="game/bad.txt">\nbroken\n</write>\n<done title="Broken">First try.</done>')
elif "build-wish" in prompt:
    if "not available yet" in prompt:
        print('<done title="Noted">Core rebuild is not available yet.</done>')
    else:
        print('<build/>')
elif "broken-frame" in prompt:
    print('<write path="frame/main.js">\n// broken frame\n</write>\n<done title="Broken frame">Changed frame.</done>')
elif "litter-wish" in prompt:
    print('<write path="game/variant.txt">\nvariant\n</write>\n<done title="Variant">A variant.</done>')
else:
    print('<write path="game/note.txt">\nok\n</write>\n<done title="Ok">All good.</done>')
"#,
    );

    let running = start_servers(
        make_cfg(&tmp, Duration::from_millis(600)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    configure_command_mind(&running.state, &script);
    let initial_life = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    running.state.record_frame_alive(Some(&initial_life));

    // Spawn a simulated frame probe responder that fails candidates containing game/bad.txt without game/good.txt.
    let probe_state = running.state.clone();
    tokio::spawn(async move {
        let mut rx = probe_state.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                let trial_id = ev.data["trialId"].as_str().unwrap().to_string();
                let cand = ev.data["candidate"].as_str().unwrap().to_string();
                let kind = ev.data["kind"].as_str().unwrap().to_string();
                let has_bad = {
                    let store = probe_state.store.lock().unwrap();
                    store
                        .read_candidate_file(&cand, "game/bad.txt")
                        .ok()
                        .flatten()
                        .is_some()
                        && store
                            .read_candidate_file(&cand, "game/good.txt")
                            .ok()
                            .flatten()
                            .is_none()
                };
                let report = if has_bad {
                    ProbeReport {
                        trial_id,
                        candidate: cand,
                        kind,
                        ok: false,
                        errors: vec!["ReferenceError: broken".into()],
                        frames: 0,
                        portrait: None,
                    }
                } else {
                    ProbeReport {
                        trial_id,
                        candidate: cand,
                        kind,
                        ok: true,
                        errors: vec![],
                        frames: 180,
                        portrait: Some("data:image/png;base64,iVBORw0KGgo=".into()),
                    }
                };
                deliver_probe_report(&probe_state, report).await;
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();

    // 1. Retry after failure -> repaired & born.
    let w1 = enqueue_wish(&running.state, "retry-wish".into(), 1).await;
    // Queue a second wish ("build-wish") immediately while first runs!
    let w2 = enqueue_wish(&running.state, "build-wish".into(), 1).await;

    let mut born_ids = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while born_ids.len() < 2 {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" {
                born_ids.push(ev.data["wish"].as_str().unwrap().to_string());
            }
        }
    })
    .await
    .expect("both queued wishes should complete");
    assert_eq!(born_ids, vec![w1, w2]);

    // Portrait saved for born life.
    let cur_after_w2 = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    assert!(
        running
            .state
            .store
            .lock()
            .unwrap()
            .load_portrait(&cur_after_w2)
            .unwrap()
            .is_some()
    );

    // 2. Ask & Answer flow.
    let w_ask = enqueue_wish(&running.state, "ask-wish".into(), 1).await;
    let ask_ev = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "ask" {
                break ev;
            }
        }
    })
    .await
    .expect("expected ask event");
    assert_eq!(ask_ev.data["text"], serde_json::json!("What colour?"));
    answer_wish(&running.state, &w_ask, "blue".into())
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w_ask {
                break;
            }
        }
    })
    .await
    .expect("ask wish should be born after answer");

    // 3. Litter of 3 + choose -> 1 born + 2 sibling lives.
    let w_lit = enqueue_wish(&running.state, "litter-wish".into(), 3).await;
    let lit_ev = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "litter" {
                break ev;
            }
        }
    })
    .await
    .expect("expected litter event");
    let cands = lit_ev.data["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 3);
    let chosen = cands[1]["id"].as_str().unwrap().to_string();
    choose_litter(&running.state, &w_lit, chosen).await.unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w_lit {
                break;
            }
        }
    })
    .await
    .expect("chosen litter candidate should be born");

    {
        let store = running.state.store.lock().unwrap();
        let siblings: Vec<_> = store
            .all_lives()
            .iter()
            .filter(|l| l.fate == Fate::Sibling && l.litter.as_deref() == Some(w_lit.as_str()))
            .collect();
        assert_eq!(
            siblings.len(),
            2,
            "unchosen litter members must be recorded as sibling"
        );
    }

    // 4. Stop an active slow wish.
    let w_slow = enqueue_wish(&running.state, "slow-wish".into(), 1).await;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "say" {
                break;
            }
        }
    })
    .await
    .expect("slow wish started");
    assert!(stop_wish(&running.state, &w_slow).await);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "failed" && ev.data["wish"] == w_slow {
                break;
            }
        }
    })
    .await
    .expect("stopped wish should emit failed");

    // 5. Broken frame watchdog rolls back automatically when no /api/alive arrives for new life.
    let life_before_broken_frame = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    let w_bf = enqueue_wish(&running.state, "broken-frame".into(), 1).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w_bf {
                assert_eq!(ev.data["reloadFrame"], serde_json::json!(true));
                break;
            }
        }
    })
    .await
    .expect("broken-frame born");

    // Do NOT send /api/alive for the new life; watchdog (600ms) must roll back!
    let ret_ev = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "returned" {
                break ev;
            }
        }
    })
    .await
    .expect("watchdog must emit returned");
    assert_eq!(
        ret_ev.data["life"],
        serde_json::json!(life_before_broken_frame)
    );
    assert_eq!(
        running.state.store.lock().unwrap().current_life_id(),
        life_before_broken_frame
    );

    running.shutdown.cancel();
}

#[tokio::test]
async fn vendor_enforces_exact_version_and_fetches_from_mirror() {
    assert!(validate_exact_package("three@0.170.0").is_ok());
    assert!(validate_exact_package("@scope/pkg@1.2.3-beta.1").is_ok());
    assert!(validate_exact_package("three").is_err());
    assert!(validate_exact_package("three@^0.170.0").is_err());
    assert!(validate_exact_package("three@latest").is_err());
    assert!(validate_exact_package("../evil@1.0.0").is_err());

    let app = Router::new().route(
        "/npm/demo@1.0.0/dist/demo.js",
        get(|| async { "export const demo = 42;" }),
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let tmp = TempDir::new().unwrap();
    let client = reqwest::Client::new();
    let mirror = format!("http://127.0.0.1:{port}/npm");
    let n = fetch_vendor_file(
        &client,
        &mirror,
        tmp.path(),
        "demo@1.0.0",
        "dist/demo.js",
        "game/vendor/demo.js",
    )
    .await
    .unwrap();
    assert_eq!(n, "export const demo = 42;".len());
    assert_eq!(
        fs::read_to_string(tmp.path().join("game/vendor/demo.js")).unwrap(),
        "export const demo = 42;"
    );

    // Traversal destination rejected.
    assert!(
        fetch_vendor_file(
            &client,
            &mirror,
            tmp.path(),
            "demo@1.0.0",
            "dist/demo.js",
            "../outside.js",
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn limits_block_game_started_wishes_and_excessive_ask_calls() {
    let tmp = TempDir::new().unwrap();
    let running = start_servers(
        make_cfg(&tmp, Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();

    // Set strict limits: game_wishes_per_hour = 0, ask_per_hour = 1, ask_max_chars = 20.
    running
        .state
        .store
        .lock()
        .unwrap()
        .save_limits(&Limits {
            rounds_per_wish: 24,
            game_wishes_per_hour: 0,
            ask_per_hour: 1,
            ask_max_chars: 20,
        })
        .unwrap();

    let script = write_script(
        &tmp,
        "echo.py",
        "import sys; sys.stdin.read(); print('hi')\n",
    );
    configure_command_mind(&running.state, &script);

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

    // Game-started wish blocked by default (0/hr).
    let r = client
        .post(format!("{base}/api/wish"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .json(&serde_json::json!({"text": "auto", "fromGame": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 429);

    // Oversized ask rejected.
    let r = client
        .post(format!("{base}/api/ask"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .json(&serde_json::json!({"prompt": "this prompt is definitely longer than 20 characters"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);

    // First small ask succeeds, second hits 1/hr limit.
    let r1 = client
        .post(format!("{base}/api/ask"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .json(&serde_json::json!({"prompt": "short"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), 200);
    assert_eq!(r1.text().await.unwrap().trim(), "hi");

    let r2 = client
        .post(format!("{base}/api/ask"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .json(&serde_json::json!({"prompt": "short"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), 429);

    running.shutdown.cancel();
}
