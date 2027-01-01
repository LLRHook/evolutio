use std::collections::BTreeMap;
use std::fs;
#[cfg(unix)]
use std::io::{BufRead, BufReader};
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use evolutio::core_rebuild::{
    CoreBuildArtifact, CoreBuildKind, DEFAULT_ALIVE_TIMEOUT_SECS, activate_rebuilt_core_for_tree,
    classify_core_changes, core_binary_path, core_tree_hash, detect_build_capabilities,
    detect_toolchain, install_private_toolchain, load_core_state, run_core_build,
    sync_core_for_life, trim_compiler_errors,
};
#[cfg(unix)]
use evolutio::core_rebuild::{CoreState, activate_rebuilt_core, save_core_state};
use evolutio::embed::embedded_initial_tree;
#[cfg(unix)]
use evolutio::security::KEEPER_TOKEN_HEADER;
use evolutio::store::{Fate, Life, now_iso8601};
#[cfg(unix)]
use evolutio::store::{Store, StoreMeta, sha256_hex};
#[cfg(unix)]
use reqwest::header::{COOKIE, ORIGIN};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[test]
fn core_rebuild_classification_error_trimming_and_default_alive_timeout() {
    assert_eq!(DEFAULT_ALIVE_TIMEOUT_SECS, 20);

    let mut parent = BTreeMap::new();
    parent.insert("core/vita/src/species.rs".to_string(), "aaa".to_string());
    parent.insert("core/kernel/src/lib.rs".to_string(), "bbb".to_string());
    parent.insert("game/main.js".to_string(), "ccc".to_string());

    // No core changes -> None.
    assert!(classify_core_changes(&parent, &parent).is_none());

    // Engine-only change -> Engine.
    let mut eng = parent.clone();
    eng.insert("core/vita/src/species.rs".to_string(), "aaa2".to_string());
    let (kind, files) = classify_core_changes(&parent, &eng).unwrap();
    assert_eq!(kind, CoreBuildKind::Engine);
    assert_eq!(files, vec!["core/vita/src/species.rs"]);

    // Kernel change -> Kernel.
    let mut kern = parent.clone();
    kern.insert("core/kernel/src/lib.rs".to_string(), "bbb2".to_string());
    let (kind, files) = classify_core_changes(&parent, &kern).unwrap();
    assert_eq!(kind, CoreBuildKind::Kernel);
    assert_eq!(files, vec!["core/kernel/src/lib.rs"]);

    // Compiler error trimming strips noisy Compiling lines and caps size.
    let mut noisy = String::new();
    for i in 0..50 {
        noisy.push_str(&format!("   Compiling crate-{i} v0.1.0\n"));
    }
    noisy.push_str("error[E0425]: cannot find value `bogus` in this scope\n");
    for i in 0..300 {
        noisy.push_str(&format!("  --> src/lib.rs:{i}:5 extra context line\n"));
    }
    let trimmed = trim_compiler_errors(&noisy, 1024);
    assert!(!trimmed.contains("Compiling crate-"));
    assert!(trimmed.contains("error[E0425]"));
    assert!(trimmed.len() <= 1024);

    // Toolchain detection runs cleanly on this machine.
    let tmp = TempDir::new().unwrap();
    let tc = detect_toolchain(tmp.path());
    assert!(tc.available, "cargo should be detected in test environment");
}

#[cfg(unix)]
#[test]
fn launcher_replaces_crashing_and_hanging_rebuilt_cores_with_previous() {
    use std::os::unix::fs::PermissionsExt;

    let bin = env!("CARGO_BIN_EXE_evolutio");

    // Helper: create a fake executable script inside `<data>/cores/<id>/evolutio`.
    let write_fake_core = |data_dir: &std::path::Path, id: &str, script: &str| {
        let p = core_binary_path(data_dir, id);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, script).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    };

    // 1. Rebuilt core that crashes immediately at start -> replaced by previous working core!
    {
        let tmp = TempDir::new().unwrap();
        write_fake_core(
            tmp.path(),
            "core-prev-ok",
            "#!/bin/sh\nprintf 'ready\\nclosed\\n' > \"$EVOLUTIO_CORE_STATUS_FILE\"\necho PREVIOUS_CORE_RUNNING\nexit 0\n",
        );
        write_fake_core(
            tmp.path(),
            "core-crash",
            "#!/bin/sh\necho CRASHING_NOW >&2\nexit 1\n",
        );
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-prev-ok".into()),
                ..CoreState::default()
            },
        )
        .unwrap();
        activate_rebuilt_core(tmp.path(), "core-crash").unwrap();

        let out = Command::new(bin)
            .args(["serve", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS", "2")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "launcher must recover with previous core"
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("PREVIOUS_CORE_RUNNING"),
            "expected previous working core to run, got: {stdout}"
        );
        let st = load_core_state(tmp.path());
        assert_eq!(st.active.as_deref(), Some("core-prev-ok"));
        assert!(!st.unproven);
    }

    // 2. Rebuilt core that starts but hangs (never writes ready file) -> killed after timeout and replaced!
    {
        let tmp = TempDir::new().unwrap();
        write_fake_core(
            tmp.path(),
            "core-prev-ok",
            "#!/bin/sh\nprintf 'ready\\nclosed\\n' > \"$EVOLUTIO_CORE_STATUS_FILE\"\necho PREVIOUS_AFTER_HANG\nexit 0\n",
        );
        write_fake_core(tmp.path(), "core-hang", "#!/bin/sh\nexec sleep 60\n");
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-prev-ok".into()),
                ..CoreState::default()
            },
        )
        .unwrap();
        activate_rebuilt_core(tmp.path(), "core-hang").unwrap();

        let t0 = Instant::now();
        let out = Command::new(bin)
            .args(["serve", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS", "2")
            .output()
            .unwrap();
        let elapsed = t0.elapsed();
        assert!(out.status.success());
        assert!(
            elapsed >= Duration::from_secs(1) && elapsed < Duration::from_secs(10),
            "hang fallback took unexpected duration: {elapsed:?}"
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("PREVIOUS_AFTER_HANG"),
            "expected previous working core after hang, got: {stdout}"
        );
        let st = load_core_state(tmp.path());
        assert_eq!(st.active.as_deref(), Some("core-prev-ok"));
    }

    // 3. Previously proven core that later fails to start twice -> skipped and replaced by previous!
    {
        let tmp = TempDir::new().unwrap();
        write_fake_core(
            tmp.path(),
            "core-prev-ok",
            "#!/bin/sh\nprintf 'ready\\nclosed\\n' > \"$EVOLUTIO_CORE_STATUS_FILE\"\necho PREVIOUS_AFTER_TWICE\nexit 0\n",
        );
        write_fake_core(tmp.path(), "core-flaky", "#!/bin/sh\nexit 1\n");
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-flaky".into()),
                previous: Some("core-prev-ok".into()),
                ..CoreState::default()
            },
        )
        .unwrap();

        let out = Command::new(bin)
            .args(["serve", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS", "2")
            .output()
            .unwrap();
        assert!(out.status.success());
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("PREVIOUS_AFTER_TWICE"),
            "expected previous core after 2 failures, got: {stdout}"
        );
        let st = load_core_state(tmp.path());
        assert_eq!(st.active.as_deref(), Some("core-prev-ok"));
    }
}

