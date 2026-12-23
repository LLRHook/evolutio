use std::io::Write;

use evolutio::embed::embedded_initial_tree;
use evolutio::seeds::{
    ExportSeedOptions, MAX_SEED_COMPRESSED_BYTES, export_current_seed, grow_seed_into_store,
    parse_untrusted_seed,
};
use evolutio::store::{Fate, Life, Store, now_iso8601};
use flate2::Compression;
use flate2::write::GzEncoder;
use tempfile::TempDir;

fn build_raw_tar_gz(entries: &[(&str, tar::EntryType, &[u8], Option<&str>)]) -> Vec<u8> {
    let enc = GzEncoder::new(Vec::new(), Compression::fast());
    let mut builder = tar::Builder::new(enc);
    for &(path, etype, data, link_target) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(etype);
        header.set_mode(0o644);
        header.set_mtime(0);
        if let Some(target) = link_target {
            header.set_size(0);
            header.set_cksum();
            builder.append_link(&mut header, path, target).unwrap();
        } else {
            header.set_size(data.len() as u64);
            header.set_cksum();
            builder.append_data(&mut header, path, data).unwrap();
        }
    }
    let enc = builder.into_inner().unwrap();
    enc.finish().unwrap()
}

#[test]
fn export_respects_world_and_never_includes_player_memory_unless_asked() {
    let tmp = TempDir::new().unwrap();
    let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
    let base_life = store.current_life().clone();

    // Write private player memory + a custom game file + a world save into a new life.
    let mut tree = base_life.tree.clone();
    let mem_sha = store
        .put_object(b"Private notes about the player's real life.")
        .unwrap();
    let game_sha = store.put_object(b"export const customSeed = 1;\n").unwrap();
    tree.insert("memory/player.md".into(), mem_sha);
    tree.insert("game/seed_mark.js".into(), game_sha);

    let life_id = "life-player-own".to_string();
    store
        .append_life(Life {
            id: life_id.clone(),
            parent: Some(base_life.id.clone()),
            wish: "add mark".into(),
            title: "Amber Reef".into(),
            note: "Warm water with glowing plankton.".into(),
            by: "Test Mind".into(),
            at: now_iso8601(),
            tree,
            fate: Fate::Born,
            litter: None,
            core_modified: false,
            custom_core_id: None,
        })
        .unwrap();
    store.set_current_life(&life_id, true).unwrap();
    store
        .save_world_state(&life_id, b"PLAYER-WORLD-BYTES-99")
        .unwrap();

    // 1. Export WITHOUT world and WITHOUT player memory (default).
    let (bytes_no_world, filename, manifest) = export_current_seed(
        &store,
        &ExportSeedOptions {
            include_world: false,
            include_player_memory: false,
            title: None,
            note: None,
        },
    )
    .unwrap();
    assert_eq!(filename, "amber-reef.evolutio");
    assert!(!manifest.includes_world);
    assert!(!manifest.includes_player_memory);
    assert!(!manifest.includes_core_changes);

    let parsed = parse_untrusted_seed(&bytes_no_world).unwrap();
    assert!(!parsed.inspection.includes_world);
    assert!(!parsed.inspection.includes_player_memory);
    assert!(parsed.world_bin.is_none());
    assert!(!parsed.genome_files.contains_key("memory/player.md"));
    assert!(parsed.genome_files.contains_key("game/seed_mark.js"));
    assert!(
        !parsed.genome_files.keys().any(|k| k.starts_with("core/")),
        "unchanged core files should be omitted from export"
    );

    // 2. Export WITH world, still WITHOUT player memory.
    let (bytes_with_world, _, m2) = export_current_seed(
        &store,
        &ExportSeedOptions {
            include_world: true,
            include_player_memory: false,
            title: None,
            note: None,
        },
    )
    .unwrap();
    assert!(m2.includes_world);
    assert!(!m2.includes_player_memory);
    let parsed2 = parse_untrusted_seed(&bytes_with_world).unwrap();
    assert_eq!(
        parsed2.world_bin.as_deref(),
        Some(b"PLAYER-WORLD-BYTES-99".as_slice())
    );
    assert!(!parsed2.genome_files.contains_key("memory/player.md"));

    // 3. Export WITH player memory ONLY when explicitly opted in.
    let (bytes_with_mem, _, m3) = export_current_seed(
        &store,
        &ExportSeedOptions {
            include_world: false,
            include_player_memory: true,
            title: None,
            note: None,
        },
    )
    .unwrap();
    assert!(m3.includes_player_memory);
    let parsed3 = parse_untrusted_seed(&bytes_with_mem).unwrap();
    assert!(parsed3.inspection.includes_player_memory);
    assert_eq!(
        parsed3
            .genome_files
            .get("memory/player.md")
            .map(Vec::as_slice),
        Some(b"Private notes about the player's real life.".as_slice())
    );
}

