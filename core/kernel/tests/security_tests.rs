use std::sync::Arc;
use std::time::Duration;

use evolutio::paths::{normalize_genome_path, normalize_http_subpath};
use evolutio::security::{KEEPER_COOKIE_NAME, KEEPER_CSP, PLAY_COOKIE_NAME, PLAY_CSP};
use evolutio::{RunMode, ServeWindowController, ServerConfig, start_servers};
use reqwest::header::{COOKIE, HOST, ORIGIN};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn test_config(dir: &TempDir) -> ServerConfig {
    ServerConfig {
        data_dir: dir.path().to_path_buf(),
        mode: RunMode::Serve,
        allow_keychain: false,
        fixed_play_port: None,
        fixed_keeper_port: None,
        vendor_mirror: None,
        trial_timeout: Duration::from_secs(5),
        watchdog_timeout: Duration::from_secs(2),
        enable_watcher: false,
    }
}

async fn exchange_cookie(client: &reqwest::Client, auth_url: &str, cookie_name: &str) -> String {
    let resp = client.get(auth_url).send().await.expect("auth request");
    assert!(
        resp.status().is_redirection(),
        "expected redirect on token exchange, got {}",
        resp.status()
    );
    let set_cookie = resp
        .headers()
        .get("set-cookie")
        .expect("set-cookie header")
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        set_cookie.contains("HttpOnly"),
        "missing HttpOnly: {set_cookie}"
    );
    assert!(
        set_cookie.contains("SameSite=Strict"),
        "missing SameSite=Strict: {set_cookie}"
    );
    let pair = set_cookie.split(';').next().unwrap().trim().to_string();
    assert!(
        pair.starts_with(&format!("{cookie_name}=")),
        "wrong cookie name: {pair}"
    );
    pair
}