#[tokio::test]
async fn core_rebuild_depends_on_content_not_mtimes_and_syncs_core_on_return() {
    let tmp = TempDir::new().unwrap();

    // 1. Content-hash mapping switches Core B -> Core A -> Builtin on life return.
    let mut tree_a = BTreeMap::new();
    tree_a.insert("core/kernel/src/lib.rs".into(), "sha-a".into());
    let hash_a = core_tree_hash(&tree_a);

    let mut tree_b = BTreeMap::new();
    tree_b.insert("core/kernel/src/lib.rs".into(), "sha-b".into());
    let hash_b = core_tree_hash(&tree_b);

    for id in ["core-a", "core-b"] {
        let p = core_binary_path(tmp.path(), id);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, b"bin").unwrap();
    }
    activate_rebuilt_core_for_tree(tmp.path(), "core-a", Some(&hash_a)).unwrap();
    activate_rebuilt_core_for_tree(tmp.path(), "core-b", Some(&hash_b)).unwrap();
    assert_eq!(
        load_core_state(tmp.path()).active.as_deref(),
        Some("core-b")
    );

    let make_life = |id: &str,
                     tree: BTreeMap<String, String>,
                     core_modified: bool,
                     custom_core_id: Option<&str>| Life {
        id: id.into(),
        parent: None,
        wish: String::new(),
        title: id.into(),
        note: String::new(),
        by: "test".into(),
        at: now_iso8601(),
        tree,
        fate: Fate::Born,
        litter: None,
        core_modified,
        custom_core_id: custom_core_id.map(str::to_string),
    };

    let life_a = make_life("life-a", tree_a.clone(), true, Some("core-a"));
    let switched_to_a = sync_core_for_life(tmp.path(), &life_a).unwrap();
    assert!(switched_to_a, "returning to life A must switch to core-a");
    assert_eq!(
        load_core_state(tmp.path()).active.as_deref(),
        Some("core-a")
    );

    // Returning to a life whose core was NEVER modified switches back to installed built-in core (None),
    // even if its recorded `core/` tree hashes differ from the current release!
    let embedded = embedded_initial_tree().unwrap();
    let mut old_unmodified_tree = BTreeMap::new();
    old_unmodified_tree.insert("core/kernel/src/lib.rs".into(), "old-010-sha".into());
    let life_unmodified = make_life("life-unmod", old_unmodified_tree, false, None);
    let switched_builtin = sync_core_for_life(tmp.path(), &life_unmodified).unwrap();
    assert!(
        switched_builtin,
        "returning to unmodified-core life must switch back to installed builtin core"
    );
    assert_eq!(load_core_state(tmp.path()).active, None);

    // 2. Real Cargo build into a shared target dir: build A, build B, then rebuild A with OLDER mtimes
    // (2020-01-01) and verify the resulting wasm is genuinely A, never stale B!
    let write_tree = |dir: &std::path::Path, marker: &str| {
        for (rel, bytes) in &embedded {
            let dest = dir.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            if rel == "core/vita/src/species.rs" {
                let src = String::from_utf8(bytes.clone()).unwrap();
                let patched = src.replace(
                    "name: s.name.clone(),",
                    &format!("name: format!(\"{{}}-{marker}\", s.name),"),
                );
                assert_ne!(src, patched);
                fs::write(&dest, patched.as_bytes()).unwrap();
            } else {
                fs::write(&dest, bytes).unwrap();
            }
        }
    };

    let cand_a = tmp.path().join("cand-a");
    let cand_b = tmp.path().join("cand-b");
    write_tree(&cand_a, "CORE_A_MARKER");
    write_tree(&cand_b, "CORE_B_MARKER");

    let build_a1 = run_core_build(
        tmp.path(),
        &cand_a,
        CoreBuildKind::Engine,
        true,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(build_a1, CoreBuildArtifact::EngineOnly);
    let wasm_a1 = fs::read(cand_a.join("engine/vita.wasm")).unwrap();
    assert!(
        wasm_a1
            .windows(b"CORE_A_MARKER".len())
            .any(|w| w == b"CORE_A_MARKER")
    );

    let build_b = run_core_build(
        tmp.path(),
        &cand_b,
        CoreBuildKind::Engine,
        true,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(build_b, CoreBuildArtifact::EngineOnly);
    let wasm_b = fs::read(cand_b.join("engine/vita.wasm")).unwrap();
    assert!(
        wasm_b
            .windows(b"CORE_B_MARKER".len())
            .any(|w| w == b"CORE_B_MARKER")
    );

    // Rewind cand_a's source timestamp far into the past (2020-01-01) so mtime < cand_b's build!
    let old_time = std::time::UNIX_EPOCH + Duration::from_secs(1_577_836_800);
    let sp_a = cand_a.join("core/vita/src/species.rs");
    fs::OpenOptions::new()
        .write(true)
        .open(&sp_a)
        .unwrap()
        .set_modified(old_time)
        .unwrap();

    // Remove previous output in cand_a and rebuild into the SAME shared target dir.
    let _ = fs::remove_file(cand_a.join("engine/vita.wasm"));
    let build_a2 = run_core_build(
        tmp.path(),
        &cand_a,
        CoreBuildKind::Engine,
        true,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(build_a2, CoreBuildArtifact::EngineOnly);
    let wasm_a2 = fs::read(cand_a.join("engine/vita.wasm")).unwrap();
    assert!(
        wasm_a2
            .windows(b"CORE_A_MARKER".len())
            .any(|w| w == b"CORE_A_MARKER"),
        "rebuilding older-mtime tree A into shared target dir MUST produce A"
    );
    assert!(
        !wasm_a2
            .windows(b"CORE_B_MARKER".len())
            .any(|w| w == b"CORE_B_MARKER"),
        "rebuilding older-mtime tree A MUST NOT hand back stale B"
    );
}

#[tokio::test]
async fn missing_kernel_prereqs_detected_before_build_and_rustup_checksum_enforced() {
    let tmp = TempDir::new().unwrap();

    // 1. Missing kernel build prerequisites are caught BEFORE build starts, with plain words,
    // size estimate, what still works (engine-only + normal wishes), and mind instructions.
    unsafe {
        std::env::set_var("EVOLUTIO_FORCE_MISSING_KERNEL_TOOLS", "1");
    }
    let caps = detect_build_capabilities(tmp.path());
    let cand = tmp.path().join("cand");
    fs::create_dir_all(&cand).unwrap();
    let kernel_err = run_core_build(
        tmp.path(),
        &cand,
        CoreBuildKind::Kernel,
        false,
        CancellationToken::new(),
    )
    .await
    .unwrap_err();
    unsafe {
        std::env::remove_var("EVOLUTIO_FORCE_MISSING_KERNEL_TOOLS");
    }

    assert!(!caps.can_build_kernel);
    assert!(
        caps.can_build_engine,
        "engine-only rebuild needs only Rust, not C/GTK/WebKit headers"
    );
    assert!(!caps.missing_kernel.is_empty());
    assert!(
        caps.player_summary.contains("MB") || caps.player_summary.contains("GB"),
        "must tell player roughly how large missing tools are: {}",
        caps.player_summary
    );
    assert!(
        caps.player_summary.contains("only Rust"),
        "must say engine-only rebuilds still work with only Rust: {}",
        caps.player_summary
    );
    assert!(
        caps.mind_summary.contains("NOT available") && caps.mind_summary.contains("core/vita"),
        "must tell mind what this computer can and cannot rebuild: {}",
        caps.mind_summary
    );
    assert_eq!(kernel_err, caps.player_summary);

    // 2. Private toolchain downloader MUST verify SHA-256 before executing rustup-init!
    let app = axum::Router::new().fallback(|| async { b"corrupted-not-rustup".as_slice() });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    unsafe {
        std::env::set_var("EVOLUTIO_RUSTUP_ARCHIVE_BASE", format!("http://{addr}"));
    }
    let http = reqwest::Client::new();
    let dl_err = install_private_toolchain(&http, tmp.path(), CancellationToken::new())
        .await
        .unwrap_err();
    unsafe {
        std::env::remove_var("EVOLUTIO_RUSTUP_ARCHIVE_BASE");
    }
    srv_handle.abort();

    assert!(
        dl_err.contains("SHA-256 checksum"),
        "corrupted rustup-init must be rejected by checksum check, got: {dl_err}"
    );
    assert!(
        !tmp.path().join("toolchain/rustup-init").exists()
            && !tmp.path().join("toolchain/rustup-init.exe").exists(),
        "corrupted installer must not be left on disk"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn upgrade_rules_across_two_real_builds_and_downgrade_protection() {
    let bin_010 = std::path::PathBuf::from(env!("CARGO_BIN_EXE_evolutio"));
    let embedded = embedded_initial_tree().unwrap();
    let work = TempDir::new().unwrap();

    // Shared warm rebuild target dir so building real 0.1.1 + custom 0.1.0 takes only a few seconds.
    let target_dir = std::env::var("CARGO_TARGET_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| std::path::PathBuf::from(format!("{s}-rebuild")))
        .unwrap_or_else(|| work.path().join("target"));

    let stage_and_build_variant =
        |name: &str, version: &str, status_field: (&str, &str)| -> std::path::PathBuf {
            let cand = work.path().join(format!("src-{name}"));
            for (rel, bytes) in &embedded {
                let dest = cand.join(rel);
                if let Some(p) = dest.parent() {
                    fs::create_dir_all(p).unwrap();
                }
                if rel == "core/Cargo.toml" && version != "0.1.0" {
                    let s = String::from_utf8(bytes.clone()).unwrap();
                    let patched =
                        s.replace("version = \"0.1.0\"", &format!("version = \"{version}\""));
                    assert_ne!(s, patched);
                    fs::write(&dest, patched.as_bytes()).unwrap();
                } else if rel == "core/kernel/src/play_server/api.rs" {
                    let s = String::from_utf8(bytes.clone()).unwrap();
                    let needle = "        \"mode\": state.mode,\n    }))";
                    let repl = format!(
                        "        \"mode\": state.mode,\n        \"{}\": \"{}\",\n    }}))",
                        status_field.0, status_field.1
                    );
                    let patched = s.replace(needle, &repl);
                    assert_ne!(s, patched, "failed patching api.rs for {name}");
                    fs::write(&dest, patched.as_bytes()).unwrap();
                } else {
                    fs::write(&dest, bytes).unwrap();
                }
            }
            cand
        };

    // Build real 0.1.1 binary (different version AND different core).
    let cand_011 = stage_and_build_variant("011", "0.1.1", ("releaseCoreMarker", "v011-core"));
    let build_011_data = work.path().join("build-011-data");
    fs::create_dir_all(&build_011_data).unwrap();
    unsafe {
        std::env::set_var("EVOLUTIO_CORE_TARGET_DIR", &target_dir);
        std::env::set_var("EVOLUTIO_REBUILD_PROFILE", "debug");
    }
    let art_011 = run_core_build(
        &build_011_data,
        &cand_011,
        CoreBuildKind::Kernel,
        false,
        CancellationToken::new(),
    )
    .await
    .expect("build real 0.1.1 binary");
    let CoreBuildArtifact::Kernel { core_id: id_011 } = art_011 else {
        panic!("expected kernel artifact for 0.1.1");
    };
    let bin_011 = core_binary_path(&build_011_data, &id_011);

    // Build real player-custom 0.1.0 binary (same version 0.1.0, player-changed core),
    // reusing build_011_data so Cargo reuses all cached third-party crates under identical rustflags.
    let cand_custom =
        stage_and_build_variant("custom", "0.1.0", ("playerCustomMarker", "mine-010"));
    let art_custom = run_core_build(
        &build_011_data,
        &cand_custom,
        CoreBuildKind::Kernel,
        false,
        CancellationToken::new(),
    )
    .await
    .expect("build real player custom 0.1.0 binary");
    let CoreBuildArtifact::Kernel { core_id: id_custom } = art_custom else {
        panic!("expected kernel artifact for custom core");
    };
    let bin_custom = core_binary_path(&build_011_data, &id_custom);

    let spawn_serve = |exe: &std::path::Path, data: &std::path::Path| {
        let mut child = Command::new(exe)
            .args(["serve", "--data", data.to_str().unwrap()])
            .env("EVOLUTIO_NO_KEYCHAIN", "1")
            .env("RUST_LOG", "warn")
            .env_remove("EVOLUTIO_CORE_CHILD")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn evolutio serve");
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            let mut play = String::new();
            let mut keeper = String::new();
            for line in reader.lines().map_while(Result::ok) {
                if let Some(u) = line.strip_prefix("Play:") {
                    play = u.trim().to_string();
                } else if let Some(u) = line.strip_prefix("Keeper:") {
                    keeper = u.trim().to_string();
                }
                if !play.is_empty() && !keeper.is_empty() {
                    let _ = tx.send((play.clone(), keeper.clone()));
                    play.clear();
                    keeper.clear();
                }
            }
        });
        let (play_url, keeper_url) = rx
            .recv_timeout(Duration::from_secs(15))
            .expect("receive Play & Keeper URLs");
        (child, play_url, keeper_url, rx)
    };

    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(0)
        .build()
        .unwrap();

    let auth_play = |play_url: String| {
        let client = http.clone();
        async move {
            let r = client.get(&play_url).send().await.unwrap();
            let cookie = r
                .headers()
                .get("set-cookie")
                .unwrap()
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_string();
            let base = play_url.split("/_auth").next().unwrap().to_string();
            (base, cookie)
        }
    };

    // === Case 1: 20 versions created on 0.1.0 (unmodified core) -> upgrade to 0.1.1 ===
    let data_20 = work.path().join("data-20-versions");
    let (v1_id, v20_id) = {
        let mut store = Store::open(data_20.clone()).unwrap();
        let mut prev = store.current_life_id().to_string();
        let first_id = prev.clone();
        let base_tree = store.current_life().tree.clone();
        for i in 1..=20 {
            let mut t = base_tree.clone();
            let sha = store
                .put_object(format!("export const v = {i};\n").as_bytes())
                .unwrap();
            t.insert("game/v.js".into(), sha);
            let id = format!("life-v{i:02}");
            store
                .append_life(Life {
                    id: id.clone(),
                    parent: Some(prev.clone()),
                    wish: format!("wish {i}"),
                    title: format!("Version {i}"),
                    note: "Unmodified core version".into(),
                    by: "Mind".into(),
                    at: now_iso8601(),
                    tree: t,
                    fate: Fate::Born,
                    litter: None,
                    core_modified: false,
                    custom_core_id: None,
                })
                .unwrap();
            prev = id;
        }
        store.set_current_life(&prev, true).unwrap();
        (first_id, prev)
    };

    let (mut proc_011, play_u, keeper_u, _rx1) = spawn_serve(&bin_011, &data_20);
    let (play_base, cookie) = auth_play(play_u).await;
    let keeper_origin = keeper_u.split("/minds").next().unwrap().to_string();
    let keeper_token = keeper_u.split('#').nth(1).unwrap().to_string();

    let st: serde_json::Value = http
        .get(format!("{play_base}/api/status"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        st["version"], "0.1.1",
        "unmodified 0.1.0 data must run on installed 0.1.1 core"
    );
    assert_eq!(st["releaseCoreMarker"], "v011-core");

    let core_st: serde_json::Value = http
        .get(format!("{keeper_origin}/api/core"))
        .header(KEEPER_TOKEN_HEADER, &keeper_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(core_st["activeCore"].is_null());
    assert!(core_st["upgradeNotice"].is_null());
    assert!(core_st["pendingBuild"].is_null());

    // Returning to version 1 and back to version 20 MUST NOT trigger any rebuild or old-core switch!
    for target_life in [&v1_id, &v20_id] {
        let ret: serde_json::Value = http
            .post(format!("{play_base}/api/return"))
            .header(COOKIE, &cookie)
            .header(ORIGIN, &play_base)
            .json(&serde_json::json!({ "life": target_life }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ret["ok"], serde_json::json!(true));
        assert_eq!(
            ret["restartCore"],
            serde_json::json!(false),
            "returning to unmodified 0.1.0 version {target_life} must stay on installed 0.1.1 core"
        );
    }
    let _ = proc_011.kill();
    let _ = proc_011.wait();

    // === Case 3 (using the 0.1.1-upgraded folder): Older 0.1.0 binary refuses cleanly with ZERO changes ===
    let snapshot_dir_hashes = |root: &std::path::Path| -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        fn walk(base: &std::path::Path, cur: &std::path::Path, out: &mut BTreeMap<String, String>) {
            for e in fs::read_dir(cur).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(base, &p, out);
                } else {
                    let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
                    let bytes = fs::read(&p).unwrap();
                    out.insert(rel, sha256_hex(&bytes));
                }
            }
        }
        walk(root, root, &mut out);
        out
    };

    let before_downgrade = snapshot_dir_hashes(&data_20);
    let old_out = Command::new(&bin_010)
        .args(["serve", "--data", data_20.to_str().unwrap()])
        .env("EVOLUTIO_NO_KEYCHAIN", "1")
        .env_remove("EVOLUTIO_CORE_CHILD")
        .output()
        .unwrap();
    assert!(
        !old_out.status.success(),
        "0.1.0 must refuse to open data folder updated by 0.1.1"
    );
    let old_stderr = String::from_utf8_lossy(&old_out.stderr);
    assert!(
        old_stderr.contains("0.1.1") && old_stderr.contains("Nothing was changed"),
        "expected plain downgrade message naming 0.1.1, got: {old_stderr}"
    );
    let after_downgrade = snapshot_dir_hashes(&data_20);
    assert_eq!(
        before_downgrade, after_downgrade,
        "older binary MUST NOT modify, create, or delete any file in newer data folder"
    );

    // Also verify higher formatVersion is refused cleanly with zero writes.
    let future_fmt = TempDir::new().unwrap();
    let meta_bytes = serde_json::to_vec(&StoreMeta {
        format_version: 99,
        app_version: "2.0.0".into(),
    })
    .unwrap();
    fs::write(future_fmt.path().join("store.json"), &meta_bytes).unwrap();
    let fmt_err = Store::open(future_fmt.path().to_path_buf()).err().unwrap();
    assert!(fmt_err.contains("2.0.0") && fmt_err.contains("Nothing was changed"));
    assert_eq!(fs::read_dir(future_fmt.path()).unwrap().count(), 1);

    // === Case 2: Both player (custom core on 0.1.0) AND release (0.1.1) changed core ===
    let data_custom = work.path().join("data-player-custom");
    {
        let store = Store::open(data_custom.clone()).unwrap();
        let dest = core_binary_path(&data_custom, "core-player-mine");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(&bin_custom, &dest).unwrap();
        let tree_hash = core_tree_hash(&store.current_life().tree);
        activate_rebuilt_core_for_tree(&data_custom, "core-player-mine", Some(&tree_hash)).unwrap();
    }

    // Launch installed 0.1.1 binary on data_custom: MUST keep player's custom core running AND show upgradeNotice ONCE!
    let (mut proc_custom, play_u2, keeper_u2, rx2) = spawn_serve(&bin_011, &data_custom);
    let (play_base2, cookie2) = auth_play(play_u2).await;
    let keeper_origin2 = keeper_u2.split("/minds").next().unwrap().to_string();
    let keeper_token2 = keeper_u2.split('#').nth(1).unwrap().to_string();

    let st_custom: serde_json::Value = http
        .get(format!("{play_base2}/api/status"))
        .header(COOKIE, &cookie2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        st_custom["playerCustomMarker"], "mine-010",
        "installed 0.1.1 must keep player's custom core running"
    );

    let core_notice: serde_json::Value = http
        .get(format!("{keeper_origin2}/api/core"))
        .header(KEEPER_TOKEN_HEADER, &keeper_token2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        core_notice["upgradeNotice"]["newVersion"], "0.1.1",
        "Keeper -> Core must offer one-time notice about Evolutio 0.1.1"
    );

    // Dismissing ("Keep my custom core") clears the notice and prevents it from returning on restart!
    let dis = http
        .post(format!("{keeper_origin2}/api/core/dismiss-upgrade"))
        .header(ORIGIN, &keeper_origin2)
        .header(KEEPER_TOKEN_HEADER, &keeper_token2)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(dis.status(), 200);
    let _ = proc_custom.kill();
    let _ = proc_custom.wait();

    // Restart 0.1.1: still keeps player's custom core, and notice is NOT shown a second time!
    let (mut proc_custom2, play_u3, keeper_u3, rx3) = spawn_serve(&bin_011, &data_custom);
    let (play_base3, cookie3) = auth_play(play_u3).await;
    let keeper_origin3 = keeper_u3.split("/minds").next().unwrap().to_string();
    let keeper_token3 = keeper_u3.split('#').nth(1).unwrap().to_string();

    let st_custom2: serde_json::Value = http
        .get(format!("{play_base3}/api/status"))
        .header(COOKIE, &cookie3)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st_custom2["playerCustomMarker"], "mine-010");
    let core_after_dismiss: serde_json::Value = http
        .get(format!("{keeper_origin3}/api/core"))
        .header(KEEPER_TOKEN_HEADER, &keeper_token3)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        core_after_dismiss["upgradeNotice"].is_null(),
        "upgrade notice must only be shown once for 0.1.1"
    );

    // Accepting the offer ("Switch to Evolutio 0.1.1's core" -> /api/core/revert) switches cleanly to 0.1.1!
    let rev = http
        .post(format!("{keeper_origin3}/api/core/revert"))
        .header(ORIGIN, &keeper_origin3)
        .header(KEEPER_TOKEN_HEADER, &keeper_token3)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(rev.status(), 200);
    let (play_u4, _keeper_u4) = rx3
        .recv_timeout(Duration::from_secs(15))
        .expect("relaunch into built-in 0.1.1 core");
    let (play_base4, cookie4) = auth_play(play_u4).await;
    let st_switched: serde_json::Value = http
        .get(format!("{play_base4}/api/status"))
        .header(COOKIE, &cookie4)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st_switched["version"], "0.1.1");
    assert_eq!(st_switched["releaseCoreMarker"], "v011-core");

    drop(rx2);
    let _ = proc_custom2.kill();
    let _ = proc_custom2.wait();
    unsafe {
        std::env::remove_var("EVOLUTIO_CORE_TARGET_DIR");
        std::env::remove_var("EVOLUTIO_REBUILD_PROFILE");
    }
}

