use std::path::PathBuf;

use serde::Serialize;
use tauri::State;

use super::AppState;

#[tauri::command]
pub fn data_dir(state: State<'_, AppState>) -> Result<String, String> {
    // the session's active dir (set at setup), not a fresh chain resolution:
    // after a relocation the running app still works against the old dir
    // until the restart, and the UI must show what is actually in use.
    let dir = state.config_path.parent().ok_or("config has no parent")?;
    Ok(dir.display().to_string())
}

/// #272: ceiling for what one export may write. The string has already crossed
/// IPC when this runs — the guard bounds the file on disk, not the transfer.
const EXPORT_MAX_BYTES: usize = 64 * 1024 * 1024;

/// Fail a CSV export before anything is written. Split from the write so the
/// guards are testable without allocating a 64 MiB payload.
fn validate_export(data_dir: &std::path::Path, target: &std::path::Path, bytes: usize) -> Result<(), String> {
    // meta.db is never an export target, whatever extension the caller typed.
    if is_within(target, &data_dir.join("meta.db")) {
        return Err("export_reserved_path".into());
    }
    if !target
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
    {
        return Err("export_not_csv".into());
    }
    if bytes > EXPORT_MAX_BYTES {
        return Err("export_too_large".into());
    }
    if target
        .parent()
        .is_none_or(|p| p.as_os_str().is_empty() || !p.is_dir())
    {
        return Err("export_parent_missing".into());
    }
    // The app's own index directory must never grow stray files.
    if is_within(target, &data_dir.join("index")) {
        return Err("export_reserved_path".into());
    }
    Ok(())
}

