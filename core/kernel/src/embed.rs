use std::collections::BTreeMap;
use std::io::Read;

use flate2::read::GzDecoder;

const BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/embedded_bundle.tar.gz"));

/// Unpacks the compile-time embedded genome and `core/` files into a deterministic path->bytes map.
pub fn embedded_initial_tree() -> Result<BTreeMap<String, Vec<u8>>, String> {
    let decoder = GzDecoder::new(BUNDLE);
    let mut archive = tar::Archive::new(decoder);
    let mut out = BTreeMap::new();
    let entries = archive
        .entries()
        .map_err(|e| format!("failed to read embedded archive: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("corrupt embedded entry: {e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry
            .path()
            .map_err(|e| format!("invalid embedded path: {e}"))?
            .to_string_lossy()
            .replace('\\', "/");
        let path = path.trim_start_matches("./").to_string();
        let mut buf = Vec::new();
        entry
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed reading embedded {path}: {e}"))?;
        out.insert(path, buf);
    }
    Ok(out)
}