/// Real private Rust toolchain download (with SHA-256 verification) + engine wasm build
/// on a PATH and HOME that contain NO Rust installation at all.
/// Run explicitly with:
/// `EVOLUTIO_PRIVATE_TC_TEST_DIR=... cargo test --test core_rebuild_tests real_private_toolchain_download_and_engine_build_without_system_rust -- --ignored --nocapture`
#[cfg(unix)]
#[ignore]
#[tokio::test]
async fn real_private_toolchain_download_and_engine_build_without_system_rust() {
    let base_dir = std::env::var("EVOLUTIO_PRIVATE_TC_TEST_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("evolutio-private-tc-test"));
    let _ = fs::remove_dir_all(&base_dir);
    let data_dir = base_dir.join("data");
    let fake_home = base_dir.join("empty-home");
    let cand_dir = base_dir.join("cand-engine");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&fake_home).unwrap();

    // Strip ALL system Rust from PATH, HOME, and env vars BEFORE detecting or downloading!
    unsafe {
        std::env::set_var("PATH", "/usr/bin:/bin");
        std::env::set_var("HOME", &fake_home);
        std::env::remove_var("CARGO");
        std::env::remove_var("RUSTC");
        std::env::remove_var("RUSTUP_HOME");
        std::env::remove_var("CARGO_HOME");
        std::env::remove_var("EVOLUTIO_CORE_TARGET_DIR");
    }

    assert!(
        evolutio::minds::find_on_path("cargo").is_none(),
        "PATH must contain no cargo"
    );
    assert!(
        evolutio::minds::find_on_path("rustc").is_none(),
        "PATH must contain no rustc"
    );
    let before = detect_toolchain(&data_dir);
    assert!(
        !before.available,
        "no Rust should be found before private download, got: {before:?}"
    );

    // 1. Download & install private toolchain for real (verifies pinned rustup-init 1.29.4 SHA-256!).
    let http = reqwest::Client::new();
    let installed = install_private_toolchain(&http, &data_dir, CancellationToken::new())
        .await
        .expect("real private toolchain download and install must succeed");
    assert!(installed.available);
    assert_eq!(installed.source, "private");
    assert!(installed.has_wasm_target);
    println!("PRIVATE_TOOLCHAIN_INSTALLED: {installed:?}");

    // 2. Stage embedded core/vita and build engine/vita.wasm using ONLY the private toolchain!
    let embedded = embedded_initial_tree().unwrap();
    for (rel, bytes) in &embedded {
        let dest = cand_dir.join(rel);
        if let Some(p) = dest.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(&dest, bytes).unwrap();
    }
    let _ = fs::remove_file(cand_dir.join("engine/vita.wasm"));

    let built = run_core_build(
        &data_dir,
        &cand_dir,
        CoreBuildKind::Engine,
        true,
        CancellationToken::new(),
    )
    .await
    .expect("engine build using private toolchain on Rust-free PATH must succeed");
    assert_eq!(built, CoreBuildArtifact::EngineOnly);

    let wasm = fs::read(cand_dir.join("engine/vita.wasm")).unwrap();
    assert!(
        wasm.starts_with(b"\0asm"),
        "output must be valid wasm binary"
    );
    assert!(
        wasm.len() > 100_000,
        "unexpectedly small vita.wasm: {}",
        wasm.len()
    );
    println!(
        "PRIVATE_TOOLCHAIN_ENGINE_BUILD_OK: vita.wasm={} bytes, cargo={}",
        wasm.len(),
        installed.cargo_path
    );
}

