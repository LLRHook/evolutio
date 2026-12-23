use std::collections::BTreeMap;
use std::fs;
use std::process::Command;
use std::time::{Duration, Instant};

use evolutio::core_rebuild::{
    CoreBuildArtifact, CoreBuildKind, CoreState, DEFAULT_ALIVE_TIMEOUT_SECS, activate_rebuilt_core,
    activate_rebuilt_core_for_tree, classify_core_changes, core_binary_path, core_tree_hash,
    detect_toolchain, load_core_state, run_core_build, save_core_state, sync_core_for_life,
    trim_compiler_errors,
};
use evolutio::embed::embedded_initial_tree;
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
            "#!/bin/sh\necho alive > \"$EVOLUTIO_READY_FILE\"\necho PREVIOUS_CORE_RUNNING\nexit 0\n",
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
                previous: None,
                failures: 0,
                unproven: false,
                by_core_hash: BTreeMap::new(),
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
            "#!/bin/sh\necho alive > \"$EVOLUTIO_READY_FILE\"\necho PREVIOUS_AFTER_HANG\nexit 0\n",
        );
        write_fake_core(tmp.path(), "core-hang", "#!/bin/sh\nexec sleep 60\n");
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-prev-ok".into()),
                previous: None,
                failures: 0,
                unproven: false,
                by_core_hash: BTreeMap::new(),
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
            "#!/bin/sh\necho alive > \"$EVOLUTIO_READY_FILE\"\necho PREVIOUS_AFTER_TWICE\nexit 0\n",
        );
        write_fake_core(tmp.path(), "core-flaky", "#!/bin/sh\nexit 1\n");
        save_core_state(
            tmp.path(),
            &CoreState {
                active: Some("core-flaky".into()),
                previous: Some("core-prev-ok".into()),
                failures: 0,
                unproven: false,
                by_core_hash: BTreeMap::new(),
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

    let switched_to_a = sync_core_for_life(tmp.path(), &tree_a).unwrap();
    assert!(switched_to_a, "returning to life A must switch to core-a");
    assert_eq!(
        load_core_state(tmp.path()).active.as_deref(),
        Some("core-a")
    );

    // Returning to a life with the embedded built-in core switches back to builtin (None).
    let embedded = embedded_initial_tree().unwrap();
    let mut builtin_tree = BTreeMap::new();
    for (p, bytes) in &embedded {
        if p.starts_with("core/") {
            builtin_tree.insert(p.clone(), evolutio::store::sha256_hex(bytes));
        }
    }
    let switched_builtin = sync_core_for_life(tmp.path(), &builtin_tree).unwrap();
    assert!(
        switched_builtin,
        "returning to built-in life must switch back to builtin core"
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
