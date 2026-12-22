use std::fs;
use std::path::Path;
use std::sync::Arc;

use base64::Engine;

use crate::AppState;
use crate::paths::{
    is_ignored_worktree_name, normalize_genome_path, resolve_under_root_no_symlinks,
};
use crate::store::{Fate, atomic_write};

const MAX_READ_BYTES: usize = 64 * 1024;
const MAX_FIND_HITS: usize = 50;

pub(crate) fn build_prompts(
    state: &Arc<AppState>,
    candidate_dir: &Path,
    wish_text: &str,
    variant_note: Option<&str>,
) -> (String, String) {
    let mut system = String::new();
    for name in ["self.md", "craft.md", "protocol.md", "world.md"] {
        let p = candidate_dir.join("mind").join(name);
        if let Ok(content) = fs::read_to_string(&p) {
            if !system.is_empty() {
                system.push_str("\n\n");
            }
            system.push_str(&content);
        }
    }
    if system.is_empty() {
        system.push_str("You evolve the Evolutio game using the line-oriented tag protocol.");
    }

    let mut user = String::new();
    if let Ok(player_mem) = fs::read_to_string(candidate_dir.join("memory/player.md")) {
        let trimmed = player_mem.trim();
        if !trimmed.is_empty() {
            user.push_str("## Player memory\n");
            user.push_str(trimmed);
            user.push_str("\n\n");
        }
    }

    let files = list_files_sorted(candidate_dir, "");
    user.push_str("## Genome files\n");
    for f in files.iter().take(120) {
        if !f.starts_with("core/") {
            user.push_str("- ");
            user.push_str(f);
            user.push('\n');
        }
    }
    user.push('\n');

    if let Ok(laws) = fs::read_to_string(candidate_dir.join("game/laws.json")) {
        let laws_trim: String = laws.chars().take(4000).collect();
        user.push_str("## Current game/laws.json\n```json\n");
        user.push_str(&laws_trim);
        user.push_str("\n```\n\n");
    }

    let recent_lives: Vec<String> = {
        let store = state.store.lock().unwrap();
        store
            .all_lives()
            .iter()
            .filter(|l| l.fate == Fate::Born)
            .rev()
            .take(8)
            .map(|l| format!("- {} ({}): {} — {}", l.id, l.by, l.title, l.note))
            .collect()
    };
    if !recent_lives.is_empty() {
        user.push_str("## Recent lineage\n");
        for line in recent_lives.into_iter().rev() {
            user.push_str(&line);
            user.push('\n');
        }
        user.push('\n');
    }

    if let Some(note) = variant_note {
        user.push_str("## Litter note\n");
        user.push_str(note);
        user.push_str("\n\n");
    }

    user.push_str("## Wish\n");
    user.push_str(wish_text);
    user.push('\n');

    (system, user)
}

fn list_files_sorted(root: &Path, subpath: &str) -> Vec<String> {
    let mut out = Vec::new();
    let base = if subpath.is_empty() {
        root.to_path_buf()
    } else {
        match resolve_under_root_no_symlinks(root, subpath) {
            Ok(p) => p,
            Err(_) => return out,
        }
    };
    walk_rel(root, &base, &mut out);
    out.sort();
    out
}

fn walk_rel(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name();
        if is_ignored_worktree_name(&name.to_string_lossy()) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk_rel(root, &path, out);
        } else if meta.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// Each `exec_*` returns `(message_for_mind, succeeded)`.
pub(crate) fn exec_list(root: &Path, path: &str) -> (String, bool) {
    let norm = match normalize_genome_path(path, true) {
        Ok(p) => p,
        Err(e) => return (format!("<list error> {e}"), false),
    };
    let files = list_files_sorted(root, &norm);
    if files.is_empty() {
        (format!("<list path=\"{norm}\"> (empty)"), true)
    } else {
        (
            format!("<list path=\"{norm}\">\n{}", files.join("\n")),
            true,
        )
    }
}

pub(crate) fn exec_read(root: &Path, path: &str, lines: Option<(usize, usize)>) -> (String, bool) {
    let norm = match normalize_genome_path(path, false) {
        Ok(p) => p,
        Err(e) => return (format!("<read error> {e}"), false),
    };
    let full = match resolve_under_root_no_symlinks(root, &norm) {
        Ok(p) => p,
        Err(e) => return (format!("<read error> {e}"), false),
    };
    let bytes = match fs::read(&full) {
        Ok(b) => b,
        Err(e) => return (format!("<read error path=\"{norm}\"> {e}"), false),
    };
    let text = String::from_utf8_lossy(&bytes);
    let all_lines: Vec<&str> = text.lines().collect();
    let total = all_lines.len();

    if let Some((start, end)) = lines {
        let s = start.saturating_sub(1).min(total);
        let e = end.min(total);
        let slice = &all_lines[s..e];
        let mut out = String::new();
        for (idx, line) in slice.iter().enumerate() {
            if out.len() + line.len() > MAX_READ_BYTES {
                out.push_str("\n... (truncated at size limit; request a smaller line range)");
                break;
            }
            out.push_str(&format!("{}: {line}\n", s + idx + 1));
        }
        (
            format!("<read path=\"{norm}\" lines=\"{start}-{e}\" total_lines=\"{total}\">\n{out}"),
            true,
        )
    } else if text.len() > MAX_READ_BYTES {
        let mut out = String::new();
        let mut shown = 0usize;
        for (idx, line) in all_lines.iter().enumerate() {
            if out.len() + line.len() > MAX_READ_BYTES {
                break;
            }
            out.push_str(&format!("{}: {line}\n", idx + 1));
            shown = idx + 1;
        }
        (
            format!(
                "<read path=\"{norm}\" lines=\"1-{shown}\" total_lines=\"{total}\" truncated=\"true\">\n{out}Use <read path=\"{norm}\" lines=\"{}-...\"/> for more.",
                shown + 1
            ),
            true,
        )
    } else {
        (
            format!("<read path=\"{norm}\" total_lines=\"{total}\">\n{text}"),
            true,
        )
    }
}