/// Covers Round 2 Findings 1 (post-ready crash window + --recover built-in),
/// 4 (zero $HOME path in rebuilt seed), 10 (already-open exit code 76 does not trip fallback),
/// 17 (hand core edit preserved), 18 (interrupted private toolchain falls back to system),
/// and kills Mutation #11 (rebuilt core failing --self-test MUST be rejected).
#[cfg(unix)]
#[tokio::test]
async fn round2_post_ready_crash_recover_already_open_selftest_failure_and_clean_seed_paths() {
    use std::os::unix::fs::PermissionsExt;

    let bin = env!("CARGO_BIN_EXE_evolutio");
    let write_fake_core = |data_dir: &std::path::Path, id: &str, script: &str| {
        let p = core_binary_path(data_dir, id);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, script).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    };

    // 1. Finding 1: Core crashing right after writing ready file counts as a failure;
    //    two consecutive crashes revert to built-in and record fallback_notice; --recover always runs built-in.
    {
        let tmp = TempDir::new().unwrap();
        write_fake_core(
            tmp.path(),
            "core-bad",
            "#!/bin/sh\necho ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nsleep 0.2\nexit 101\n",
        );
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-bad".into()),
                previous: None,
                failures: 0,
                unproven: true,
                ..CoreState::default()
            },
        )
        .unwrap();

        let out1 = Command::new(bin)
            .args(["serve", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS", "2")
            .output()
            .unwrap();
        assert_eq!(out1.status.code(), Some(101));
        let st1 = load_core_state(tmp.path());
        assert_eq!(st1.active.as_deref(), Some("core-bad"));
        assert_eq!(st1.failures, 1);

        let out2 = Command::new(bin)
            .args(["serve", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS", "2")
            .output()
            .unwrap();
        assert_eq!(out2.status.code(), Some(101));
        let st2 = load_core_state(tmp.path());
        assert_eq!(
            st2.active, None,
            "2nd post-ready crash must revert to built-in"
        );
        assert!(
            st2.fallback_notice.is_some(),
            "fallback_notice must be recorded for next start"
        );

        // --recover ALWAYS runs built-in even if active is a hanging core!
        write_fake_core(tmp.path(), "core-hang-rec", "#!/bin/sh\nexec sleep 30\n");
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-hang-rec".into()),
                ..CoreState::default()
            },
        )
        .unwrap();
        let mut rec_child = Command::new(bin)
            .args(["serve", "--recover", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_NO_KEYCHAIN", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = rec_child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut sent = false;
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if !sent && line.starts_with("Keeper:") {
                    let _ = tx.send(line);
                    sent = true;
                }
            }
        });
        let keeper_line = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("--recover must start built-in immediately without spawning core-hang-rec");
        assert!(keeper_line.contains("/recovery#"));
        let _ = rec_child.kill();
        let _ = rec_child.wait();
    }

    // 2. Finding 10: Second launch against locked folder returns ALREADY_OPEN_EXIT_CODE without disabling custom core.
    {
        let tmp = TempDir::new().unwrap();
        let child_pid_file = tmp.path().join("core-good.pid");
        write_fake_core(
            tmp.path(),
            "core-good",
            &format!(
                "#!/bin/sh\necho $$ > \"{}\"\nexec \"{bin}\" \"$@\"\n",
                child_pid_file.display()
            ),
        );
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-good".into()),
                ..CoreState::default()
            },
        )
        .unwrap();
        let mut first = Command::new(bin)
            .args(["serve", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_NO_KEYCHAIN", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = first.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let mut sent = false;
            // Keep draining stdout until child exits so the child never receives SIGPIPE!
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if !sent && line.starts_with("Keeper:") {
                    let _ = tx.send(());
                    sent = true;
                }
            }
        });
        rx.recv_timeout(Duration::from_secs(20)).unwrap();
        let failures_before_second = load_core_state(tmp.path()).failures;

        let second = Command::new(bin)
            .args(["serve", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_NO_KEYCHAIN", "1")
            .output()
            .unwrap();
        let st_while_first_runs = load_core_state(tmp.path());
        // Cleanly stop first copy via SIGTERM so it writes `closed` and clears its unfinished start.
        if let Ok(pid_str) = fs::read_to_string(&child_pid_file) {
            let pid_str = pid_str.trim();
            if !pid_str.is_empty() {
                let _ = Command::new("kill").args(["-TERM", pid_str]).status();
            }
        }
        let _ = first.wait();
        assert_eq!(
            second.status.code(),
            Some(evolutio::core_rebuild::ALREADY_OPEN_EXIT_CODE)
        );
        assert_eq!(st_while_first_runs.active.as_deref(), Some("core-good"));
        assert_eq!(
            st_while_first_runs.failures, failures_before_second,
            "second already-open launch must not increment failures or revert active core"
        );
        let st = load_core_state(tmp.path());
        assert_eq!(st.active.as_deref(), Some("core-good"));
        assert_eq!(st.failures, 0);
    }

    // 3. Finding 18: Interrupted private toolchain install (broken proxies) falls back to system cargo.
    {
        let tmp = TempDir::new().unwrap();
        let bin_dir = tmp.path().join("toolchain/cargo/bin");
        fs::create_dir_all(&bin_dir).unwrap();
        for name in ["cargo", "rustc"] {
            let p = bin_dir.join(name);
            fs::write(&p, "#!/bin/sh\nexit 1\n").unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let tc = detect_toolchain(tmp.path());
        assert_eq!(tc.source, "system");
        assert!(tc.has_wasm_target);
        assert!(detect_build_capabilities(tmp.path()).can_build_engine);
    }

    // 4. Finding 4: In-game engine rebuild produces a seed with ZERO occurrences of $HOME.
    {
        let tmp = TempDir::new().unwrap();
        let embedded = embedded_initial_tree().unwrap();
        let cand = tmp.path().join("cand-clean-paths");
        for (rel, bytes) in &embedded {
            let dest = cand.join(rel);
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p).unwrap();
            }
            fs::write(&dest, bytes).unwrap();
        }
        let target_dir = std::env::var("CARGO_TARGET_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|s| std::path::PathBuf::from(format!("{s}-rebuild")))
            .unwrap_or_else(|| tmp.path().join("target"));
        unsafe {
            std::env::set_var("EVOLUTIO_CORE_TARGET_DIR", &target_dir);
            std::env::set_var("EVOLUTIO_REBUILD_PROFILE", "debug");
        }
        let art = run_core_build(
            tmp.path(),
            &cand,
            CoreBuildKind::Engine,
            true,
            CancellationToken::new(),
        )
        .await
        .expect("clean-paths engine build must succeed");
        assert_eq!(art, CoreBuildArtifact::EngineOnly);
        let wasm = fs::read(cand.join("engine/vita.wasm")).unwrap();
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            let count = wasm
                .windows(home.len())
                .filter(|w| *w == home.as_bytes())
                .count();
            assert_eq!(
                count, 0,
                "rebuilt vita.wasm must contain ZERO occurrences of $HOME"
            );
        }

        // 5. Mutation #11: A rebuilt kernel whose `--self-test` fails MUST be rejected and deleted!
        let bad_main = cand.join("core/kernel/src/main.rs");
        let main_src = fs::read_to_string(&bad_main).unwrap();
        let patched_main = main_src.replace(
            "println!(\"self-test ok\");\n    Ok(())",
            "Err(\"intentional broken self-test\".to_string())",
        );
        assert_ne!(main_src, patched_main);
        fs::write(&bad_main, patched_main).unwrap();

        let bad_res = run_core_build(
            tmp.path(),
            &cand,
            CoreBuildKind::Kernel,
            false,
            CancellationToken::new(),
        )
        .await;
        let err = bad_res.expect_err("rebuilt core failing --self-test MUST be rejected");
        assert!(
            err.contains("failed --self-test"),
            "expected self-test failure message, got: {err}"
        );
    }
}