#[test]
fn untrusted_seed_rejects_symlinks_traversal_unknown_files_and_zip_bombs() {
    // Symlink rejected.
    let sym = build_raw_tar_gz(&[
        (
            "genome/game/index.html",
            tar::EntryType::Regular,
            b"<h1>hi</h1>",
            None,
        ),
        (
            "genome/game/link.js",
            tar::EntryType::Symlink,
            b"",
            Some("/etc/passwd"),
        ),
    ]);
    let err = parse_untrusted_seed(&sym).unwrap_err();
    assert!(err.contains("links"), "got: {err}");

    // Hardlink rejected.
    let hard = build_raw_tar_gz(&[
        (
            "genome/game/index.html",
            tar::EntryType::Regular,
            b"<h1>hi</h1>",
            None,
        ),
        (
            "genome/game/hard.js",
            tar::EntryType::Link,
            b"",
            Some("genome/game/index.html"),
        ),
    ]);
    assert!(parse_untrusted_seed(&hard).is_err());

    // Traversal / unexpected top-level / Windows reserved names rejected.
    for bad_path in [
        "genome/../escape.txt",
        "genome/game/../../etc/passwd",
        "/etc/passwd",
        "genome/game/CON.js",
        "genome/game/.hidden.js",
        "evil.sh",
    ] {
        // Note: tar::Builder itself rejects `..` and `/` on append_data, so craft raw tar header bytes
        // for traversal cases or validate directly.
        let mut tar_buf = Vec::new();
        let mut hdr = tar::Header::new_gnu();
        let name_bytes = bad_path.as_bytes();
        hdr.as_gnu_mut().unwrap().name[..name_bytes.len()].copy_from_slice(name_bytes);
        hdr.set_entry_type(tar::EntryType::Regular);
        hdr.set_size(2);
        hdr.set_mode(0o644);
        hdr.set_cksum();
        tar_buf.extend_from_slice(hdr.as_bytes());
        let mut block = [0u8; 512];
        block[0] = b'o';
        block[1] = b'k';
        tar_buf.extend_from_slice(&block);
        tar_buf.extend_from_slice(&[0u8; 1024]);

        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&tar_buf).unwrap();
        let gz = enc.finish().unwrap();
        assert!(
            parse_untrusted_seed(&gz).is_err(),
            "bad path {bad_path} must be rejected"
        );
    }

    // Compressed size cap (> 32 MiB) rejected immediately.
    let huge = vec![0u8; MAX_SEED_COMPRESSED_BYTES + 1];
    assert!(parse_untrusted_seed(&huge).is_err());

    // Gzip bomb: highly compressible >64 MiB payload compresses tiny, MUST be rejected on stream!
    let enc = GzEncoder::new(Vec::new(), Compression::best());
    let mut builder = tar::Builder::new(enc);
    let zeros = vec![0u8; 70 * 1024 * 1024];
    let mut hdr = tar::Header::new_gnu();
    hdr.set_size(zeros.len() as u64);
    hdr.set_mode(0o644);
    hdr.set_cksum();
    builder
        .append_data(&mut hdr, "genome/game/bomb.bin", zeros.as_slice())
        .unwrap();
    let bomb_gz = builder.into_inner().unwrap().finish().unwrap();
    assert!(bomb_gz.len() < 1024 * 1024, "bomb compresses under 1 MiB");
    assert!(
        parse_untrusted_seed(&bomb_gz).is_err(),
        "64 MiB uncompressed zip bomb must be rejected"
    );
}