pub(crate) fn exec_find(root: &Path, needle: &str, path: &str) -> (String, bool) {
    let norm = match normalize_genome_path(path, true) {
        Ok(p) => p,
        Err(e) => return (format!("<find error> {e}"), false),
    };
    let files = list_files_sorted(root, &norm);
    let mut hits = Vec::new();
    for rel in files {
        if hits.len() >= MAX_FIND_HITS {
            break;
        }
        let Ok(full) = resolve_under_root_no_symlinks(root, &rel) else {
            continue;
        };
        let Ok(bytes) = fs::read(&full) else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        for (idx, line) in text.lines().enumerate() {
            if line.contains(needle) {
                let snippet: String = line.trim().chars().take(160).collect();
                hits.push(format!("{rel}:{}: {snippet}", idx + 1));
                if hits.len() >= MAX_FIND_HITS {
                    break;
                }
            }
        }
    }
    if hits.is_empty() {
        (
            format!("<find text=\"{needle}\" path=\"{norm}\"> no matches"),
            true,
        )
    } else {
        (
            format!(
                "<find text=\"{needle}\" path=\"{norm}\">\n{}",
                hits.join("\n")
            ),
            true,
        )
    }
}

pub(crate) fn exec_write(root: &Path, path: &str, content: &str) -> (String, bool) {
    let norm = match normalize_genome_path(path, false) {
        Ok(p) => p,
        Err(e) => return (format!("<write error> {e}"), false),
    };
    let full = match resolve_under_root_no_symlinks(root, &norm) {
        Ok(p) => p,
        Err(e) => return (format!("<write error> {e}"), false),
    };
    match atomic_write(&full, content.as_bytes()) {
        Ok(()) => (
            format!("<write path=\"{norm}\"> ok ({} bytes)", content.len()),
            true,
        ),
        Err(e) => (format!("<write error path=\"{norm}\"> {e}"), false),
    }
}

pub(crate) fn exec_change(root: &Path, path: &str, old: &str, new: &str) -> (String, bool) {
    let norm = match normalize_genome_path(path, false) {
        Ok(p) => p,
        Err(e) => return (format!("<change error> {e}"), false),
    };
    let full = match resolve_under_root_no_symlinks(root, &norm) {
        Ok(p) => p,
        Err(e) => return (format!("<change error> {e}"), false),
    };
    let existing = match fs::read_to_string(&full) {
        Ok(s) => s,
        Err(e) => return (format!("<change error path=\"{norm}\"> {e}"), false),
    };
    if old.is_empty() {
        return (
            format!("<change error path=\"{norm}\"> <old> block must not be empty."),
            false,
        );
    }
    let count = existing.matches(old).count();
    if count == 0 {
        return (
            format!(
                "<change error path=\"{norm}\"> <old> text was not found. Read the file to check exact lines."
            ),
            false,
        );
    }
    if count > 1 {
        return (
            format!(
                "<change error path=\"{norm}\"> <old> text matched {count} times; include more surrounding lines so it matches once."
            ),
            false,
        );
    }
    let updated = existing.replacen(old, new, 1);
    match atomic_write(&full, updated.as_bytes()) {
        Ok(()) => (format!("<change path=\"{norm}\"> ok"), true),
        Err(e) => (format!("<change error path=\"{norm}\"> {e}"), false),
    }
}

pub(crate) fn exec_remove(root: &Path, path: &str) -> (String, bool) {
    let norm = match normalize_genome_path(path, false) {
        Ok(p) => p,
        Err(e) => return (format!("<remove error> {e}"), false),
    };
    let full = match resolve_under_root_no_symlinks(root, &norm) {
        Ok(p) => p,
        Err(e) => return (format!("<remove error> {e}"), false),
    };
    match fs::remove_file(&full) {
        Ok(()) => (format!("<remove path=\"{norm}\"> ok"), true),
        Err(e) => (format!("<remove error path=\"{norm}\"> {e}"), false),
    }
}

pub(crate) fn decode_data_url_portrait(data_url: &str) -> Option<(Vec<u8>, &'static str)> {
    let (ext, b64) = if let Some(rest) = data_url.strip_prefix("data:image/webp;base64,") {
        ("webp", rest)
    } else {
        let rest = data_url.strip_prefix("data:image/png;base64,")?;
        ("png", rest)
    };
    if b64.len() > 2 * 1024 * 1024 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    Some((bytes, ext))
}