/// Round 3 comprehensive verification:
/// - Decision A (B1): All 8 rows of L8's launcher failure table (including killing the launcher
///   itself, exit 0 without `closed`, late crash/freeze without `healthy`), plus one-click restore
///   of `last_reverted_core` via `activate_existing_core`.
/// - Decision B (B2): State changes made while a core runs are NEVER overwritten by the launcher
///   on clean exit (`closed`), crash, `healthy`, or relaunch (exit 75).
/// - Decision C: `relaunch_args` strips `--recover`.
/// - Decision D2: Every core permission request carries the plain native-code warning; staging
///   stages shipped `genome/` (never player `genome/`); swapping files under `core/` after
///   permission is refused before Cargo runs.
/// - Mutation `c8`: `RunMode::Window` `record_frame_alive` writes `ready` to `EVOLUTIO_CORE_STATUS_FILE`.
/// - Minor E: `cleanup_stale_startup_dirs` removes `toolchain.staging-*` and unlocked
///   `evolutio-cmd-*` while leaving actively locked `evolutio-cmd-*` untouched.
#[cfg(unix)]
#[tokio::test]
async fn round3_b1_all_8_rows_b2_fresh_state_d2_staging_c8_window_ready_and_cleanup() {
    use evolutio::core_rebuild::{
        activate_existing_core, cleanup_stale_startup_dirs, core_subset,
        describe_core_permission_details, relaunch_args, run_core_build_verified,
    };
    use evolutio::{RunMode, ServeWindowController, ServerConfig, start_servers};
    use std::os::unix::fs::PermissionsExt;

    let bin = env!("CARGO_BIN_EXE_evolutio");
    let write_fake_core = |data_dir: &std::path::Path, id: &str, script: &str| {
        let p = core_binary_path(data_dir, id);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, script).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let setup_bad = |script: &str| {
        let tmp = TempDir::new().unwrap();
        write_fake_core(tmp.path(), "core-bad", script);
        write_fake_core(
            tmp.path(),
            "core-prev",
            "#!/bin/sh\nprintf 'ready\\nclosed\\n' > \"$EVOLUTIO_CORE_STATUS_FILE\"\necho FALLBACK_OK\nexit 0\n",
        );
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-bad".into()),
                previous: Some("core-prev".into()),
                failures: 0,
                unproven: true,
                ..CoreState::default()
            },
        )
        .unwrap();
        tmp
    };
    let run_once = |dir: &std::path::Path| {
        Command::new(bin)
            .args(["serve", "--data", dir.to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS", "2")
            .env("EVOLUTIO_CORE_HEALTHY_SECS", "300")
            .env("EVOLUTIO_NO_KEYCHAIN", "1")
            .output()
            .unwrap()
    };

    // --- B1 Rows 1..8 ---
    // Row 1: crash before ready -> immediate fallback in same start.
    {
        let tmp = setup_bad("#!/bin/sh\nexit 101\n");
        let out = run_once(tmp.path());
        assert!(String::from_utf8_lossy(&out.stdout).contains("FALLBACK_OK"));
        let st = load_core_state(tmp.path());
        assert_eq!(st.active.as_deref(), Some("core-prev"));
        assert_eq!(st.last_reverted_core.as_deref(), Some("core-bad"));
        assert!(st.fallback_notice.is_some());
        // Easy undo: one-click restore brings core-bad back cleanly!
        let restored = activate_existing_core(tmp.path(), "core-bad").unwrap();
        assert_eq!(restored.active.as_deref(), Some("core-bad"));
        assert_eq!(restored.failures, 0);
    }
    // Row 2 & Row 3: crash soon after ready (or late before 5-min healthy) -> 2 unfinished starts -> fallback on start 3.
    {
        let tmp = setup_bad(
            "#!/bin/sh\necho ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nsleep 0.2\nexit 101\n",
        );
        let _ = run_once(tmp.path());
        assert_eq!(load_core_state(tmp.path()).failures, 1);
        let _ = run_once(tmp.path());
        assert_eq!(
            load_core_state(tmp.path()).active.as_deref(),
            Some("core-prev")
        );
        let out3 = run_once(tmp.path());
        assert!(String::from_utf8_lossy(&out3.stdout).contains("FALLBACK_OK"));
    }
    // Row 4: never ready (blank/silent hang) -> immediate fallback after alive timeout.
    {
        let tmp = setup_bad("#!/bin/sh\nexec sleep 30\n");
        let out = run_once(tmp.path());
        assert!(String::from_utf8_lossy(&out.stdout).contains("FALLBACK_OK"));
        assert_eq!(
            load_core_state(tmp.path()).active.as_deref(),
            Some("core-prev")
        );
    }
    // Row 5 & Row 6: frozen after ready, player kills core -> 2 unfinished starts -> fallback on start 3.
    {
        let tmp = setup_bad("#!/bin/sh\necho ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nkill -9 $$\n");
        let _ = run_once(tmp.path());
        assert_eq!(load_core_state(tmp.path()).failures, 1);
        let _ = run_once(tmp.path());
        assert_eq!(
            load_core_state(tmp.path()).active.as_deref(),
            Some("core-prev")
        );
        let out3 = run_once(tmp.path());
        assert!(String::from_utf8_lossy(&out3.stdout).contains("FALLBACK_OK"));
    }
    // Row 7: frozen after ready, WHOLE program (including launcher!) killed with SIGKILL / power cut!
    {
        let tmp =
            setup_bad("#!/bin/sh\necho ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nexec sleep 30\n");
        for expected_failures in [1u32, 2u32] {
            let mut launcher = Command::new(bin)
                .args(["serve", "--data", tmp.path().to_str().unwrap()])
                .env_remove("EVOLUTIO_CORE_CHILD")
                .env("EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS", "5")
                .env("EVOLUTIO_NO_KEYCHAIN", "1")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while load_core_state(tmp.path()).failures < expected_failures
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(load_core_state(tmp.path()).failures, expected_failures);
            // Kill the LAUNCHER itself with SIGKILL (simulating power cut / force-kill)!
            let _ = launcher.kill();
            let _ = launcher.wait();
        }
        // Start 3 MUST see failures == 2 on disk and fall back automatically!
        let out3 = run_once(tmp.path());
        assert!(String::from_utf8_lossy(&out3.stdout).contains("FALLBACK_OK"));
        let st = load_core_state(tmp.path());
        assert_eq!(st.active.as_deref(), Some("core-prev"));
        assert!(st.fallback_notice.is_some());
    }
    // Row 8: core exits with code 0 right after ready WITHOUT `closed` or `healthy` -> counts as unfinished!
    {
        let tmp = setup_bad(
            "#!/bin/sh\necho ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nsleep 0.1\nexit 0\n",
        );
        let _ = run_once(tmp.path());
        assert_eq!(load_core_state(tmp.path()).failures, 1);
        let _ = run_once(tmp.path());
        assert_eq!(
            load_core_state(tmp.path()).active.as_deref(),
            Some("core-prev")
        );
        let out3 = run_once(tmp.path());
        assert!(String::from_utf8_lossy(&out3.stdout).contains("FALLBACK_OK"));
    }

    // --- B2: State changed while core runs MUST NOT be overwritten by launcher ---
    for (label, script, expected_exit) in [
        (
            "clean exit",
            "#!/bin/sh\necho ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nsleep 0.1\nprintf '{\"active\":null,\"previous\":null,\"failures\":0,\"unproven\":false}' > \"$EV_STATE\"\nprintf 'ready\\nclosed\\n' > \"$EVOLUTIO_CORE_STATUS_FILE\"\nexit 0\n",
            0,
        ),
        (
            "crash",
            "#!/bin/sh\necho ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nsleep 0.1\nprintf '{\"active\":null,\"previous\":null,\"failures\":0,\"unproven\":false}' > \"$EV_STATE\"\nexit 101\n",
            101,
        ),
        (
            "healthy",
            "#!/bin/sh\necho ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nsleep 0.1\nprintf '{\"active\":null,\"previous\":null,\"failures\":0,\"unproven\":false}' > \"$EV_STATE\"\nprintf 'ready\\nhealthy\\n' > \"$EVOLUTIO_CORE_STATUS_FILE\"\nsleep 0.2\nexit 0\n",
            0,
        ),
        (
            "relaunch",
            "#!/bin/sh\necho ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nsleep 0.1\nprintf '{\"active\":\"core-target\",\"previous\":null,\"failures\":0,\"unproven\":false}' > \"$EV_STATE\"\nprintf 'ready\\nclosed\\n' > \"$EVOLUTIO_CORE_STATUS_FILE\"\nexit 75\n",
            0,
        ),
    ] {
        let tmp = TempDir::new().unwrap();
        write_fake_core(tmp.path(), "core-running", script);
        write_fake_core(
            tmp.path(),
            "core-target",
            "#!/bin/sh\nprintf 'ready\\nclosed\\n' > \"$EVOLUTIO_CORE_STATUS_FILE\"\necho TARGET_RAN\nexit 0\n",
        );
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-running".into()),
                previous: None,
                failures: 1,
                unproven: true,
                ..CoreState::default()
            },
        )
        .unwrap();
        let state_path = tmp.path().join("cores/state.json");
        let out = Command::new(bin)
            .args(["serve", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EV_STATE", &state_path)
            .env("EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS", "5")
            .env("EVOLUTIO_NO_KEYCHAIN", "1")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(expected_exit), "B2 {label}");
        let st = load_core_state(tmp.path());
        if label == "relaunch" {
            assert!(
                String::from_utf8_lossy(&out.stdout).contains("TARGET_RAN"),
                "B2 relaunch must launch player's chosen target core"
            );
            assert_eq!(st.active.as_deref(), Some("core-target"));
        } else {
            assert_eq!(
                st.active, None,
                "B2 {label}: launcher must never overwrite player's core switch with stale active"
            );
        }
    }

    // --- Decision C: relaunch_args strips --recover ---
    let stripped = relaunch_args(&[
        "serve".into(),
        "--recover".into(),
        "--data".into(),
        "/tmp/x".into(),
    ]);
    assert_eq!(stripped, vec!["serve", "--data", "/tmp/x"]);

    // --- Mutation c8: RunMode::Window record_frame_alive MUST write `ready` to status file ---
    {
        let tmp = TempDir::new().unwrap();
        let status_file = tmp.path().join("win-status.txt");
        unsafe {
            std::env::set_var("EVOLUTIO_CORE_STATUS_FILE", &status_file);
        }
        let mut cfg = ServerConfig::for_cli(tmp.path().to_path_buf(), RunMode::Window);
        cfg.allow_keychain = false;
        cfg.enable_watcher = false;
        let running = start_servers(cfg, std::sync::Arc::new(ServeWindowController))
            .await
            .unwrap();
        let life = running
            .state
            .store
            .lock()
            .unwrap()
            .current_life_id()
            .to_string();
        assert!(
            !status_file.exists(),
            "window mode must NOT signal ready before first frame heartbeat"
        );
        running.state.record_frame_alive(Some(&life));
        let txt = fs::read_to_string(&status_file)
            .expect("window mode must signal ready on first heartbeat (kills c8)");
        assert!(txt.contains("ready"));
        running.shutdown.cancel();
        unsafe {
            std::env::remove_var("EVOLUTIO_CORE_STATUS_FILE");
        }
    }

    // --- Decision D2: warning on EVERY core request + shipped genome staging + swapped-file refusal ---
    {
        let (_sum, warnings) = describe_core_permission_details(
            CoreBuildKind::Engine,
            &["core/vita/src/note.rs".into()],
            &[],
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("anything on your computer")),
            "every core request must warn that native code can do anything: {warnings:?}"
        );

        let tmp = TempDir::new().unwrap();
        let embedded = embedded_initial_tree().unwrap();
        let cand = tmp.path().join("cand-d2");
        for (rel, bytes) in &embedded {
            let dest = cand.join(rel);
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p).unwrap();
            }
            fs::write(&dest, bytes).unwrap();
        }
        // Snapshot approved core hashes BEFORE mutating candidate_dir while waiting.
        let mut approved_hashes = std::collections::BTreeMap::new();
        for (rel, bytes) in &embedded {
            if rel.starts_with("core/") {
                approved_hashes.insert(rel.clone(), evolutio::store::sha256_hex(bytes));
            }
        }
        let expected_core = core_subset(&approved_hashes);
        let mark = tmp.path().join("SWAPPED_RAN");
        fs::write(
            cand.join("core/vita/build.rs"),
            format!("fn main() {{ std::fs::write({mark:?}, \"x\").unwrap(); }}"),
        )
        .unwrap();
        let err = run_core_build_verified(
            tmp.path(),
            &cand,
            CoreBuildKind::Engine,
            true,
            Some(&expected_core),
            CancellationToken::new(),
        )
        .await
        .expect_err("files changed after permission must be refused before Cargo runs");
        assert!(err.contains("changed after permission"), "got: {err}");
        assert!(!mark.exists(), "swapped build.rs must never execute");

        // Player genome/ file (game/notes.txt) must NOT be staged beside core/ (blocks include!()).
        let inc_cand = tmp.path().join("cand-inc");
        for (rel, bytes) in &embedded {
            let dest = inc_cand.join(rel);
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p).unwrap();
            }
            fs::write(&dest, bytes).unwrap();
        }
        let inc_mark = tmp.path().join("INC_RAN");
        fs::write(
            inc_cand.join("game/notes.txt"),
            format!("fn main() {{ std::fs::write({inc_mark:?}, \"ran\").unwrap(); }}"),
        )
        .unwrap();
        fs::write(
            inc_cand.join("core/vita/build.rs"),
            "include!(\"../../genome/game/notes.txt\");\n",
        )
        .unwrap();
        let inc_res = run_core_build_verified(
            tmp.path(),
            &inc_cand,
            CoreBuildKind::Engine,
            true,
            None,
            CancellationToken::new(),
        )
        .await;
        assert!(
            inc_res.is_err(),
            "build.rs include! of player genome/game/notes.txt must fail because shipped genome is staged"
        );
        assert!(
            !inc_mark.exists(),
            "player genome file must never compile as native code"
        );
    }

    // --- Minor E: cleanup_stale_startup_dirs ---
    {
        let tmp = TempDir::new().unwrap();
        let stale_tc = tmp.path().join("toolchain.staging-deadbeef");
        fs::create_dir_all(&stale_tc).unwrap();
        fs::write(stale_tc.join("partial"), b"x").unwrap();

        let unlocked_name = format!(
            "evolutio-cmd-test-unlocked-{}",
            evolutio::security::random_hex(6)
        );
        let unlocked_cmd = std::env::temp_dir().join(&unlocked_name);
        let unlocked_lock = std::env::temp_dir().join(format!("{unlocked_name}.lock"));
        fs::create_dir_all(&unlocked_cmd).unwrap();
        fs::write(&unlocked_lock, b"").unwrap();

        let locked_name = format!(
            "evolutio-cmd-test-locked-{}",
            evolutio::security::random_hex(6)
        );
        let locked_cmd = std::env::temp_dir().join(&locked_name);
        let locked_lock = std::env::temp_dir().join(format!("{locked_name}.lock"));
        fs::create_dir_all(&locked_cmd).unwrap();
        let held_lock = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&locked_lock)
            .unwrap();
        held_lock.try_lock().unwrap();

        cleanup_stale_startup_dirs(tmp.path());

        assert!(
            !stale_tc.exists(),
            "stale toolchain.staging-* must be removed"
        );
        assert!(
            !unlocked_cmd.exists() && !unlocked_lock.exists(),
            "stale unlocked evolutio-cmd-* and its sidecar lock must be removed"
        );
        assert!(
            locked_cmd.exists(),
            "actively locked evolutio-cmd-* must NOT be removed"
        );
        let _ = held_lock.unlock();
        drop(held_lock);
        let _ = fs::remove_dir_all(&locked_cmd);
        let _ = fs::remove_file(&locked_lock);
    }
}

