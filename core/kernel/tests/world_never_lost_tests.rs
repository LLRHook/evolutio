use std::fs;
#[cfg(target_os = "linux")]
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use evolutio::minds::StreamLimits;
use evolutio::security::KEEPER_TOKEN_HEADER;
use evolutio::store::{MindConfig, MindKind, MindsFile, Store};
use evolutio::wish::{ProbeReport, deliver_probe_report, enqueue_wish};
use evolutio::{RunMode, ServeWindowController, ServerConfig, start_servers};
use reqwest::header::{COOKIE, ORIGIN};
use tempfile::TempDir;

/// A game page is open: it has sent a heartbeat and keeps its event stream. With only the heartbeat
/// it would count as gone after 2.5 s, which a slow computer takes to get here.
fn open_page(state: &evolutio::AppState, life: &str) {
    state.record_frame_alive(Some(life));
    state
        .sse_clients
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

fn test_cfg(dir: &TempDir) -> ServerConfig {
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
        enable_watcher: false,
    }
}

async fn play_cookie(client: &reqwest::Client, auth_url: &str) -> String {
    let resp = client.get(auth_url).send().await.expect("auth request");
    resp.headers()
        .get("set-cookie")
        .expect("set-cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string()
}

fn ok_probe(trial_id: String, cand: String, kind: String) -> ProbeReport {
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
        first_picture_ms: Some(100),
        elapsed_ms: Some(3100),
        no_picture_timeout: false,
        portrait: None,
    }
}