/// Resolve a path for identity comparison by canonicalizing its PARENT only —
/// never the target itself (#291). An existing target can be a symlink pointing
/// out of the reserved dir; canonicalizing it would hide the real write location,
/// which stays at the original spelling. Parent-only still folds symlink /
/// junction aliases the reserved dir itself may have.
fn canonical_for_compare(path: &std::path::Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => parent
            .canonicalize()
            .map(|p| p.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

/// Reserved-dir test reusing the #275 path-identity layer (rootset folds
/// Windows case and strips the verbatim prefix) instead of a second prefix
/// implementation.
fn is_within(path: &std::path::Path, base: &std::path::Path) -> bool {
    let target = canonical_for_compare(path);
    rstxt_core::rootset::spellings(base)
        .iter()
        .any(|spelling| rstxt_core::rootset::under(&target, &canonical_for_compare(spelling)))
}

/// Write beside the target, then atomically replace it — the Windows
/// MoveFileExW path in rstxt_core::paths::replace_file. A failed write or
/// replace leaves no temp file behind.
fn write_export_atomic(target: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp = target.with_file_name(format!("{name}.{}.{nonce}.tmp", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = rstxt_core::paths::replace_file(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn export_csv_to(data_dir: &std::path::Path, path: &str, content: &str) -> Result<(), String> {
    let target = std::path::Path::new(path);
    validate_export(data_dir, target, content.len())?;
    write_export_atomic(target, content.as_bytes()).map_err(|e| format!("export_write: {e}"))
}

/// #272: write a user-chosen CSV export. It touches only the caller-supplied
/// path — the backend cannot verify that the UI got it from the save dialog,
/// so the guards above (not that assumption) are the boundary.
#[tauri::command]
pub fn export_csv(
    state: State<'_, AppState>,
    path: String,
    content: String,
) -> Result<(), String> {
    let data_dir = state.config_path.parent().ok_or("config has no parent")?;
    export_csv_to(data_dir, &path, &content)
}

/// Pointer state for the settings page (票 #52, #50 decision a). Serialized in
/// the same snake_case style as the other DTOs; both paths are `null` when
/// there is no usable pointer, and the UI then shows neither row.
#[derive(Debug, Clone, Serialize)]
pub struct PointerStatusOut {
    pub current: Option<String>,
    pub previous: Option<String>,
    pub previous_reachable: bool,
}

impl From<rstxt_core::paths::PointerStatus> for PointerStatusOut {
    fn from(s: rstxt_core::paths::PointerStatus) -> Self {
        Self {
            current: s.current.map(|p| p.display().to_string()),
            previous: s.previous.map(|p| p.display().to_string()),
            previous_reachable: s.previous_reachable,
        }
    }
}

/// Read-only pointer state. Never deletes anything — the app has no code path
/// that removes a user directory or the pointer file (#50 red line).
#[tauri::command]
pub fn pointer_status() -> Result<PointerStatusOut, String> {
    let status = rstxt_core::paths::pointer_status(&rstxt_core::paths::pointer_path());
    Ok(status.into())
}

/// Forget the stale `previous=` slot: rewrites the pointer with `current=`
/// alone. Returns "cleared" or "nothing" (no stale slot — not an error, so a
/// second press is harmless). No restart needed: pointers are read once per
/// process, so the next start simply reads the shorter chain.
#[tauri::command]
pub fn clear_pointer_previous() -> Result<String, String> {
    let cleared = rstxt_core::paths::clear_previous(&rstxt_core::paths::pointer_path())
        .map_err(|e| e.to_string())?;
    Ok(if cleared { "cleared" } else { "nothing" }.to_string())
}

/// ADR-0002 relocation: preflight → copy config → flip pointer. Returns
/// "relocated" or "already"; a restart is required for it to take effect.
#[tauri::command]
pub fn relocate_storage(path: String) -> Result<String, String> {
    let outcome = crate::relocate::relocate(std::path::Path::new(&path))?;
    Ok(match outcome {
        crate::relocate::RelocateOutcome::Relocated => "relocated",
        crate::relocate::RelocateOutcome::AlreadyCurrent => "already",
    }
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
use crate::ipc::test_support::scratch;

    fn export_scratch(tag: &str) -> (PathBuf, PathBuf) {
        let root = scratch(tag);
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        (root, data)
    }

    #[test]
    fn export_writes_exact_bytes_and_replaces_an_existing_file() {
        let (root, data) = export_scratch("export-write");
        let target = root.join("清单.csv");
        std::fs::write(&target, "old").unwrap();
        let body = "﻿路径
甲";
        export_csv_to(&data, target.to_str().unwrap(), body).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), body.as_bytes());
    }

    #[test]
    fn export_rejects_non_csv_case_insensitively_but_allows_uppercase() {
        let (root, data) = export_scratch("export-ext");
        let txt = root.join("清单.txt");
        assert_eq!(
            export_csv_to(&data, txt.to_str().unwrap(), "x"),
            Err("export_not_csv".to_string())
        );
        let upper = root.join("清单.CSV");
        export_csv_to(&data, upper.to_str().unwrap(), "x").unwrap();
        assert!(upper.is_file(), "extension check is case-insensitive");
    }

    #[test]
    fn export_refuses_oversized_payloads_without_touching_disk() {
        let (root, data) = export_scratch("export-size");
        let target = root.join("大.csv");
        assert_eq!(
            validate_export(&data, &target, EXPORT_MAX_BYTES + 1),
            Err("export_too_large".to_string())
        );
        assert!(validate_export(&data, &target, EXPORT_MAX_BYTES).is_ok());
        assert!(!target.exists(), "a rejected export writes nothing");
    }

    #[test]
    fn export_refuses_the_index_directory_and_missing_parents() {
        let (root, data) = export_scratch("export-guard");
        let index = data.join("index");
        std::fs::create_dir_all(&index).unwrap();
        let inside = index.join("x.csv");
        assert_eq!(
            export_csv_to(&data, inside.to_str().unwrap(), "x"),
            Err("export_reserved_path".to_string())
        );
        let ghost = root.join("ghost").join("x.csv");
        assert_eq!(
            export_csv_to(&data, ghost.to_str().unwrap(), "x"),
            Err("export_parent_missing".to_string())
        );
    }

    #[test]
    fn export_never_targets_meta_db() {
        let (_root, data) = export_scratch("export-db");
        let db = data.join("meta.db");
        assert_eq!(
            export_csv_to(&data, db.to_str().unwrap(), "x"),
            Err("export_reserved_path".to_string())
        );
    }

    /// A user-chosen path can reach the index dir through an alias (symlink
    /// here, junction / verbatim spelling on Windows). The guard compares the
    /// resolved parent, not just the literal string.
    #[cfg(unix)]
    #[test]
    fn export_reserved_guard_survives_a_symlinked_parent_alias() {
        let (root, data) = export_scratch("export-alias");
        std::fs::create_dir_all(data.join("index")).unwrap();
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&data, &alias).unwrap();
        let target = alias.join("index").join("x.csv");
        assert_eq!(
            export_csv_to(&data, target.to_str().unwrap(), "x"),
            Err("export_reserved_path".to_string())
        );
    }

    /// The reserved target itself may not exist, so `spellings` cannot resolve
    /// it; its parent still gets canonicalized (Windows 8.3 short name vs long
    /// name, or a symlinked data dir) and must compare equal on both sides.
    #[cfg(unix)]
    #[test]
    fn export_reserved_guard_folds_canonical_parent_of_absent_meta_db() {
        let (root, data) = export_scratch("export-db-parent");
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&data, &alias).unwrap();
        let target = alias.join("meta.db");
        assert_eq!(
            export_csv_to(&alias, target.to_str().unwrap(), "x"),
            Err("export_reserved_path".to_string())
        );
    }

    /// #291: an existing symlink inside index/ pointing outside must not make the
    /// guard think the write lands outside — the temp file and the final replace
    /// both happen at the original (reserved) path.
    #[cfg(unix)]
    #[test]
    fn export_rejects_a_symlink_inside_index_pointing_outside() {
        let (root, data) = export_scratch("export-link-out");
        std::fs::create_dir_all(data.join("index")).unwrap();
        let outside = root.join("outside.csv");
        std::fs::write(&outside, "keep").unwrap();
        let link = data.join("index").join("x.csv");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert_eq!(
            export_csv_to(&data, link.to_str().unwrap(), "pwned"),
            Err("export_reserved_path".to_string())
        );
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep", "outside file untouched");
    }
}