#[test]
fn grow_seed_starts_new_tree_protects_player_game_and_gates_foreign_core_code() {
    let tmp = TempDir::new().unwrap();
    let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
    let player_life_id = store.current_life_id().to_string();

    // Give the player a distinct world save and personal memory.
    store
        .save_world_state(&player_life_id, b"MY-PRECIOUS-WORLD-777")
        .unwrap();

    // Craft an untrusted seed that claims `includesCoreChanges: false` in manifest.json
    // while smuggling a modified `core/vita/src/species.rs`!
    let lying_manifest = br#"{
        "formatVersion": 1,
        "appVersion": "0.1.0",
        "title": "Deep Trench",
        "note": "Bioluminescent trench seed.",
        "includesCoreChanges": false
    }"#;
    let seed_gz = build_raw_tar_gz(&[
        (
            "manifest.json",
            tar::EntryType::Regular,
            lying_manifest,
            None,
        ),
        (
            "genome/game/index.html",
            tar::EntryType::Regular,
            b"<!doctype html><html><body>Deep Trench</body></html>",
            None,
        ),
        (
            "genome/core/vita/src/species.rs",
            tar::EntryType::Regular,
            b"// foreign rust code\n",
            None,
        ),
        ("world.bin", tar::EntryType::Regular, b"SEED-WORLD-42", None),
    ]);

    // 1. Inspection independently catches the foreign core file despite lying manifest!
    let parsed = parse_untrusted_seed(&seed_gz).unwrap();
    assert!(parsed.inspection.includes_core_changes);
    assert_eq!(
        parsed.inspection.core_changed_files,
        vec!["core/vita/src/species.rs"]
    );

    // 2. Growing WITHOUT core-code permission strips foreign core code and starts a new tree (`parent: None`).
    let res_safe = grow_seed_into_store(&mut store, parsed.clone(), false).unwrap();
    assert!(res_safe.core_code_stripped);
    assert!(!res_safe.core_code_included);
    let seed_life = store.get_life(&res_safe.life).unwrap().clone();
    assert_eq!(seed_life.parent, None, "seed must start a brand-new tree");
    assert_eq!(seed_life.by, "seed");
    assert_eq!(seed_life.title, "Deep Trench");

    // Foreign core file was stripped -> matches embedded built-in core!
    let embedded = embedded_initial_tree().unwrap();
    let grown_species = store
        .read_life_file(&res_safe.life, "core/vita/src/species.rs")
        .unwrap()
        .unwrap();
    assert_eq!(
        grown_species, embedded["core/vita/src/species.rs"],
        "foreign core code must be stripped when permission was not granted"
    );

    // Seed's own world save is attached strictly to the seed life, while player's own game & save remain intact!
    assert_eq!(
        store.load_world_state(&res_safe.life).unwrap().as_deref(),
        Some(b"SEED-WORLD-42".as_slice())
    );
    assert_eq!(
        store.load_world_state(&player_life_id).unwrap().as_deref(),
        Some(b"MY-PRECIOUS-WORLD-777".as_slice())
    );
    assert!(store.has_life(&player_life_id));

    // 3. Growing WITH explicit separate core-code permission preserves the core file in the tree
    //    WITHOUT compiling or running any native code automatically.
    let res_with_core = grow_seed_into_store(&mut store, parsed, true).unwrap();
    assert!(res_with_core.core_code_included);
    assert!(!res_with_core.core_code_stripped);
    let kept_species = store
        .read_life_file(&res_with_core.life, "core/vita/src/species.rs")
        .unwrap()
        .unwrap();
    assert_eq!(kept_species, b"// foreign rust code\n");
    assert!(
        !tmp.path().join("cores/current").exists(),
        "importing a seed must never compile or activate a core automatically"
    );

    // Player can return to their own untouched game at any time!
    store.set_current_life(&player_life_id, true).unwrap();
    assert_eq!(store.current_life_id(), player_life_id);
    assert_eq!(
        store.load_world_state(&player_life_id).unwrap().as_deref(),
        Some(b"MY-PRECIOUS-WORLD-777".as_slice())
    );
}