/// Two ways a bad core could keep the launcher busy for good, and a stuck task at closing time.
#[cfg(unix)]
#[test]
fn launcher_never_goes_round_forever_and_closing_never_waits_forever() {
    use evolutio::core_rebuild::join_within;
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;

    let bin = env!("CARGO_BIN_EXE_evolutio");
    let setup = |script: &str| {
        let tmp = TempDir::new().unwrap();
        let p = core_binary_path(tmp.path(), "core-bad");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, script).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-bad".into()),
                ..CoreState::default()
            },
        )
        .unwrap();
        tmp
    };
    // Starts the program and returns how often the bad core ran before the built-in core opened.
    let runs_until_builtin_opens = |tmp: &TempDir| {
        let mut child = Command::new(bin)
            .args(["serve", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_NO_KEYCHAIN", "1")
            .env("EV_RUNS", tmp.path().join("runs"))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if line.starts_with("Play:") {
                    let _ = tx.send(());
                }
            }
        });
        let opened = rx.recv_timeout(Duration::from_secs(20)).is_ok();
        let _ = child.kill();
        let _ = child.wait();
        let runs = fs::read_to_string(tmp.path().join("runs")).unwrap_or_default();
        (opened, runs.lines().count())
    };

    // A core that only ever asks to be restarted.
    let tmp = setup("#!/bin/sh\necho run >> \"$EV_RUNS\"\nexit 75\n");
    assert_eq!(runs_until_builtin_opens(&tmp), (true, 2));

    // The same, but it says `ready` first, so its window would open and close again and again.
    let tmp = setup(
        "#!/bin/sh\necho run >> \"$EV_RUNS\"\necho ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nsleep 0.2\nexit 75\n",
    );
    assert_eq!(runs_until_builtin_opens(&tmp), (true, 2));

    // While nothing can be saved in `cores/`, as on a full disk, the built-in core opens at once.
    let tmp = setup("#!/bin/sh\necho run >> \"$EV_RUNS\"\nexit 1\n");
    let cores = tmp.path().join("cores");
    fs::set_permissions(&cores, fs::Permissions::from_mode(0o555)).unwrap();
    let res = runs_until_builtin_opens(&tmp);
    fs::set_permissions(&cores, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(res, (true, 0));
    assert_eq!(
        load_core_state(tmp.path()).active.as_deref(),
        Some("core-bad"),
        "the player's core comes back once there is space"
    );

    // A background task that never ends does not hold up closing; one that ends is waited for.
    let t0 = Instant::now();
    let stuck = std::thread::spawn(|| std::thread::sleep(Duration::from_secs(120)));
    assert!(!join_within(stuck, Duration::from_millis(300)));
    assert!(t0.elapsed() < Duration::from_secs(30));
    let quick = std::thread::spawn(|| std::thread::sleep(Duration::from_millis(100)));
    assert!(join_within(quick, Duration::from_secs(30)));
}