async fn raw_http_request(addr: std::net::SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut buf = vec![0u8; 4096];
    let n = stream.read(&mut buf).await.expect("read");
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

#[tokio::test]
async fn two_origins_tokens_cookies_host_origin_and_csp_are_enforced() {
    let tmp = TempDir::new().unwrap();
    let running = start_servers(test_config(&tmp), Arc::new(ServeWindowController))
        .await
        .expect("start servers");

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // 1. Missing cookie rejected on both origins.
    let play_base = format!("http://127.0.0.1:{}", running.play_addr.port());
    let keeper_base = format!("http://127.0.0.1:{}", running.keeper_addr.port());

    let r = client
        .get(format!("{play_base}/api/status"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = client
        .get(format!("{keeper_base}/minds"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);

    // 2. Single-use token exchange works once and fails on replay.
    let play_cookie = exchange_cookie(&client, &running.play_url, PLAY_COOKIE_NAME).await;
    let replay = client.get(&running.play_url).send().await.unwrap();
    assert_eq!(replay.status(), 401, "replayed play token must be rejected");

    let keeper_cookie = exchange_cookie(&client, &running.keeper_url, KEEPER_COOKIE_NAME).await;
    let replay_k = client.get(&running.keeper_url).send().await.unwrap();
    assert_eq!(
        replay_k.status(),
        401,
        "replayed keeper token must be rejected"
    );

    // 3. Play cookie used on keeper (and keeper cookie used on play) MUST be rejected.
    let cross1 = client
        .get(format!("{keeper_base}/minds"))
        .header(COOKIE, &play_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(cross1.status(), 401, "play cookie must not work on keeper");

    let cross2 = client
        .get(format!("{play_base}/api/status"))
        .header(COOKIE, &keeper_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(cross2.status(), 401, "keeper cookie must not work on play");

    // 4. Wrong Host rejected (raw HTTP so reqwest does not rewrite Host).
    for bad_host in [
        "evil.com",
        &format!("localhost:{}", running.play_addr.port()),
        &format!("127.0.0.1:{}", running.keeper_addr.port()),
    ] {
        let raw = format!(
            "GET /api/status HTTP/1.1\r\nHost: {bad_host}\r\nCookie: {play_cookie}\r\nConnection: close\r\n\r\n"
        );
        let resp = raw_http_request(running.play_addr, &raw).await;
        assert!(
            resp.starts_with("HTTP/1.1 403"),
            "wrong Host '{bad_host}' should return 403, got: {resp}"
        );
    }

    // Wrong Host on keeper also rejected.
    let raw_k = format!(
        "GET /minds HTTP/1.1\r\nHost: evil.example\r\nCookie: {keeper_cookie}\r\nConnection: close\r\n\r\n"
    );
    let resp_k = raw_http_request(running.keeper_addr, &raw_k).await;
    assert!(
        resp_k.starts_with("HTTP/1.1 403"),
        "wrong keeper Host: {resp_k}"
    );

    // 5. Foreign Origin or missing Origin on POST rejected on both origins.
    let missing_origin = client
        .post(format!("{play_base}/api/alive"))
        .header(COOKIE, &play_cookie)
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(missing_origin.status(), 403);

    let foreign_origin = client
        .post(format!("{play_base}/api/alive"))
        .header(COOKIE, &play_cookie)
        .header(ORIGIN, "https://evil.example")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(foreign_origin.status(), 403);

    let cross_port_origin = client
        .post(format!("{keeper_base}/api/done"))
        .header(COOKIE, &keeper_cookie)
        .header(ORIGIN, &play_base)
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(cross_port_origin.status(), 403);

    // Same-origin POST succeeds.
    let ok_post = client
        .post(format!("{play_base}/api/alive"))
        .header(COOKIE, &play_cookie)
        .header(ORIGIN, &play_base)
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_post.status(), 200);

    // 6. CSP and framing headers exact check on play and keeper.
    let play_page = client
        .get(format!("{play_base}/game/"))
        .header(COOKIE, &play_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(play_page.status(), 200);
    assert_eq!(
        play_page
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap(),
        PLAY_CSP
    );
    let game_html = play_page.text().await.unwrap();
    let probe_pos = game_html.find(r#"<script src="/_probe.js"></script>"#);
    assert!(
        probe_pos.is_some(),
        "missing injected /_probe.js in game HTML"
    );
    if let Some(first_script) = game_html.find("<script") {
        assert_eq!(
            probe_pos.unwrap(),
            first_script,
            "/_probe.js must be the first script"
        );
    }

    let keeper_page = client
        .get(format!("{keeper_base}/minds"))
        .header(COOKIE, &keeper_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(keeper_page.status(), 200);
    assert_eq!(
        keeper_page
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap(),
        KEEPER_CSP
    );
    assert_eq!(
        keeper_page
            .headers()
            .get("x-frame-options")
            .unwrap()
            .to_str()
            .unwrap(),
        "DENY"
    );
    assert_eq!(
        keeper_page
            .headers()
            .get("referrer-policy")
            .unwrap()
            .to_str()
            .unwrap(),
        "no-referrer"
    );
    assert_eq!(
        keeper_page
            .headers()
            .get("cache-control")
            .unwrap()
            .to_str()
            .unwrap(),
        "no-store"
    );

    // Keeper token never leaks in play /api/status or /api/keeper response.
    let keeper_resp = client
        .post(format!("{play_base}/api/keeper"))
        .header(COOKIE, &play_cookie)
        .header(ORIGIN, &play_base)
        .json(&serde_json::json!({"page": "minds"}))
        .send()
        .await
        .unwrap();
    assert_eq!(keeper_resp.status(), 200);
    let body = keeper_resp.text().await.unwrap();
    assert!(body.contains("\"opened\":false"));
    assert!(
        !body.contains("token="),
        "keeper token must never leak to play origin"
    );

    // 7. Path traversal attacks (plain, encoded, double-encoded, Windows forms, symlinks).
    let attacks = [
        "/game/../minds.json",
        "/game/%2e%2e/minds.json",
        "/game/%2e%2e%2f%2e%2e%2fetc/passwd",
        "/game/%252e%252e%252fminds.json",
        "/game/..%5c..%5cwindows/win.ini",
        "/game/C:/Windows/win.ini",
        "/game/CON.js",
        "/game/NUL",
        "/game/LPT1.txt",
        "/game/foo:bar",
        "/game/trailing.",
    ];
    for attack in attacks {
        let raw = format!(
            "GET {attack} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: {play_cookie}\r\nConnection: close\r\n\r\n",
            running.play_addr.port()
        );
        let resp = raw_http_request(running.play_addr, &raw).await;
        assert!(
            resp.starts_with("HTTP/1.1 400")
                || resp.starts_with("HTTP/1.1 403")
                || resp.starts_with("HTTP/1.1 404"),
            "traversal attack {attack} was not rejected: {resp}"
        );
    }

    // Symlink attack inside a nursery candidate must be refused.
    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside-secret.txt");
        std::fs::write(&outside, b"TOP_SECRET_OUTSIDE").unwrap();
        let cand_dir = {
            let store = running.state.store.lock().unwrap();
            store.create_candidate_from_current("cand-symlink").unwrap()
        };
        std::os::unix::fs::symlink(&outside, cand_dir.join("game/escape.txt")).unwrap();

        let sym_resp = client
            .get(format!("{play_base}/at/cand-symlink/game/escape.txt"))
            .header(COOKIE, &play_cookie)
            .header(HOST, format!("127.0.0.1:{}", running.play_addr.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(
            sym_resp.status(),
            403,
            "symlink inside candidate must be forbidden"
        );
        let text = sym_resp.text().await.unwrap();
        assert!(!text.contains("TOP_SECRET_OUTSIDE"));
    }

    running.shutdown.cancel();
}

#[test]
fn path_normalizer_rejects_every_forbidden_form() {
    assert_eq!(
        normalize_genome_path("game/rules/fear.js", false).unwrap(),
        "game/rules/fear.js"
    );
    assert_eq!(normalize_genome_path("", true).unwrap(), "");
    assert!(normalize_genome_path("", false).is_err());

    let bad = [
        "/etc/passwd",
        "../secret",
        "game/../../secret",
        "game\\main.js",
        "C:\\Windows\\System32",
        "C:/Windows/System32",
        "game/file:stream",
        "game/CON",
        "game/prn.js",
        "game/aux.html",
        "game/nul.txt",
        "game/COM1",
        "game/lpt9.json",
        "game/dot.",
        "game/space ",
        "game//double",
        "game/a\0b",
    ];
    for p in bad {
        assert!(
            normalize_genome_path(p, false).is_err(),
            "expected rejection for {p:?}"
        );
    }

    assert!(normalize_http_subpath("%2e%2e%2fsecret", false).is_err());
    assert!(normalize_http_subpath("%252e%252e%252fsecret", false).is_err());
    assert!(normalize_http_subpath("game%5c..%5csecret", false).is_err());
}
