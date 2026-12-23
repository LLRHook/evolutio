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

fn build_wasm() -> Result<(), String> {
    let root = repo_root()?;
    let status = Command::new(cargo_bin())
        .current_dir(&root)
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

    let wasm_src = target_dir(&root)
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
    let mut cmd = Command::new(cargo_bin());
    cmd.current_dir(&root).args(["build", "-p", "evolutio"]);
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
