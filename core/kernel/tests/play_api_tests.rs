use std::sync::Arc;
use std::time::Duration;

use evolutio::minds::StreamLimits;
use evolutio::security::KEEPER_TOKEN_HEADER;
use evolutio::{RunMode, ServeWindowController, ServerConfig, start_servers};
use reqwest::header::{COOKIE, ORIGIN};
use tempfile::TempDir;

fn test_config(dir: &TempDir) -> ServerConfig {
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
    let set_cookie = resp
        .headers()
        .get("set-cookie")
        .expect("set-cookie header")
        .to_str()
        .unwrap()
        .to_string();
    set_cookie.split(';').next().unwrap().trim().to_string()
}

#[tokio::test]
async fn rules_endpoint_lists_current_and_candidate_rules_and_rejects_traversal() {
    let dir = TempDir::new().unwrap();
    let srv = start_servers(test_config(&dir), Arc::new(ServeWindowController))
        .await
        .expect("start servers");

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let cookie = play_cookie(&client, &srv.play_url).await;
    let base = format!("http://127.0.0.1:{}", srv.play_addr.port());

    let res = client
        .get(format!("{base}/api/rules"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let body: serde_json::Value = res.json().await.unwrap();
    assert!(body["rules"].is_array());

    // Create a candidate with an extra rule file and verify `?at=<cand>` lists it.
    let cand_dir = {
        let store = srv.state.store.lock().unwrap();
        store.create_candidate_from_current("cand-rules-1").unwrap()
    };
    let rules_dir = cand_dir.join("game/rules");
    std::fs::create_dir_all(&rules_dir).unwrap();
    std::fs::write(
        rules_dir.join("fear_of_light.js"),
        "export default { name: 'fear', every: 4, apply() {} };\n",
    )
    .unwrap();
    std::fs::write(rules_dir.join(".hidden.js"), "ignored").unwrap();

    let cand_res = client
        .get(format!("{base}/api/rules?at=cand-rules-1"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(cand_res.status(), 200);
    let cand_body: serde_json::Value = cand_res.json().await.unwrap();
    let names: Vec<&str> = cand_body["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(names.contains(&"fear_of_light.js"), "got {names:?}");
    assert!(!names.contains(&".hidden.js"), "dotfile must be ignored");

    // Traversal in `at` must be rejected.
    let bad = client
        .get(format!("{base}/api/rules?at=../outside"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);

    srv.shutdown.cancel();
}

#[tokio::test]
async fn adding_mind_in_keeper_emits_status_event_with_mind_name() {
    let dir = TempDir::new().unwrap();
    let srv = start_servers(test_config(&dir), Arc::new(ServeWindowController))
        .await
        .expect("start servers");

    let mut rx = srv.state.events_tx.subscribe();
    let client = reqwest::Client::new();
    let keeper_origin = format!("http://localhost:{}", srv.keeper_addr.port());
    let token = srv.state.keeper_guard.keeper_api_token();

    let res = client
        .post(format!("{keeper_origin}/api/minds/add"))
        .header(ORIGIN, &keeper_origin)
        .header(KEEPER_TOKEN_HEADER, token)
        .json(&serde_json::json!({
            "name": "Local Echo",
            "kind": "command",
            "command": "echo",
            "args": ["hi"],
            "select": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);

    let ev = tokio::time::timeout(Duration::from_secs(20), rx.recv())
        .await
        .expect("status event")
        .expect("broadcast ok");
    assert_eq!(ev.event, "status");
    assert_eq!(ev.data["mind"]["name"], "Local Echo");

    srv.shutdown.cancel();
}

#[tokio::test]
async fn portrait_put_stores_png_for_known_life_and_rejects_trial_and_bad_bytes() {
    let dir = TempDir::new().unwrap();
    let srv = start_servers(test_config(&dir), Arc::new(ServeWindowController))
        .await
        .expect("start servers");

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let cookie = play_cookie(&client, &srv.play_url).await;
    let base = format!("http://127.0.0.1:{}", srv.play_addr.port());
    let life_id = srv
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();

    // Minimal PNG header + IEND stub (passes signature check).
    let png_bytes: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0, b'I', b'E', b'N', b'D',
    ];

    // Rejects trial referer.
    let from_trial = client
        .put(format!("{base}/api/portrait?life={life_id}"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &base)
        .header("referer", format!("{base}/at/cand-1/game/"))
        .body(png_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(from_trial.status(), 403);

    // Rejects browser fetch that suppresses Referer (`sec-fetch-mode` present without Referer).
    let suppressed_ref = client
        .put(format!("{base}/api/portrait?life={life_id}"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &base)
        .header("sec-fetch-mode", "cors")
        .body(png_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(suppressed_ref.status(), 403);

    // Rejects portrait upload while a trial is active (even with no Referer!).
    {
        let _trial_guard = srv.state.trial_mutex.lock().await;
        let during_trial = client
            .put(format!("{base}/api/portrait?life={life_id}"))
            .header(COOKIE, &cookie)
            .header(ORIGIN, &base)
            .body(png_bytes.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(during_trial.status(), 403);
    }

    // Rejects invalid image bytes.
    let bad = client
        .put(format!("{base}/api/portrait?life={life_id}"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &base)
        .body("not-an-image")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);

    // Stores valid PNG and serves it back with Cache-Control: no-store.
    let ok = client
        .put(format!("{base}/api/portrait?life={life_id}"))
        .header(COOKIE, &cookie)
        .header(ORIGIN, &base)
        .body(png_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 204);

    let got = client
        .get(format!("{base}/api/portrait/{life_id}"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(got.status(), 200);
    assert_eq!(
        got.headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(got.bytes().await.unwrap().as_ref(), png_bytes.as_slice());

    // Keeper serves full generated THIRD-PARTY-LICENSES behind the footer link.
    let keeper_origin = format!("http://localhost:{}", srv.keeper_addr.port());
    let lic_resp = client
        .get(format!("{keeper_origin}/third-party-licenses"))
        .send()
        .await
        .unwrap();
    assert_eq!(lic_resp.status(), 200);
    let lic_text = lic_resp.text().await.unwrap();
    assert!(
        lic_text.contains("Apache License")
            && lic_text.contains("MIT License")
            && lic_text.contains("SIL OPEN FONT LICENSE"),
        "Keeper /third-party-licenses must serve full bundled third-party licence texts"
    );
    assert!(
        lic_text.contains(r#"href="/minds""#) && lic_text.contains("done-btn"),
        "the app window has no Back button, so a licence page needs a way out"
    );
    let minds_html = client
        .get(format!("{keeper_origin}/minds"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(minds_html.contains("/third-party-licenses"));
    assert!(minds_html.contains(r#"href="/license""#));
    let own = client
        .get(format!("{keeper_origin}/license"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        own.contains("MIT License") && own.contains("Permission is hereby granted"),
        "Keeper /license must serve Evolutio's own licence"
    );

    srv.shutdown.cancel();
}
