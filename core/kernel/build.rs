use std::fs::{self, File};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;

fn main() {
    println!("cargo:rerun-if-env-changed=EVOLUTIO_BUILD_CONTENT_HASH");
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("core/kernel must sit two levels under repo root")
        .to_path_buf();

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let bundle_path = out_dir.join("embedded_bundle.tar.gz");

    let file = File::create(&bundle_path).expect("create embedded_bundle.tar.gz");
    let encoder = GzEncoder::new(file, Compression::default());
    let mut builder = tar::Builder::new(encoder);

    let genome_dir = repo_root.join("genome");
    println!("cargo:rerun-if-changed={}", genome_dir.display());
    if genome_dir.exists() {
        add_dir_recursive(&mut builder, &genome_dir, Path::new(""), false);
    }

    let core_dir = repo_root.join("core");
    println!("cargo:rerun-if-changed={}", core_dir.display());
    if core_dir.exists() {
        add_dir_recursive(&mut builder, &core_dir, Path::new("core"), true);
    }

    let workspace_cargo = repo_root.join("Cargo.toml");
    if workspace_cargo.exists() {
        println!("cargo:rerun-if-changed={}", workspace_cargo.display());
        add_file(&mut builder, &workspace_cargo, Path::new("core/Cargo.toml"));
    }

    let workspace_lock = repo_root.join("Cargo.lock");
    if workspace_lock.exists() {
        println!("cargo:rerun-if-changed={}", workspace_lock.display());
        add_file(&mut builder, &workspace_lock, Path::new("core/Cargo.lock"));
    }

    // Embed THIRD-PARTY-LICENSES into OUT_DIR for Keeper `/third-party-licenses` AND into
    // `core/THIRD-PARTY-LICENSES` so in-game kernel rebuilds compile cleanly from staged core/.
    let licenses_src = [
        repo_root.join("THIRD-PARTY-LICENSES"),
        repo_root.join("core/THIRD-PARTY-LICENSES"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    let out_licenses = out_dir.join("THIRD-PARTY-LICENSES");
    if let Some(src) = licenses_src {
        println!("cargo:rerun-if-changed={}", src.display());
        fs::copy(&src, &out_licenses).expect("copy THIRD-PARTY-LICENSES to OUT_DIR");
        add_file(&mut builder, &src, Path::new("core/THIRD-PARTY-LICENSES"));
    } else {
        fs::write(
            &out_licenses,
            b"Third-party licence texts are bundled in THIRD-PARTY-LICENSES.\n",
        )
        .expect("write fallback THIRD-PARTY-LICENSES");
    }

    let encoder = builder.into_inner().expect("finish tar");
    encoder.finish().expect("finish gzip");
}

fn add_dir_recursive<W: std::io::Write>(
    builder: &mut tar::Builder<W>,
    src_dir: &Path,
    rel_prefix: &Path,
    is_core: bool,
) {
    let mut entries: Vec<_> = match fs::read_dir(src_dir) {
        Ok(rd) => rd.filter_map(Result::ok).collect(),
        Err(_) => return,
    };
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git"
            || name_str == ".DS_Store"
            || name_str == "node_modules"
            || name_str == "target"
            || name_str.starts_with("target-")
        {
            continue;
        }
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = if rel_prefix.as_os_str().is_empty() {
            PathBuf::from(&name)
        } else {
            rel_prefix.join(&name)
        };
        if meta.is_dir() {
            println!("cargo:rerun-if-changed={}", path.display());
            add_dir_recursive(builder, &path, &rel, is_core);
        } else if meta.is_file() {
            // Avoid embedding build-script generated artifacts or huge binaries from core
            if is_core && name_str.ends_with(".rlib") {
                continue;
            }
            println!("cargo:rerun-if-changed={}", path.display());
            add_file(builder, &path, &rel);
        }
    }
}

fn add_file<W: std::io::Write>(builder: &mut tar::Builder<W>, src: &Path, rel: &Path) {
    let data = match fs::read(src) {
        Ok(d) => d,
        Err(_) => return,
    };
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_cksum();
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    builder
        .append_data(&mut header, rel_str, data.as_slice())
        .expect("append embedded file");
}