#[tokio::test]
async fn fresh_flag_previous_save_truthful_load_error_and_held_wish_persist_across_restart() {
    let dir = TempDir::new().unwrap();
    let srv = start_servers(test_cfg(&dir), Arc::new(ServeWindowController))
        .await
        .unwrap();

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let cookie = play_cookie(&client, &srv.play_url).await;
    let base = format!("http://127.0.0.1:{}", srv.play_addr.port());

    // 1. Fresh is true when there is 1 life and no save; GET /api/save returns 204.
    let st: serde_json::Value = client
        .get(format!("{base}/api/status"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st["fresh"], serde_json::json!(true));
    assert!(st["saveError"].is_null());
    let life_id = st["life"].as_str().unwrap().to_string();

    let empty_save = client
        .get(format!("{base}/api/save"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(empty_save.status(), 204);

    // 2. Save V1 then V2 -> fresh becomes false, latest is V2, previous is V1; duplicate V2 preserves V1.
    for payload in ["WORLD-V1", "WORLD-V2", "WORLD-V2"] {
        let r = client
            .put(format!("{base}/api/save?life={life_id}"))
            .header(COOKIE, &cookie)
            .header(ORIGIN, &base)
            .body(payload)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 204);
    }

    let st2: serde_json::Value = client
        .get(format!("{base}/api/status"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st2["fresh"], serde_json::json!(false));

    let latest = client
        .get(format!("{base}/api/save"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(latest.status(), 200);
    assert_eq!(latest.text().await.unwrap(), "WORLD-V2");

    let prev = client
        .get(format!("{base}/api/save?which=previous"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(prev.status(), 200);
    assert_eq!(prev.text().await.unwrap(), "WORLD-V1");

    // 3. Truthful load error: make latest.bin unreadable (replace with directory -> EISDIR on fs::read).
    // GET /api/save MUST return 500 (never 204 "no save"!), while ?which=previous still returns V1!
    let latest_path = dir.path().join("saves").join(&life_id).join("latest.bin");
    fs::remove_file(&latest_path).unwrap();
    fs::create_dir(&latest_path).unwrap();

    let err_save = client
        .get(format!("{base}/api/save"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(
        err_save.status(),
        500,
        "unreadable existing save MUST return 500, never 204"
    );
    let err_body = err_save.text().await.unwrap();
    assert!(!err_body.contains(&dir.path().to_string_lossy().to_string()));

    let prev_still_ok = client
        .get(format!("{base}/api/save?which=previous"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(prev_still_ok.status(), 200);
    assert_eq!(prev_still_ok.text().await.unwrap(), "WORLD-V1");
    fs::remove_dir(&latest_path).unwrap();

    // 4. Held wish persists across restart via GET/PUT/DELETE /api/held-wish.
    let no_hw = client
        .get(format!("{base}/api/held-wish"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(no_hw.status(), 204);

    let put_hw = client
        .put(format!("{base}/api/held-wish"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &base)
        .json(&serde_json::json!({ "text": "grow bioluminescent kelp", "litter": 3 }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_hw.status(), 200);

    srv.shutdown.cancel();
    drop(srv);
    tokio::time::sleep(Duration::from_millis(120)).await;

    let srv2 = start_servers(test_cfg(&dir), Arc::new(ServeWindowController))
        .await
        .unwrap();
    let cookie2 = play_cookie(&client, &srv2.play_url).await;
    let base2 = format!("http://127.0.0.1:{}", srv2.play_addr.port());

    let got_hw: serde_json::Value = client
        .get(format!("{base2}/api/held-wish"))
        .header(COOKIE, &cookie2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(got_hw["text"], "grow bioluminescent kelp");
    assert_eq!(got_hw["litter"], 3);

    let del_hw = client
        .delete(format!("{base2}/api/held-wish"))
        .header(COOKIE, &cookie2)
        .header(ORIGIN, &base2)
        .send()
        .await
        .unwrap();
    assert_eq!(del_hw.status(), 204);
    assert_eq!(
        client
            .get(format!("{base2}/api/held-wish"))
            .header(COOKIE, &cookie2)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );

    srv2.shutdown.cancel();
}

#[tokio::test]
async fn spaced_world_moments_respect_budget_and_recovery_keeps_replaced_moment() {
    let dir = TempDir::new().unwrap();
    {
        let mut store = Store::open(dir.path().to_path_buf()).unwrap();
        // Fixed tight budget of 20 KiB so pruning is proven deterministically.
        store.set_moments_max_bytes(20 * 1024);
        let life = store.current_life_id().to_string();

        let base_t: u64 = 1_700_000_000_000;
        let min = 60_000u64;
        let hr = 3_600_000u64;
        let day = 86_400_000u64;

        // Write 12 spaced checkpoints across 10 days (4 KiB each = 48 KiB total -> must prune <= 20 KiB).
        let offsets = [
            0,
            2 * day,
            5 * day,
            8 * day,
            9 * day,
            9 * day + 20 * hr,
            9 * day + 22 * hr,
            9 * day + 23 * hr,
            9 * day + 23 * hr + 30 * min,
            9 * day + 23 * hr + 45 * min,
            9 * day + 23 * hr + 56 * min,
        ];
        for (idx, off) in offsets.iter().enumerate() {
            let mut buf = vec![(idx as u8).wrapping_add(1); 4 * 1024];
            let label = format!("MOMENT-{idx:02}");
            buf[..label.len()].copy_from_slice(label.as_bytes());
            store
                .save_world_state_at(&life, &buf, base_t + *off)
                .unwrap();
        }

        let moments = store.list_world_moments();
        let total_bytes: u64 = moments.iter().map(|m| m.size_bytes).sum();
        assert!(
            total_bytes <= 20 * 1024,
            "moments total bytes {total_bytes} exceeded fixed budget 20 KiB"
        );
        assert!(moments.len() >= 2, "must retain multiple spaced moments");
    }

    // Boot server and restore an older moment via Keeper Recovery API; verify replaced moment is kept!
    let srv = start_servers(test_cfg(&dir), Arc::new(ServeWindowController))
        .await
        .unwrap();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let cookie = play_cookie(&client, &srv.play_url).await;
    let play_base = format!("http://127.0.0.1:{}", srv.play_addr.port());
    let keeper_origin = format!("http://localhost:{}", srv.keeper_addr.port());
    let token = srv.state.keeper_guard.keeper_api_token();

    // Save a distinct current live state before restoring an earlier moment.
    let life_id = srv
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    client
        .put(format!("{play_base}/api/save?life={life_id}"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &play_base)
        .body("CURRENT-LIVE-BEFORE-RECOVERY")
        .send()
        .await
        .unwrap();

    let rec: serde_json::Value = client
        .get(format!("{keeper_origin}/api/recovery"))
        .header(KEEPER_TOKEN_HEADER, token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let moments = rec["moments"].as_array().unwrap();
    assert!(!moments.is_empty());
    let oldest = moments.last().unwrap();
    assert!(oldest["ageSecs"].is_u64());
    let oldest_id = oldest["id"].as_str().unwrap().to_string();

    let restore: serde_json::Value = client
        .post(format!("{keeper_origin}/api/recovery/restore-moment"))
        .header(ORIGIN, &keeper_origin)
        .header(KEEPER_TOKEN_HEADER, token)
        .json(&serde_json::json!({ "moment": oldest_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(restore["ok"], serde_json::json!(true));
    let replaced_id = restore["replacedMoment"]
        .as_str()
        .expect("replaced moment must be kept")
        .to_string();

    // Restored bytes are now live on GET /api/save.
    let live_after = client
        .get(format!("{play_base}/api/save"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(live_after.starts_with(b"MOMENT-"));

    // Bring back the replaced moment -> CURRENT-LIVE-BEFORE-RECOVERY returns intact!
    let restore_back: serde_json::Value = client
        .post(format!("{keeper_origin}/api/recovery/restore-moment"))
        .header(ORIGIN, &keeper_origin)
        .header(KEEPER_TOKEN_HEADER, token)
        .json(&serde_json::json!({ "moment": replaced_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(restore_back["ok"], serde_json::json!(true));
    let live_restored_back = client
        .get(format!("{play_base}/api/save"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(live_restored_back, "CURRENT-LIVE-BEFORE-RECOVERY");

    srv.shutdown.cancel();
}

#[tokio::test]
async fn birth_holds_on_refused_save_silent_game_and_survives_restart() {
    let dir = TempDir::new().unwrap();
    let script_path = dir.path().join("mind.py");
    fs::write(
        &script_path,
        "import sys; sys.stdin.read(); print('<write path=\"game/v.js\">\\nexport const v = 2;\\n</write>\\n<done title=\"Held Birth\">Version 2.</done>')\n",
    )
    .unwrap();

    // --- Case 1: Save refused via POST /api/save/answer { result: "failed" } -> save-held -> retry succeeds! ---
    {
        let srv = start_servers(test_cfg(&dir), Arc::new(ServeWindowController))
            .await
            .unwrap();
        {
            let store = srv.state.store.lock().unwrap();
            store
                .save_minds(&MindsFile {
                    active: Some("m".into()),
                    minds: vec![MindConfig {
                        id: "m".into(),
                        name: "Mind".into(),
                        kind: MindKind::Command,
                        base_url: String::new(),
                        model: String::new(),
                        command: "python3".into(),
                        args: vec![script_path.to_string_lossy().into_owned()],
                        timeout_secs: 0,
                    }],
                })
                .unwrap();
        }
        let life0 = srv
            .state
            .store
            .lock()
            .unwrap()
            .current_life_id()
            .to_string();
        open_page(&srv.state, &life0);

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let cookie = play_cookie(&client, &srv.play_url).await;
        let base = format!("http://127.0.0.1:{}", srv.play_addr.port());

        let allow_save = Arc::new(AtomicBool::new(false));
        let allow_c = allow_save.clone();
        let ps = srv.state.clone();
        let base_c = base.clone();
        let cookie_c = cookie.clone();
        let life0_c = life0.clone();
        let responder1 = tokio::spawn(async move {
            let mut rx = ps.events_tx.subscribe();
            let http = reqwest::Client::new();
            while let Ok(ev) = rx.recv().await {
                if ev.event == "trial" {
                    deliver_probe_report(
                        &ps,
                        ok_probe(
                            ev.data["trialId"].as_str().unwrap().into(),
                            ev.data["candidate"].as_str().unwrap().into(),
                            ev.data["kind"].as_str().unwrap().into(),
                        ),
                    )
                    .await;
                } else if ev.event == "status"
                    && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
                {
                    let req_id = ev.data["request"].as_str().unwrap_or("").to_string();
                    if allow_c.load(Ordering::SeqCst) {
                        let _ = http
                            .put(format!("{base_c}/api/save?life={life0_c}&request={req_id}"))
                            .header(COOKIE, &cookie_c)
                            .header(ORIGIN, &base_c)
                            .body("FRESH-BIRTH-SAVE-1")
                            .send()
                            .await;
                    } else {
                        let _ = http
                            .post(format!("{base_c}/api/save/answer"))
                            .header(COOKIE, &cookie_c)
                            .header(ORIGIN, &base_c)
                            .json(&serde_json::json!({
                                "request": req_id,
                                "result": "failed",
                                "reason": "The game refused to save before switching."
                            }))
                            .send()
                            .await;
                    }
                }
            }
        });

        let mut events = srv.state.events_tx.subscribe();
        let w1 = enqueue_wish(&srv.state, "evolve once".into(), 1).await;

        // Wait until status hits `phase: "save-held"`.
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let ev = events.recv().await.unwrap();
                if ev.event == "status" && ev.data["phase"] == "save-held" {
                    assert!(
                        ev.data["reason"]
                            .as_str()
                            .unwrap()
                            .contains("refused to save")
                    );
                    break;
                }
            }
        })
        .await
        .expect("birth must enter save-held on failed save answer");

        // Current life MUST NOT have changed yet!
        let st: serde_json::Value = client
            .get(format!("{base}/api/status"))
            .header(COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(st["life"], life0);
        assert_eq!(st["wish"]["phase"], "save-held");

        // Retry with saving allowed -> birth completes and records a birth moment!
        allow_save.store(true, Ordering::SeqCst);
        let retry_res = client
            .post(format!("{base}/api/birth"))
            .header(COOKIE, &cookie)
            .header(ORIGIN, &base)
            .json(&serde_json::json!({ "action": "retry" }))
            .send()
            .await
            .unwrap();
        assert_eq!(retry_res.status(), 200);

        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let ev = events.recv().await.unwrap();
                if ev.event == "born" && ev.data["wish"] == w1 {
                    break;
                }
            }
        })
        .await
        .expect("retry birth must succeed once save succeeds");

        let moments = srv.state.store.lock().unwrap().list_world_moments();
        assert!(
            moments.iter().any(|m| m.kind == "birth"),
            "successful birth must record a birth moment"
        );
        responder1.abort();
        srv.shutdown.cancel();
        drop(srv);
        tokio::time::sleep(Duration::from_millis(120)).await;
    }

    // --- Case 2: Game NEVER answers save request -> save-held -> RESTART server -> still save-held -> proceed! ---
    let mut cfg2 = test_cfg(&dir);
    cfg2.trial_timeout = Duration::from_secs(5);
    unsafe {
        std::env::set_var("EVOLUTIO_BIRTH_SAVE_TIMEOUT_SECS", "1");
    }
    let parent_before_silent;
    {
        let srv = start_servers(cfg2, Arc::new(ServeWindowController))
            .await
            .unwrap();
        parent_before_silent = srv
            .state
            .store
            .lock()
            .unwrap()
            .current_life_id()
            .to_string();
        open_page(&srv.state, &parent_before_silent);

        // Responder answers trials ONLY — NEVER answers saveRequest (silent game)!
        let ps = srv.state.clone();
        let responder2 = tokio::spawn(async move {
            let mut rx = ps.events_tx.subscribe();
            while let Ok(ev) = rx.recv().await {
                if ev.event == "trial" {
                    deliver_probe_report(
                        &ps,
                        ok_probe(
                            ev.data["trialId"].as_str().unwrap().into(),
                            ev.data["candidate"].as_str().unwrap().into(),
                            ev.data["kind"].as_str().unwrap().into(),
                        ),
                    )
                    .await;
                }
            }
        });

        let mut events = srv.state.events_tx.subscribe();
        let _w2 = enqueue_wish(&srv.state, "silent save wish".into(), 1).await;
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let ev = events.recv().await.unwrap();
                if ev.event == "status" && ev.data["phase"] == "save-held" {
                    break;
                }
            }
        })
        .await
        .expect("silent game must hold birth in save-held");

        assert_eq!(
            srv.state.store.lock().unwrap().current_life_id(),
            parent_before_silent
        );
        // Shut down cleanly WHILE birth is held!
        responder2.abort();
        srv.shutdown.cancel();
        drop(srv);
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    unsafe {
        std::env::remove_var("EVOLUTIO_BIRTH_SAVE_TIMEOUT_SECS");
    }

    // Restart server on the same data dir: birth MUST STILL be held!
    let srv_after = start_servers(test_cfg(&dir), Arc::new(ServeWindowController))
        .await
        .unwrap();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let cookie = play_cookie(&client, &srv_after.play_url).await;
    let base = format!("http://127.0.0.1:{}", srv_after.play_addr.port());

    let st_after: serde_json::Value = client
        .get(format!("{base}/api/status"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st_after["life"], parent_before_silent);
    assert_eq!(
        st_after["wish"]["phase"], "save-held",
        "held birth must survive server restart"
    );

    // Player explicitly chooses `proceed` -> birth completes!
    let mut events = srv_after.state.events_tx.subscribe();
    let proc_res = client
        .post(format!("{base}/api/birth"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &base)
        .json(&serde_json::json!({ "action": "proceed" }))
        .send()
        .await
        .unwrap();
    assert_eq!(proc_res.status(), 200);

    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" {
                break;
            }
        }
    })
    .await
    .expect("proceed after restart must complete held birth");

    assert_ne!(
        srv_after.state.store.lock().unwrap().current_life_id(),
        parent_before_silent
    );
    assert!(
        !dir.path().join("held_birth.json").exists(),
        "held_birth.json must be cleared after birth completes"
    );
    srv_after.shutdown.cancel();
}

/// Real full-disk test (S5) using a tiny private unprivileged tmpfs mount (`unshare -Ur -m`).
#[cfg(target_os = "linux")]
#[test]
fn real_full_disk_private_mount_reports_plain_sentence_without_paths() {
    let bin = env!("CARGO_BIN_EXE_evolutio");
    let helper = TempDir::new().unwrap();
    let script = helper.path().join("full_disk_check.py");
    fs::write(
        &script,
        r#"
import json, os, subprocess, sys, time, urllib.request, urllib.error

bin_path = sys.argv[1]
mount_dir = sys.argv[2]
data_dir = os.path.join(mount_dir, "data")
os.makedirs(data_dir, exist_ok=True)

env = dict(os.environ)
env["EVOLUTIO_NO_KEYCHAIN"] = "1"
env["RUST_LOG"] = "warn"
proc = subprocess.Popen([bin_path, "serve", "--data", data_dir], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
play_url = ""
try:
    t0 = time.time()
    while time.time() - t0 < 15:
        line = proc.stdout.readline()
        if line.startswith("Play:"):
            play_url = line.split("Play:", 1)[1].strip()
            break
    assert play_url, "did not get Play URL"

    # Exchange single-use token for HttpOnly cookie.
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, req, fp, code, msg, headers, newurl):
            return None
    opener = urllib.request.build_opener(NoRedirect)
    try:
        opener.open(play_url)
    except urllib.error.HTTPError as e:
        cookie = e.headers.get("Set-Cookie", "").split(";")[0]
    assert cookie, "missing cookie"
    base = play_url.split("/_auth")[0]

    def req(method, path, body=None, content_type=None):
        headers = {"Cookie": cookie, "Origin": base}
        if content_type:
            headers["Content-Type"] = content_type
        r = urllib.request.Request(base + path, data=body, headers=headers, method=method)
        try:
            with urllib.request.urlopen(r) as resp:
                return resp.status, resp.read().decode("utf-8", "replace")
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode("utf-8", "replace")

    code, body = req("GET", "/api/status")
    assert code == 200
    st = json.loads(body)
    life = st["life"]

    # Fill the private tmpfs completely (unbuffered so close() cannot raise ENOSPC) so the kernel returns real ENOSPC!
    filler = os.path.join(mount_dir, "fill.bin")
    fd = os.open(filler, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        chunk = b"X" * 65536
        while True:
            try:
                os.write(fd, chunk)
            except OSError:
                break
        while True:
            try:
                os.write(fd, b"X" * 4096)
            except OSError:
                break
    finally:
        os.close(fd)

    # 1. PUT /api/save on real full disk -> plain sentence, NO paths, reported in /api/status saveError!
    code, err_text = req("PUT", f"/api/save?life={life}", b"S" * 16384, "application/octet-stream")
    assert code in (500, 507), f"expected 507/500 on full disk, got {code}: {err_text}"
    assert "disk is full" in err_text.lower(), f"expected plain disk-full message, got: {err_text}"
    assert mount_dir not in err_text and "/saves/" not in err_text and "nursery" not in err_text, f"leaked path in error: {err_text}"

    code, body = req("GET", "/api/status")
    st_full = json.loads(body)
    assert st_full["saveError"] and "disk is full" in st_full["saveError"].lower(), f"saveError missing in status: {st_full}"
    assert mount_dir not in st_full["saveError"]

    # 2. Free space -> PUT /api/save succeeds and clears saveError!
    os.remove(filler)
    code, _ = req("PUT", f"/api/save?life={life}", b"RECOVERED-WORLD", "application/octet-stream")
    assert code == 204, f"expected 204 after freeing space, got {code}"
    code, body = req("GET", "/api/status")
    assert json.loads(body)["saveError"] is None, "saveError should clear after successful save"
    print("FULL_DISK_PRIVATE_MOUNT_OK")
finally:
    proc.terminate()
    try:
        proc.wait(timeout=3)
    except Exception:
        proc.kill()
"#,
    )
    .unwrap();

    // Private 32 MiB tmpfs mount inside an unprivileged user+mount namespace (zero sudo, zero host impact).
    let sh = format!(
        "M=$(mktemp -d) && mount -t tmpfs -o size=32m tmpfs \"$M\" && python3 {script:?} {bin:?} \"$M\"; RC=$?; umount \"$M\" 2>/dev/null || true; rmdir \"$M\" 2>/dev/null || true; exit $RC"
    );
    let out = Command::new("unshare")
        .args(["-Ur", "-m", "bash", "-c", &sh])
        .output()
        .expect("spawn unshare private tmpfs test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("FULL_DISK_PRIVATE_MOUNT_OK"),
        "private full-disk mount test failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
}

#[tokio::test]
async fn round2_world_safety_epoch_hand_edit_checkpoints_watchdog_disk_err_queue_and_switch() {
    use evolutio::wish::{
        ProbeReport, deliver_birth_decision, deliver_probe_report, deliver_save_answer,
    };
    #[cfg(unix)]
    use evolutio::wish::{arm_frame_watchdog, enqueue_wish};

    // 1. Finding 8: Restoring a moment bumps saveEpoch and refuses stale outgoing PUT /api/save with 409.
    {
        let dir = TempDir::new().unwrap();
        let srv = start_servers(test_cfg(&dir), Arc::new(ServeWindowController))
            .await
            .unwrap();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let play_base = format!("http://127.0.0.1:{}", srv.play_addr.port());
        let cookie = play_cookie(&client, &srv.play_url).await;
        let keeper_origin = format!("http://localhost:{}", srv.keeper_addr.port());
        let token = srv.state.keeper_guard.keeper_api_token();
        let life_id = srv
            .state
            .store
            .lock()
            .unwrap()
            .current_life_id()
            .to_string();

        // Save moment 1 (epoch 1) and later world (epoch 1).
        let put1 = client
            .put(format!("{play_base}/api/save?life={life_id}&epoch=1"))
            .header(COOKIE, &cookie)
            .header(ORIGIN, &play_base)
            .body(b"EARLY-MOMENT-2-CREATURES".to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(put1.status(), 204);
        let mom_id = srv.state.store.lock().unwrap().list_world_moments()[0]
            .id
            .clone();

        let put2 = client
            .put(format!("{play_base}/api/save?life={life_id}&epoch=1"))
            .header(COOKIE, &cookie)
            .header(ORIGIN, &play_base)
            .body(b"LATER-WORLD-80-CREATURES".to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(put2.status(), 204);

        // Restore early moment -> bumps saveEpoch to 2.
        let restore: serde_json::Value = client
            .post(format!("{keeper_origin}/api/recovery/restore-moment"))
            .header(ORIGIN, &keeper_origin)
            .header(KEEPER_TOKEN_HEADER, token)
            .json(&serde_json::json!({ "moment": mom_id }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(restore["ok"], serde_json::json!(true));
        let new_epoch = restore["saveEpoch"].as_u64().unwrap();
        assert!(new_epoch >= 2);

        // Outgoing page still on epoch 1 tries to save -> refused with 409 Conflict!
        let stale_put = client
            .put(format!("{play_base}/api/save?life={life_id}&epoch=1"))
            .header(COOKIE, &cookie)
            .header(ORIGIN, &play_base)
            .body(b"OUTGOING-OVERWRITE-ATTEMPT".to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(stale_put.status(), 409);

        // Restored moment is intact on disk, and GET /api/save reports the new epoch header!
        let got = client
            .get(format!("{play_base}/api/save"))
            .header(COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(got.status(), 200);
        assert_eq!(
            got.headers()
                .get("x-evolutio-save-epoch")
                .unwrap()
                .to_str()
                .unwrap(),
            new_epoch.to_string()
        );
        assert_eq!(got.text().await.unwrap(), "EARLY-MOMENT-2-CREATURES");

        // New page saving at new_epoch succeeds!
        let fresh_put = client
            .put(format!(
                "{play_base}/api/save?life={life_id}&epoch={new_epoch}"
            ))
            .header(COOKIE, &cookie)
            .header(ORIGIN, &play_base)
            .body(b"NEW-WORLD-AFTER-RESTORE".to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(fresh_put.status(), 204);
        srv.shutdown.cancel();
    }

    // 2. Finding 13: 64 births in one hour must NOT evict day-old and week-old checkpoints.
    {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        let id = store.current_life_id().to_string();
        let (h, d, now) = (3_600_000u64, 86_400_000u64, 1_800_000_000_000u64);
        for age in [7 * d + h, 26 * h, 2 * h] {
            store
                .save_world_state_at(&id, format!("CKPT-{age}").as_bytes(), now - age)
                .unwrap();
        }
        for i in 0..64u64 {
            store
                .record_world_moment_at(
                    &id,
                    "birth",
                    format!("B{i}").as_bytes(),
                    now - 3_000_000 + i * 30_000,
                )
                .unwrap();
        }
        let moments = store.list_world_moments();
        let ckpts = moments.iter().filter(|m| m.kind == "checkpoint").count();
        assert_eq!(ckpts, 3, "all 3 spaced checkpoints must survive 64 births");
    }

    // 3. Finding 19: Simulated mid-switch SIGKILL (switching.json + mixed genome/) finishes cleanly on Store::open.
    {
        let dir = TempDir::new().unwrap();
        let (life_b_id, expected_b) = {
            let mut store = Store::open(dir.path().to_path_buf()).unwrap();
            let cur = store.current_life().clone();
            let mut tree_b = cur.tree.clone();
            let sha_b = store
                .put_object(b"export const versionB = true;\n")
                .unwrap();
            tree_b.insert("game/v_b.js".into(), sha_b);
            let b_id = "life-switch-target".to_string();
            store
                .append_life(evolutio::store::Life {
                    id: b_id.clone(),
                    parent: Some(cur.id.clone()),
                    wish: "switch".into(),
                    title: "Version B".into(),
                    note: String::new(),
                    by: "test".into(),
                    at: evolutio::store::now_iso8601(),
                    tree: tree_b,
                    fate: evolutio::store::Fate::Born,
                    litter: None,
                    core_modified: false,
                    custom_core_id: None,
                })
                .unwrap();
            // Simulate SIGKILL right after writing switching.json and partially writing genome/.
            store.write_switching_marker(&b_id, true);
            fs::write(store.genome_dir().join("game/mixed_half.js"), b"half").unwrap();
            (b_id, b"export const versionB = true;\n".to_vec())
        };

        let reopened = Store::open(dir.path().to_path_buf()).unwrap();
        assert_eq!(reopened.current_life_id(), life_b_id);
        assert!(
            !reopened.has_unrecorded_genome_changes(),
            "reopened store must finish mid-switch cleanly before watcher starts"
        );
        assert!(!reopened.genome_dir().join("game/mixed_half.js").exists());
        assert_eq!(
            fs::read(reopened.genome_dir().join("game/v_b.js")).unwrap(),
            expected_b
        );
    }

    // 4. Finding 9: Hand edits hold the birth when the running game cannot save.
    {
        let dir = TempDir::new().unwrap();
        let mut cfg = test_cfg(&dir);
        cfg.enable_watcher = true;
        let srv = start_servers(cfg, Arc::new(ServeWindowController))
            .await
            .unwrap();
        let (own_id, gd) = {
            let st = srv.state.store.lock().unwrap();
            let id = st.current_life_id().to_string();
            st.save_world_state(&id, b"HAND-WORLD").unwrap();
            (id, st.genome_dir())
        };
        let ps = srv.state.clone();
        tokio::spawn(async move {
            let mut rx = ps.events_tx.subscribe();
            while let Ok(ev) = rx.recv().await {
                if ev.event == "trial" {
                    deliver_probe_report(
                        &ps,
                        ProbeReport {
                            trial_id: ev.data["trialId"].as_str().unwrap().into(),
                            candidate: ev.data["candidate"].as_str().unwrap().into(),
                            kind: ev.data["kind"].as_str().unwrap().into(),
                            status: Some("done".into()),
                            visibility_state: Some("visible".into()),
                            ok: true,
                            visible: Some(true),
                            errors: vec![],
                            frames: 180,
                            first_picture_ms: Some(100),
                            elapsed_ms: Some(3100),
                            no_picture_timeout: false,
                            portrait: None,
                        },
                    )
                    .await;
                } else if ev.data.get("saveRequest") == Some(&serde_json::json!(true)) {
                    let req = ev.data["request"].as_str().unwrap_or("");
                    let _ =
                        deliver_save_answer(&ps, req, "failed", Some("save refused".into())).await;
                }
            }
        });
        open_page(&srv.state, &own_id);
        tokio::time::sleep(Duration::from_millis(1300)).await;
        fs::write(gd.join("game/hand_test.js"), "export const h = 1;\n").unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
        {
            let st = srv.state.store.lock().unwrap();
            assert_eq!(
                st.current_life_id(),
                own_id,
                "hand edit must NOT switch when save failed"
            );
            assert!(
                st.load_held_birth().is_some(),
                "hand edit must hold birth on failed save"
            );
        }
        deliver_birth_decision(&srv.state, "proceed").await.unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_ne!(srv.state.store.lock().unwrap().current_life_id(), own_id);
        srv.shutdown.cancel();
    }

    // 5. Finding 14 & 15 & 16: watchdog failure keeps pending_watchdog; commit disk error keeps held_birth + last_failed_attempt; queued wish runs after held birth.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        // 14: Watchdog rollback failure preserves pending_watchdog.json.
        let dir = TempDir::new().unwrap();
        let mut cfg = test_cfg(&dir);
        cfg.watchdog_timeout = Duration::from_millis(400);
        let srv = start_servers(cfg, Arc::new(ServeWindowController))
            .await
            .unwrap();
        let (old_id, gd) = {
            let mut st = srv.state.store.lock().unwrap();
            let cur = st.current_life().clone();
            let mut tree = cur.tree.clone();
            let sha = st.put_object(b"BROKEN").unwrap();
            tree.insert("frame/coil.js".into(), sha);
            st.append_life(evolutio::store::Life {
                id: "life-bad-wd".into(),
                parent: Some(cur.id.clone()),
                tree,
                title: "bad".into(),
                ..cur.clone()
            })
            .unwrap();
            st.set_current_life("life-bad-wd", true).unwrap();
            st.save_pending_watchdog(&evolutio::store::PendingWatchdog {
                new_life: "life-bad-wd".into(),
                previous_life: cur.id.clone(),
            })
            .unwrap();
            (cur.id, st.genome_dir())
        };
        fs::set_permissions(gd.join("frame"), fs::Permissions::from_mode(0o555)).unwrap();
        arm_frame_watchdog(srv.state.clone(), "life-bad-wd".into(), old_id.clone());
        tokio::time::sleep(Duration::from_millis(900)).await;
        fs::set_permissions(gd.join("frame"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            srv.state
                .store
                .lock()
                .unwrap()
                .load_pending_watchdog()
                .is_some(),
            "pending_watchdog must stay on disk when rollback failed"
        );
        srv.shutdown.cancel();

        // 16: Queued wish behind a held birth resumed on boot runs right after birth decision.
        let dir2 = TempDir::new().unwrap();
        {
            let st = Store::open(dir2.path().to_path_buf()).unwrap();
            let c = st.current_life().clone();
            st.save_held_birth(&evolutio::store::HeldBirth {
                wish_id: "wish-held".into(),
                wish_text: "h".into(),
                litter: 1,
                parent_id: c.id.clone(),
                mind_name: "M".into(),
                litter_tag: None,
                reason: "busy".into(),
                winner: evolutio::store::HeldCandidate {
                    candidate_id: "cand-h".into(),
                    title: "Held".into(),
                    summary: String::new(),
                    tree: c.tree.clone(),
                    portrait_b64: None,
                    portrait_ext: None,
                    touches_frame: false,
                    built_core_id: None,
                },
                siblings: vec![],
            })
            .unwrap();
        }
        let srv2 = start_servers(test_cfg(&dir2), Arc::new(ServeWindowController))
            .await
            .unwrap();
        let called_flag = dir2.path().join("queued_called");
        srv2.state
            .store
            .lock()
            .unwrap()
            .save_minds(&MindsFile {
                active: Some("m".into()),
                minds: vec![MindConfig {
                    id: "m".into(),
                    name: "M".into(),
                    kind: MindKind::Command,
                    base_url: String::new(),
                    model: String::new(),
                    command: "sh".into(),
                    args: vec![
                        "-c".into(),
                        format!(
                            "cat >/dev/null; echo ok > {}; echo '<done title=\"QueuedDone\">ok</done>'",
                            called_flag.display()
                        ),
                    ],
                    timeout_secs: 0,
                }],
            })
            .unwrap();
        let ps2 = srv2.state.clone();
        tokio::spawn(async move {
            let mut rx = ps2.events_tx.subscribe();
            while let Ok(ev) = rx.recv().await {
                if ev.event == "trial" {
                    deliver_probe_report(
                        &ps2,
                        ProbeReport {
                            trial_id: ev.data["trialId"].as_str().unwrap().into(),
                            candidate: ev.data["candidate"].as_str().unwrap().into(),
                            kind: ev.data["kind"].as_str().unwrap().into(),
                            status: Some("done".into()),
                            visibility_state: Some("visible".into()),
                            ok: true,
                            visible: Some(true),
                            errors: vec![],
                            frames: 180,
                            first_picture_ms: Some(100),
                            elapsed_ms: Some(3100),
                            no_picture_timeout: false,
                            portrait: None,
                        },
                    )
                    .await;
                } else if ev.data.get("saveRequest") == Some(&serde_json::json!(true)) {
                    let req = ev.data["request"].as_str().unwrap_or("");
                    let _ = deliver_save_answer(&ps2, req, "nothing", None).await;
                }
            }
        });
        let cur_id2 = srv2
            .state
            .store
            .lock()
            .unwrap()
            .current_life_id()
            .to_string();
        open_page(&srv2.state, &cur_id2);
        tokio::time::sleep(Duration::from_millis(250)).await;
        enqueue_wish(&srv2.state, "after held".into(), 1).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        deliver_birth_decision(&srv2.state, "proceed")
            .await
            .unwrap();
        for _ in 0..40 {
            if called_flag.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            called_flag.exists(),
            "wish queued behind a resumed held birth must start automatically"
        );
        srv2.shutdown.cancel();
    }
}
