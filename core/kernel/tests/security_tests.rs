use std::sync::Arc;
use std::time::Duration;

use evolutio::minds::StreamLimits;
use evolutio::paths::{normalize_genome_path, normalize_http_subpath};
use evolutio::proxy::start_refusing_proxy;
use evolutio::security::{KEEPER_CSP, KEEPER_TOKEN_HEADER, PLAY_COOKIE_NAME, PLAY_CSP};
use evolutio::{RunMode, ServeWindowController, ServerConfig, start_servers};
use reqwest::header::{COOKIE, ORIGIN};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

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

async fn exchange_play_cookie(client: &reqwest::Client, auth_url: &str) -> String {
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
        pair.starts_with(&format!("{PLAY_COOKIE_NAME}=")),
        "wrong cookie name: {pair}"
    );
    pair
}

async fn raw_http_request(addr: std::net::SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut buf = vec![0u8; 8192];
    let n = stream.read(&mut buf).await.expect("read");
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

#[tokio::test]
async fn two_origins_tokens_cookies_host_origin_csp_and_boundary_hardening() {
    let tmp = TempDir::new().unwrap();
    let running = start_servers(test_config(&tmp), Arc::new(ServeWindowController))
        .await
        .expect("start servers");

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    let play_base = format!("http://127.0.0.1:{}", running.play_addr.port());
    let keeper_base = format!("http://localhost:{}", running.keeper_addr.port());
    let keeper_token = running.state.keeper_guard.keeper_api_token().to_string();

    // 1. Play requires session cookie; Keeper API requires X-Evolutio-Keeper header (NO cookies!).
    let r = client
        .get(format!("{play_base}/api/status"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = client
        .get(format!("{keeper_base}/api/minds"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);

    // Keeper static page serves with ZERO Set-Cookie header and strict headers.
    let kp = client
        .get(format!("{keeper_base}/minds"))
        .send()
        .await
        .unwrap();
    assert_eq!(kp.status(), 200);
    assert!(
        kp.headers().get("set-cookie").is_none(),
        "keeper must set no cookies"
    );
    assert_eq!(
        kp.headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap(),
        KEEPER_CSP
    );
    assert_eq!(
        kp.headers()
            .get("x-frame-options")
            .unwrap()
            .to_str()
            .unwrap(),
        "DENY"
    );
    assert_eq!(
        kp.headers()
            .get("referrer-policy")
            .unwrap()
            .to_str()
            .unwrap(),
        "no-referrer"
    );
    assert_eq!(
        kp.headers().get("cache-control").unwrap().to_str().unwrap(),
        "no-store"
    );

    // 2. Single-use play token exchange works once and fails on replay.
    let play_cookie = exchange_play_cookie(&client, &running.play_url).await;
    let replay = client.get(&running.play_url).send().await.unwrap();
    assert_eq!(replay.status(), 401, "replayed play token must be rejected");

    // 3. Play cookie cannot authenticate Keeper API, and Keeper token cannot authenticate Play.
    let cross1 = client
        .get(format!("{keeper_base}/api/minds"))
        .header(COOKIE, &play_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(cross1.status(), 401);

    let cross2 = client
        .get(format!("{play_base}/api/status"))
        .header(KEEPER_TOKEN_HEADER, &keeper_token)
        .send()
        .await
        .unwrap();
    assert_eq!(cross2.status(), 401);

    // 4. Wrong Host rejected on both origins (including 127.0.0.1 used on Keeper or localhost on Play!).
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
            "wrong play Host '{bad_host}': {resp}"
        );
    }

    for bad_k_host in [
        "evil.example",
        &format!("127.0.0.1:{}", running.keeper_addr.port()),
    ] {
        let raw_k =
            format!("GET /minds HTTP/1.1\r\nHost: {bad_k_host}\r\nConnection: close\r\n\r\n");
        let resp_k = raw_http_request(running.keeper_addr, &raw_k).await;
        assert!(
            resp_k.starts_with("HTTP/1.1 403"),
            "wrong keeper Host '{bad_k_host}': {resp_k}"
        );
    }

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

    let cross_origin_keeper = client
        .post(format!("{keeper_base}/api/done"))
        .header(KEEPER_TOKEN_HEADER, &keeper_token)
        .header(ORIGIN, &play_base)
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(cross_origin_keeper.status(), 403);

    // Valid Keeper API call with X-Evolutio-Keeper and Origin: http://localhost:<port>.
    let ok_keeper = client
        .get(format!("{keeper_base}/api/minds"))
        .header(KEEPER_TOKEN_HEADER, &keeper_token)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_keeper.status(), 200);

    // 6. B16: Keeper /api/open-external refuses unauthenticated and non-allowlisted unconfirmed URLs.
    let ext_unauth = client
        .post(format!("{keeper_base}/api/open-external"))
        .header(ORIGIN, &keeper_base)
        .json(&serde_json::json!({"url": "https://outside.invalid/steal"}))
        .send()
        .await
        .unwrap();
    assert_eq!(ext_unauth.status(), 401);

    let ext_disallowed = client
        .post(format!("{keeper_base}/api/open-external"))
        .header(KEEPER_TOKEN_HEADER, &keeper_token)
        .header(ORIGIN, &keeper_base)
        .json(&serde_json::json!({"url": "https://outside.invalid/steal"}))
        .send()
        .await
        .unwrap();
    assert_eq!(ext_disallowed.status(), 403);

    // 7. B15: Service-Worker script fetches refused with 403 + CSP.
    let sw_resp = client
        .get(format!("{play_base}/game/main.js"))
        .header(COOKIE, &play_cookie)
        .header("service-worker", "script")
        .send()
        .await
        .unwrap();
    assert_eq!(sw_resp.status(), 403);
    assert_eq!(
        sw_resp
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap(),
        PLAY_CSP
    );

    // 8. B15: Hyper-generated 414/431 error STILL carries Play CSP (via CspEnforcingStream!).
    let huge_uri = "/".to_string() + &"a".repeat(500_000);
    let raw_414 = format!(
        "GET {huge_uri} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: {play_cookie}\r\nConnection: close\r\n\r\n",
        running.play_addr.port()
    );
    let resp_414 = raw_http_request(running.play_addr, &raw_414).await;
    assert!(
        resp_414.starts_with("HTTP/1.1 414") || resp_414.starts_with("HTTP/1.1 431"),
        "expected hyper 414/431, got: {resp_414}"
    );
    assert!(
        resp_414
            .to_ascii_lowercase()
            .contains("content-security-policy:"),
        "hyper 414 response MUST include CSP, got: {resp_414}"
    );

    // 9. B18: Cookie flood (>450 KiB -> hyper 431) on Play returns CSP + Clear-Site-Data,
    //    AND moderate cookie flood on /_auth clears cookies without burning the token,
    //    while Keeper on localhost is completely unaffected!
    let mut big_cookies = String::new();
    for i in 0..1200 {
        big_cookies.push_str(&format!("c{i}={}; ", "x".repeat(420)));
    }
    let raw_431 = format!(
        "GET /frame/ HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: {big_cookies}\r\nConnection: close\r\n\r\n",
        running.play_addr.port()
    );
    let resp_431 = raw_http_request(running.play_addr, &raw_431).await;
    let lower_431 = resp_431.to_ascii_lowercase();
    assert!(
        lower_431.starts_with("http/1.1 431"),
        "expected 431, got: {resp_431}"
    );
    assert!(
        lower_431.contains("content-security-policy:"),
        "431 missing CSP"
    );
    assert!(
        lower_431.contains("clear-site-data: \"cookies\""),
        "431 missing Clear-Site-Data"
    );

    let fresh_play_url = running.state.play_auth_url();
    let mut mod_cookies = String::new();
    for i in 0..10 {
        mod_cookies.push_str(&format!("junk{i}={}; ", "y".repeat(200)));
    }
    let clear_resp = client
        .get(&fresh_play_url)
        .header(COOKIE, &mod_cookies)
        .send()
        .await
        .unwrap();
    assert!(clear_resp.status().is_redirection());
    assert_eq!(
        clear_resp
            .headers()
            .get("clear-site-data")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"cookies\""
    );
    let next_loc = clear_resp
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap();
    let _fresh_cookie = exchange_play_cookie(&client, &format!("{play_base}{next_loc}")).await;

    // Keeper on localhost still works cleanly with 0 cookies!
    let keeper_still_ok = client
        .get(format!("{keeper_base}/api/recovery"))
        .header(KEEPER_TOKEN_HEADER, &keeper_token)
        .send()
        .await
        .unwrap();
    assert_eq!(keeper_still_ok.status(), 200);

    // 10. B14: GET /api/save?life= refuses absolute paths, traversal, UNC paths, and unknown ids.
    for bad_life in [
        "/etc/passwd",
        "../secret",
        "..\\..\\secret",
        "\\\\evil.example\\share",
        "life-does-not-exist",
    ] {
        let r = client
            .get(format!("{play_base}/api/save"))
            .query(&[("life", bad_life)])
            .header(COOKIE, &play_cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(
            r.status(),
            400,
            "save?life={bad_life} must be rejected 400, got {}",
            r.status()
        );
    }

    // 11. Play HTML injects /_probe.js first in /game/ and /_frame_guard.js first in /frame/.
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
    assert_eq!(probe_pos, game_html.find("<script"));

    let frame_page = client
        .get(format!("{play_base}/frame/"))
        .header(COOKIE, &play_cookie)
        .send()
        .await
        .unwrap();
    let frame_html = frame_page.text().await.unwrap();
    assert!(frame_html.contains(r#"<script src="/_frame_guard.js"></script>"#));

    // Keeper token never leaks in play /api/keeper response.
    let keeper_resp = client
        .post(format!("{play_base}/api/keeper"))
        .header(COOKIE, &play_cookie)
        .header(ORIGIN, &play_base)
        .json(&serde_json::json!({"page": "minds"}))
        .send()
        .await
        .unwrap();
    let body = keeper_resp.text().await.unwrap();
    assert!(body.contains("\"opened\":false"));
    assert!(!body.contains(&keeper_token));

    // 12. Path traversal and symlink attacks rejected.
    for attack in [
        "/game/../minds.json",
        "/game/%2e%2e/minds.json",
        "/game/%252e%252e%252fminds.json",
        "/game/..%5c..%5cwindows/win.ini",
        "/game/C:/Windows/win.ini",
        "/game/CON.js",
        "/game/NUL",
        "/game/LPT1.txt",
        "/game/foo:bar",
        "/game/trailing.",
    ] {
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
            .header(
                reqwest::header::HOST,
                format!("127.0.0.1:{}", running.play_addr.port()),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(sym_resp.status(), 403);
        assert!(
            !sym_resp
                .text()
                .await
                .unwrap()
                .contains("TOP_SECRET_OUTSIDE")
        );
    }

    running.shutdown.cancel();
}

#[tokio::test]
async fn refusing_proxy_blocks_non_loopback_and_allows_play_origin() {
    let tmp = TempDir::new().unwrap();
    let running = start_servers(test_config(&tmp), Arc::new(ServeWindowController))
        .await
        .unwrap();
    let shutdown = CancellationToken::new();
    let proxy_port = start_refusing_proxy(
        running.play_addr.port(),
        running.keeper_addr.port(),
        shutdown.clone(),
    )
    .await
    .unwrap();
    let proxy_addr = std::net::SocketAddr::from(([127, 0, 0, 1], proxy_port));

    // Outside CONNECT rejected immediately with 403.
    let resp_connect = raw_http_request(
        proxy_addr,
        "CONNECT outside.invalid:443 HTTP/1.1\r\nHost: outside.invalid:443\r\n\r\n",
    )
    .await;
    assert!(
        resp_connect.starts_with("HTTP/1.1 403"),
        "got: {resp_connect}"
    );

    // Outside HTTP GET rejected immediately with 403.
    let resp_http = raw_http_request(
        proxy_addr,
        "GET http://outside.invalid/leak HTTP/1.1\r\nHost: outside.invalid\r\n\r\n",
    )
    .await;
    assert!(resp_http.starts_with("HTTP/1.1 403"), "got: {resp_http}");

    // Allowed play origin forwarded cleanly (returns 401 from play server since no cookie).
    let play_port = running.play_addr.port();
    let resp_local = raw_http_request(
        proxy_addr,
        &format!("GET http://127.0.0.1:{play_port}/api/status HTTP/1.1\r\nHost: 127.0.0.1:{play_port}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(
        resp_local.starts_with("HTTP/1.1 401"),
        "expected forwarded 401, got: {resp_local}"
    );

    shutdown.cancel();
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