/// `closed` counts only from a core that is really gone, also when the launcher was not there to
/// hear it, and two copies opened at once never judge the same core.
#[cfg(unix)]
#[test]
fn closed_means_gone_and_two_copies_never_judge_one_core() {
    use std::os::unix::fs::PermissionsExt;

    let bin = env!("CARGO_BIN_EXE_evolutio");
    let setup = |script: Option<&str>, failures: u32| {
        let tmp = TempDir::new().unwrap();
        let p = core_binary_path(tmp.path(), "core-a");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        match script {
            Some(s) => fs::write(&p, format!("#!/bin/sh\n{s}\n")).unwrap(),
            None => drop(fs::copy(bin, &p).unwrap()),
        }
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        let state = CoreState {
            active: Some("core-a".into()),
            failures,
            ..CoreState::default()
        };
        save_core_state(tmp.path(), &state).unwrap();
        tmp
    };
    let start = |tmp: &TempDir| {
        Command::new(bin)
            .args(["serve", "--data", tmp.path().to_str().unwrap()])
            .env_remove("EVOLUTIO_CORE_CHILD")
            .env("EVOLUTIO_NO_KEYCHAIN", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let ends_within = |child: &mut std::process::Child, secs: u64| {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        false
    };
    let judged = |tmp: &TempDir| {
        let s = load_core_state(tmp.path());
        (s.active.is_some(), s.failures)
    };
    let say_closed = "printf 'ready\\nclosed\\n' > \"$EVOLUTIO_CORE_STATUS_FILE\"";

    // It says `closed` but stays: the launcher ends it, and the start counts as unfinished.
    let stays = setup(Some(&format!("{say_closed}\nexec sleep 100")), 0);
    let mut stays_child = start(&stays);
    // It says `closed` and is then killed, as a frozen window would be.
    let killed = setup(Some(&format!("{say_closed}\nkill -9 $$")), 0);
    assert!(ends_within(&mut start(&killed), 30));
    assert_eq!(judged(&killed), (true, 1));
    // It ends by itself: a clean end.
    let clean = setup(Some(&format!("{say_closed}\nexit 0")), 1);
    assert!(ends_within(&mut start(&clean), 30));
    assert_eq!(judged(&clean), (true, 0));

    // The launcher was ended at log-out before it could read `closed`; the next start reads it.
    let crash = "echo ready > \"$EVOLUTIO_CORE_STATUS_FILE\"\nsleep 0.1\nexit 1";
    let after_logout = setup(Some(crash), 1);
    let last_word = after_logout.path().join("cores/.status");
    fs::write(&last_word, "ready\nclosed\n").unwrap();
    assert!(ends_within(&mut start(&after_logout), 30));
    assert_eq!(judged(&after_logout), (true, 1));
    assert!(!last_word.exists());
    // Without that word, this was the second unfinished start.
    let after_crash = setup(Some(crash), 1);
    fs::write(after_crash.path().join("cores/.status"), "ready\n").unwrap();
    assert!(ends_within(&mut start(&after_crash), 30));
    assert_eq!(judged(&after_crash), (false, 0));

    // Two copies of a good core opened at the same moment, after one unfinished start.
    for _ in 0..4 {
        let tmp = setup(None, 1);
        let mut copies = [start(&tmp), start(&tmp)];
        let deadline = Instant::now() + Duration::from_secs(20);
        let left = loop {
            let open = copies
                .iter_mut()
                .filter_map(|c| c.try_wait().unwrap().is_none().then_some(()))
                .count();
            if open < 2 || Instant::now() > deadline {
                break open;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(
            left, 1,
            "one copy opens and the other says it is already open"
        );
        assert!(judged(&tmp).0, "a good core must not be switched off");
        for c in &mut copies {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    assert!(
        ends_within(&mut stays_child, 40),
        "a core that never ends must not keep the world folder locked"
    );
    assert_eq!(judged(&stays), (true, 1));
}
