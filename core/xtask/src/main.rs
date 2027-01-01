mod skies;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_usage();
        return ExitCode::from(2);
    };

    let res = match cmd {
        "wasm" => build_wasm(),
        "skies" => build_wasm().and_then(|()| skies::build(&repo_root()?)),
        "build" => build_all(&args[1..]),
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        other => Err(format!("Unknown xtask command: {other}")),
    };

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!("Usage:");
    println!("  cargo xtask skies             Build the standalone Two skies game in dist/");
    println!("  cargo xtask wasm              Build core/vita to genome/engine/vita.wasm");
    println!(
        "  cargo xtask build [args...]   Build vita.wasm, then build evolutio with embedded assets"
    );
}

fn repo_root() -> Result<PathBuf, String> {
    if let Ok(explicit) = env::var("EVOLUTIO_WORKSPACE_ROOT")
        && !explicit.trim().is_empty()
    {
        let p = PathBuf::from(explicit);
        if is_workspace_root(&p) {
            return Ok(p);
        }
    }

    if let Ok(cwd) = env::current_dir() {
        for dir in cwd.ancestors() {
            if is_workspace_root(dir) {
                return Ok(dir.to_path_buf());
            }
        }
    }

    if let Ok(manifest) = env::var("CARGO_MANIFEST_DIR") {
        let p = PathBuf::from(manifest);
        for dir in p.ancestors() {
            if is_workspace_root(dir) {
                return Ok(dir.to_path_buf());
            }
        }
    }

    Err(
        "could not locate Evolutio workspace root from current working directory (set EVOLUTIO_WORKSPACE_ROOT or run from inside the workspace)"
            .to_string(),
    )
}

fn is_workspace_root(dir: &Path) -> bool {
    let cargo_toml = dir.join("Cargo.toml");
    if !cargo_toml.is_file() || !dir.join("core").join("vita").join("Cargo.toml").is_file() {
        return false;
    }
    fs::read_to_string(&cargo_toml)
        .map(|s| s.contains("[workspace]"))
        .unwrap_or(false)
}

fn cargo_bin() -> String {
    env::var("CARGO").unwrap_or_else(|_| "cargo".to_string())
}

fn target_dir(root: &Path) -> PathBuf {
    if let Ok(custom) = env::var("CARGO_TARGET_DIR")
        && !custom.trim().is_empty()
    {
        let p = PathBuf::from(custom);
        return if p.is_absolute() { p } else { root.join(p) };
    }
    root.join("target")
}

fn remapped_rustflags(root: &Path, tgt: &Path) -> String {
    let mut flags: Vec<String> = Vec::new();
    if let Ok(encoded) = env::var("CARGO_ENCODED_RUSTFLAGS")
        && !encoded.is_empty()
    {
        flags.extend(encoded.split('\x1f').map(String::from));
    } else if let Ok(raw) = env::var("RUSTFLAGS") {
        flags.extend(raw.split_whitespace().map(String::from));
    }

    let mut pairs: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Ok(home) = env::var("HOME").or_else(|_| env::var("USERPROFILE"))
        && !home.trim().is_empty()
    {
        pairs.push((PathBuf::from(home), "/user"));
    }
    if let Ok(ch) = env::var("CARGO_HOME")
        && !ch.trim().is_empty()
    {
        pairs.push((PathBuf::from(ch), "/cargo"));
    }
    if let Ok(rh) = env::var("RUSTUP_HOME")
        && !rh.trim().is_empty()
    {
        pairs.push((PathBuf::from(rh), "/rustup"));
    }
    let rustc_bin = env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    if let Ok(out) = Command::new(&rustc_bin)
        .args(["--print", "sysroot"])
        .output()
        && out.status.success()
    {
        let sysroot = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !sysroot.is_empty() {
            pairs.push((PathBuf::from(sysroot), "/rustc"));
        }
    }
    pairs.push((tgt.to_path_buf(), "/target"));
    pairs.push((root.to_path_buf(), "/evolutio"));

    let mut seen = std::collections::BTreeSet::new();
    for (p, alias) in pairs {
        let mut variants = vec![p.clone()];
        if let Ok(canon) = fs::canonicalize(&p)
            && canon != p
        {
            variants.push(canon);
        }
        for v in variants {
            let s = v.to_string_lossy().into_owned();
            if s.is_empty() {
                continue;
            }
            let arg = format!("--remap-path-prefix={s}={alias}");
            if seen.insert(arg.clone()) {
                flags.push(arg);
            }
        }
    }

    flags.join("\x1f")
}

fn build_wasm() -> Result<(), String> {
    let root = repo_root()?;
    let tgt = target_dir(&root);
    let encoded_flags = remapped_rustflags(&root, &tgt);
    let status = Command::new(cargo_bin())
        .current_dir(&root)
        .env("CARGO_ENCODED_RUSTFLAGS", &encoded_flags)
        .env_remove("RUSTFLAGS")
        .args([
            "build",
            "-p",
            "vita",
            "--target",
            "wasm32-unknown-unknown",
            "--release",
        ])
        .status()
        .map_err(|e| format!("failed spawning cargo for wasm build: {e}"))?;

    if !status.success() {
        return Err(format!(
            "wasm build failed with exit code {:?}",
            status.code()
        ));
    }

    let wasm_src = tgt
        .join("wasm32-unknown-unknown")
        .join("release")
        .join("vita.wasm");

    if !wasm_src.is_file() {
        return Err(format!(
            "expected wasm artifact at {}, but it was not produced (ensure core/vita has crate-type = [\"cdylib\", \"rlib\"])",
            wasm_src.display()
        ));
    }

    let dest_dir = root.join("genome").join("engine");
    fs::create_dir_all(&dest_dir)
        .map_err(|e| format!("failed creating {}: {e}", dest_dir.display()))?;
    let dest = dest_dir.join("vita.wasm");
    fs::copy(&wasm_src, &dest).map_err(|e| {
        format!(
            "failed copying {} to {}: {e}",
            wasm_src.display(),
            dest.display()
        )
    })?;

    let size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    println!("Built {} ({size} bytes)", dest.display());
    Ok(())
}

fn build_all(extra_args: &[String]) -> Result<(), String> {
    build_wasm()?;

    let root = repo_root()?;
    let tgt = target_dir(&root);
    let mut encoded_flags = remapped_rustflags(&root, &tgt);
    // A fresh Windows has no Visual C++ runtime, so it is built into the game. Not in
    // .cargo/config.toml: Cargo ignores flags there when these are given.
    if cfg!(all(windows, target_env = "msvc")) {
        encoded_flags.push_str("\x1f-Ctarget-feature=+crt-static");
    }
    let mut cmd = Command::new(cargo_bin());
    cmd.current_dir(&root)
        .env("CARGO_ENCODED_RUSTFLAGS", &encoded_flags)
        .env_remove("RUSTFLAGS")
        .args(["build", "-p", "evolutio"]);
    if extra_args.is_empty() {
        cmd.arg("--release");
    } else {
        cmd.args(extra_args);
    }

    let status = cmd
        .status()
        .map_err(|e| format!("failed spawning cargo build for evolutio: {e}"))?;
    if !status.success() {
        return Err(format!(
            "evolutio build failed with exit code {:?}",
            status.code()
        ));
    }
    Ok(())
}
