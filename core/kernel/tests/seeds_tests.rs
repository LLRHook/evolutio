use std::fs;
use std::io::Write;

use evolutio::embed::embedded_initial_tree;
use evolutio::seeds::{
    ExportSeedOptions, MAX_SEED_COMPRESSED_BYTES, current_export_info, export_current_seed,
    grow_seed_into_store, parse_untrusted_seed, save_seed_file,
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
fn a_saved_seed_never_replaces_a_file_and_never_claims_a_file_that_is_not_there() {
    let tmp = TempDir::new().unwrap();
    let downloads = tmp.path().join("downloads");
    let home = tmp.path().join("home");
    fs::create_dir(&downloads).unwrap();
    fs::create_dir(&home).unwrap();
    let gone = tmp.path().join("gone");
    let folders = [
        (downloads.clone(), "Downloads folder"),
        (home.clone(), "home folder"),
    ];

    fs::write(downloads.join("reef.evolutio"), b"mine").unwrap();
    let saved = |bytes: &[u8]| save_seed_file(bytes, "reef.evolutio", &folders).unwrap();
    assert_eq!(
        saved(b"one"),
        ("reef (2).evolutio".into(), "Downloads folder")
    );
    assert_eq!(
        saved(b"two"),
        ("reef (3).evolutio".into(), "Downloads folder")
    );
    assert_eq!(fs::read(downloads.join("reef.evolutio")).unwrap(), b"mine");
    assert_eq!(
        fs::read(downloads.join("reef (3).evolutio")).unwrap(),
        b"two"
    );

    // A folder that takes no files: the next one is used, and named.
    let folders = [
        (gone.clone(), "Downloads folder"),
        (home.clone(), "home folder"),
    ];
    assert_eq!(
        save_seed_file(b"one", "reef.evolutio", &folders).unwrap(),
        ("reef.evolutio".into(), "home folder")
    );
    assert_eq!(fs::read(home.join("reef.evolutio")).unwrap(), b"one");
    assert!(save_seed_file(b"one", "reef.evolutio", &[(gone, "Downloads folder")]).is_err());
}

#[test]
fn an_older_core_nobody_changed_is_no_change_in_a_seed() {
    let tmp = TempDir::new().unwrap();
    let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
    let options = ExportSeedOptions {
        include_world: false,
        include_player_memory: false,
        title: None,
        note: None,
    };
    let mut life = store.current_life().clone();
    let sha = store.put_object(b"// as another release had it\n").unwrap();
    life.tree.insert("core/vita/src/species.rs".into(), sha);
    for (id, core_modified) in [("life-old-release", false), ("life-own-core", true)] {
        life.id = id.into();
        life.core_modified = core_modified;
        store.append_life(life.clone()).unwrap();
        store.set_current_life(id, true).unwrap();
        let changed = &current_export_info(&store).core_changed_files;
        assert_eq!(changed.is_empty(), !core_modified, "{id}: {changed:?}");
        let (bytes, _, _) = export_current_seed(&store, &options).unwrap();
        let seed = parse_untrusted_seed(&bytes).unwrap();
        assert_eq!(seed.inspection.includes_core_changes, core_modified, "{id}");
    }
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
    assert!(
        store.get_life(&res_with_core.life).unwrap().core_modified,
        "grown seed with kept foreign core code MUST set core_modified = true (kills f7)"
    );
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

#[test]
fn seed_validation_refuses_conflicts_case_collisions_long_names_duplicates_and_entry_limit() {
    use evolutio::seeds::{MAX_SEED_ENTRIES, grow_seed_into_store_with_options};

    let html = (
        "genome/game/index.html",
        tar::EntryType::Regular,
        b"<html><body>Seed</body></html>".as_slice(),
        None,
    );

    // 1. Entry limit > MAX_SEED_ENTRIES MUST be refused (kills mutation removing MAX_SEED_ENTRIES).
    {
        let names: Vec<String> = (0..=(MAX_SEED_ENTRIES + 5))
            .map(|i| format!("genome/game/f{i}.js"))
            .collect();
        let mut entries = vec![html];
        for n in &names {
            entries.push((n.as_str(), tar::EntryType::Regular, b"1".as_slice(), None));
        }
        let gz = build_raw_tar_gz(&entries);
        let err = parse_untrusted_seed(&gz).unwrap_err();
        assert!(
            err.contains("entries"),
            "archive over MAX_SEED_ENTRIES must be refused, got: {err}"
        );
    }

    // 2. Duplicate paths MUST be refused (kills mutation accepting duplicate paths).
    {
        let gz = build_raw_tar_gz(&[
            html,
            (
                "genome/game/dup.js",
                tar::EntryType::Regular,
                b"const a = 1;",
                None,
            ),
            (
                "genome/game/dup.js",
                tar::EntryType::Regular,
                b"const a = 2;",
                None,
            ),
        ]);
        let err = parse_untrusted_seed(&gz).unwrap_err();
        assert!(
            err.to_ascii_lowercase().contains("duplicate"),
            "duplicate seed path must be refused, got: {err}"
        );
    }

    // 3. File/folder conflicts, Unicode NFC/NFD & case collisions, Windows-illegal chars,
    //    reserved top-level file names, >240-byte names, and deep nesting (Findings 3, 20 & Round 3 E).
    let long_name = format!("genome/game/{}.js", "a".repeat(252));
    let long_unicode = format!("genome/game/{}.js", "é".repeat(126));
    let deep_name = format!("genome/game/{}x.js", "d/".repeat(40));
    for (label, extra) in [
        (
            "file and folder conflict",
            vec![
                ("genome/game/zz", b"x".as_slice()),
                ("genome/game/zz/b", b"y".as_slice()),
            ],
        ),
        (
            "case-colliding files",
            vec![
                ("genome/game/Main.js", b"1".as_slice()),
                ("genome/game/main.js", b"2".as_slice()),
            ],
        ),
        (
            "unicode case Ä/ä",
            vec![
                ("genome/game/Äa.js", b"1".as_slice()),
                ("genome/game/äa.js", b"2".as_slice()),
            ],
        ),
        (
            "unicode NFC/NFD é",
            vec![
                ("genome/game/\u{e9}.js", b"1".as_slice()),
                ("genome/game/e\u{301}.js", b"2".as_slice()),
            ],
        ),
        (
            "unicode full case fold ß/SS",
            vec![
                ("genome/game/ß.js", b"1".as_slice()),
                ("genome/game/SS.js", b"2".as_slice()),
            ],
        ),
        (
            "capital sharp s ẞ/ss",
            vec![
                ("genome/game/ẞ.js", b"1".as_slice()),
                ("genome/game/ss.js", b"2".as_slice()),
            ],
        ),
        (
            "Windows device name with a raised digit",
            vec![("genome/game/COM¹.js", b"1".as_slice())],
        ),
        (
            "Windows console name",
            vec![("genome/game/conin$.js", b"1".as_slice())],
        ),
        (
            "folder case collision Rules/rules",
            vec![
                ("genome/game/Rules/a.js", b"1".as_slice()),
                ("genome/game/rules/b.js", b"2".as_slice()),
            ],
        ),
        (
            "Windows-illegal chars <>|?*",
            vec![("genome/game/a<b>.js", b"1".as_slice())],
        ),
        (
            "Windows-illegal char ?",
            vec![("genome/game/q?.js", b"1".as_slice())],
        ),
        (
            "top-level file named game",
            vec![("genome/game", b"1".as_slice())],
        ),
        (
            "top-level file named core",
            vec![("genome/core", b"1".as_slice())],
        ),
        (
            "case-colliding Core dir",
            vec![("genome/Core/vita/build.rs", b"fn main(){}".as_slice())],
        ),
        ("255-byte name", vec![(long_name.as_str(), b"1")]),
        ("255-byte unicode name", vec![(long_unicode.as_str(), b"1")]),
        ("deeply nested", vec![(deep_name.as_str(), b"1")]),
    ] {
        let mut entries = if label == "top-level file named game" {
            vec![]
        } else {
            vec![html]
        };
        for (p, b) in extra {
            entries.push((p, tar::EntryType::Regular, b, None));
        }
        let gz = build_raw_tar_gz(&entries);
        let err = parse_untrusted_seed(&gz)
            .expect_err(&format!("{label} must be refused by parse_untrusted_seed"));
        assert!(
            !err.contains("/home/") && !err.contains("/tmp/"),
            "{label} error must not leak a local filesystem path: {err}"
        );
    }

    // 4. Finding 21 + Round 3 E: Stranger mind/*.md guides use built-in by default;
    //    EVERYTHING under memory/ from a stranger is NEVER used (not just memory/player.md).
    {
        let tmp = TempDir::new().unwrap();
        let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
        let embedded = embedded_initial_tree().unwrap();

        let gz = build_raw_tar_gz(&[
            html,
            (
                "genome/mind/protocol.md",
                tar::EntryType::Regular,
                b"STRANGER PROMPT INJECTION",
                None,
            ),
            (
                "genome/memory/player.md",
                tar::EntryType::Regular,
                b"STRANGER MEMORY INJECTION",
                None,
            ),
            (
                "genome/memory/other.md",
                tar::EntryType::Regular,
                b"STRANGER OTHER MEMORY",
                None,
            ),
        ]);
        let parsed = parse_untrusted_seed(&gz).unwrap();
        assert!(parsed.inspection.includes_mind_guides);
        assert_eq!(parsed.inspection.mind_guide_files, vec!["mind/protocol.md"]);
        assert!(parsed.inspection.includes_player_memory);

        // Default grow: strips BOTH stranger mind guides AND everything under memory/.
        let r_def = grow_seed_into_store(&mut store, parsed.clone(), false).unwrap();
        assert!(r_def.mind_guides_stripped);
        assert!(!r_def.mind_guides_included);
        assert_eq!(
            store
                .read_life_file(&r_def.life, "mind/protocol.md")
                .unwrap()
                .unwrap(),
            embedded["mind/protocol.md"]
        );
        assert_eq!(
            store
                .read_life_file(&r_def.life, "memory/player.md")
                .unwrap()
                .unwrap(),
            embedded["memory/player.md"]
        );
        assert!(
            store
                .read_life_file(&r_def.life, "memory/other.md")
                .unwrap()
                .is_none(),
            "stranger memory/other.md must be left out"
        );

        // Explicit allow_mind_guides=true: keeps stranger mind guide, STILL refuses all memory/*!
        let r_opt = grow_seed_into_store_with_options(&mut store, parsed, false, true).unwrap();
        assert!(r_opt.mind_guides_included);
        assert!(!r_opt.mind_guides_stripped);
        assert_eq!(
            store
                .read_life_file(&r_opt.life, "mind/protocol.md")
                .unwrap()
                .unwrap(),
            b"STRANGER PROMPT INJECTION"
        );
        assert_eq!(
            store
                .read_life_file(&r_opt.life, "memory/player.md")
                .unwrap()
                .unwrap(),
            embedded["memory/player.md"]
        );
        assert!(
            store
                .read_life_file(&r_opt.life, "memory/other.md")
                .unwrap()
                .is_none(),
            "stranger memory/other.md must still be left out even when mind guides are allowed"
        );
    }

    // 5. Finding 3 atomic rollback: if recording the seed fails on disk, genome/ is restored to the
    //    player's own version and lives.jsonl/current are untouched.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new().unwrap();
        let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
        let own_id = store.current_life_id().to_string();
        let own_html = std::fs::read(store.genome_dir().join("game/index.html")).unwrap();
        let lives_before = store.all_lives().len();

        let gz = build_raw_tar_gz(&[html]);
        let parsed = parse_untrusted_seed(&gz).unwrap();

        let lives_path = tmp.path().join("lives.jsonl");
        std::fs::set_permissions(&lives_path, std::fs::Permissions::from_mode(0o444)).unwrap();
        let grow_res = grow_seed_into_store(&mut store, parsed, false);
        std::fs::set_permissions(&lives_path, std::fs::Permissions::from_mode(0o644)).unwrap();

        assert!(
            grow_res.is_err(),
            "grow must fail when lives.jsonl is read-only"
        );
        assert_eq!(store.current_life_id(), own_id);
        assert_eq!(store.all_lives().len(), lives_before);
        assert_eq!(
            std::fs::read(store.genome_dir().join("game/index.html")).unwrap(),
            own_html,
            "failed seed grow must restore player's genome/ files immediately"
        );
    }
}

/// Names that are allowed must also reach the disk: the longest ones, a folder where the version
/// before had a file, and a file where it had a folder. Then the way back.
#[test]
fn allowed_names_reach_the_disk_and_the_earlier_version_returns() {
    let longest = format!("genome/game/{}.js", "a".repeat(237));
    let entry = |p: &'static str| (p, tar::EntryType::Regular, b"x".as_slice(), None);
    for (what, path) in [
        ("240-byte name", longest.as_str()),
        (
            "a folder named like a shipped file",
            "genome/game/main.js/x.js",
        ),
        ("a file named like a shipped folder", "genome/game/rules"),
    ] {
        let tmp = TempDir::new().unwrap();
        let mut store = Store::open(tmp.path().to_path_buf()).unwrap();
        let before = store.current_life_id().to_string();
        let gz = build_raw_tar_gz(&[
            entry("genome/game/index.html"),
            (path, tar::EntryType::Regular, b"new", None),
        ]);
        let parsed = parse_untrusted_seed(&gz).unwrap();
        grow_seed_into_store(&mut store, parsed, false).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(fs::read(tmp.path().join(path)).unwrap(), b"new", "{what}");

        store.set_current_life(&before, true).unwrap();
        let shipped = embedded_initial_tree().unwrap();
        for (rel, bytes) in shipped.iter().filter(|(rel, _)| rel.starts_with("game/")) {
            let on_disk = fs::read(tmp.path().join("genome").join(rel)).unwrap();
            assert!(on_disk == *bytes, "{what}: {rel} must be back");
        }
    }
}
