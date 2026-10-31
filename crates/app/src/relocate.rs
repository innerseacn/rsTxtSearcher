//! Storage relocation (ADR-0002, docs/adr/0002-data-dir-rebuild-on-relocate.md).
//!
//! Transaction order: preflight (create + probe write) → copy `config.toml`
//! (tmp + rename) → flip the pointer (the single commit point). The caller
//! then asks the user to confirm and restarts the process; after the restart
//! `setup_state` re-resolves the chain and the service's initial full scan
//! rebuilds the index at the new location. The old data dir is never deleted.

use rstxt_core::paths;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelocateOutcome {
    /// Pointer flipped; a restart is required to take effect.
    Relocated,
    /// Resolved storage path already equals the target; pointer untouched.
    AlreadyCurrent,
}

/// Relocate using the real environment (UI path).
pub fn relocate(new_dir: &Path) -> Result<RelocateOutcome, String> {
    relocate_in(
        new_dir,
        std::env::var_os("RSTXT_HOME"),
        &paths::pointer_path(),
    )
}

/// Injectable core of the transaction — `pointer_path`'s parent is the home
/// the default dir anchors to, mirroring `paths::data_dir_at`.
pub fn relocate_in(
    new_dir: &Path,
    env_value: Option<std::ffi::OsString>,
    pointer_path: &Path,
) -> Result<RelocateOutcome, String> {
    // env wins over the chain, so relocating underneath it would silently no-op.
    if env_value.as_ref().is_some_and(|v| !v.is_empty()) {
        return Err("RSTXT_HOME overrides the storage path; unset it in the environment to relocate from the UI".into());
    }
    if new_dir.as_os_str().is_empty() {
        return Err("storage path must not be empty".into());
    }
    let current = paths::data_dir_at(env_value, pointer_path);
    if current.components().eq(new_dir.components()) {
        return Ok(RelocateOutcome::AlreadyCurrent);
    }

    // 1. preflight: any failure is an in-place error — no flip, no restart.
    preflight(new_dir)?;
    // 2. copy the only user-authored asset; failure rolls back (pointer intact).
    copy_config(&current, new_dir)?;
    // 3. flip the pointer — the single commit point.
    let relocation = paths::Relocation {
        current: new_dir.to_path_buf(),
        previous: Some(current.clone()),
    };
    paths::write_pointer(pointer_path, &relocation).map_err(|e| {
        format!(
            "pointer flip failed ({e}); config may already be copied to {}",
            new_dir.display()
        )
    })?;
    Ok(RelocateOutcome::Relocated)
}

fn preflight(new_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(new_dir).map_err(|e| format!("cannot create {}: {e}", new_dir.display()))?;
    let probe = new_dir.join(format!(".rstxt-write-test-{}", std::process::id()));
    fs::write(&probe, b"probe")
        .map_err(|e| format!("cannot write in {}: {e}", new_dir.display()))?;
    fs::remove_file(&probe)
        .map_err(|e| format!("cannot clean up probe in {}: {e}", new_dir.display()))
}

fn copy_config(current: &Path, new_dir: &Path) -> Result<(), String> {
    let src = current.join("config.toml");
    if !src.exists() {
        return Ok(());
    }
    let dst = new_dir.join("config.toml");
    let tmp = new_dir.join(format!(".config.toml.tmp-{}", std::process::id()));
    if let Err(e) = fs::copy(&src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "cannot copy {} to {}: {e}",
            src.display(),
            dst.display()
        ));
    }
    if let Err(e) = paths::replace_file(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("cannot install {}: {e}", dst.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstxt_core::paths::{read_pointer, write_pointer, PointerFile, Relocation};
    use std::path::PathBuf;

    fn tmp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rstxt-relocate-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tmp root");
        dir
    }

    #[test]
    fn happy_path_flips_pointer_and_copies_config() {
        let root = tmp_root("happy");
        let old = root.join("old");
        let new = root.join("new");
        let pointer = root.join("home").join(".rstxt-location");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("config.toml"), b"theme = 'dark'\n").unwrap();
        // the pointer already points at the old dir (normal post-startup state)
        write_pointer(
            &pointer,
            &Relocation {
                current: old.clone(),
                previous: None,
            },
        )
        .unwrap();
        let outcome = relocate_in(&new, None, &pointer).expect("relocate");
        assert_eq!(outcome, RelocateOutcome::Relocated);

        let PointerFile::Has(rel) = read_pointer(&pointer) else {
            panic!("pointer must resolve after commit");
        };
        assert_eq!(rel.current, new);
        assert_eq!(rel.previous, Some(old.clone()));

        assert_eq!(
            fs::read(new.join("config.toml")).unwrap(),
            b"theme = 'dark'\n"
        );
        assert!(old.join("config.toml").exists(), "old dir kept as-is");
        assert!(
            !new.join(format!(".rstxt-write-test-{}", std::process::id()))
                .exists(),
            "probe cleaned up"
        );
        assert!(
            !new.join(format!(".config.toml.tmp-{}", std::process::id()))
                .exists(),
            "copy tmp cleaned up"
        );
        // end-to-end: the resolution chain now sees the new dir (no fallback log)
        assert_eq!(paths::data_dir_at(None, &pointer), new);
        assert!(
            !new.join("logs").exists(),
            "healthy resolution logs nothing"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn relocation_replaces_existing_config_in_target() {
        let root = tmp_root("replace-config");
        let old = root.join("old");
        let new = root.join("new");
        let pointer = root.join("home").join(".rstxt-location");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("config.toml"), b"theme = 'dark'\n").unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join("config.toml"), b"theme = 'light'\n").unwrap();
        write_pointer(
            &pointer,
            &Relocation {
                current: old.clone(),
                previous: None,
            },
        )
        .unwrap();

        relocate_in(&new, None, &pointer).expect("relocate over an existing config");

        assert_eq!(
            fs::read(new.join("config.toml")).unwrap(),
            b"theme = 'dark'\n",
            "the source config must replace the target's existing one"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn preflight_failure_never_flips() {
        let root = tmp_root("preflight");
        let pointer = root.join(".rstxt-location");
        let blocker = root.join("blocker");
        fs::write(&blocker, b"file, not a dir").unwrap();
        let target = blocker.join("sub"); // parent is a regular file → create fails

        let err = relocate_in(&target, None, &pointer).unwrap_err();
        assert!(err.starts_with("cannot create"), "got: {err}");
        assert!(!pointer.exists(), "pointer must not be written");
        assert!(!target.exists(), "nothing created");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_failure_never_flips() {
        let root = tmp_root("copyfail");
        let old = root.join("old");
        let new = root.join("new");
        let pointer = root.join(".rstxt-location");
        fs::create_dir_all(old.join("config.toml")).unwrap(); // dir masquerading as config.toml
        write_pointer(
            &pointer,
            &Relocation {
                current: old.clone(),
                previous: None,
            },
        )
        .unwrap();

        let err = relocate_in(&new, None, &pointer).unwrap_err();
        assert!(err.starts_with("cannot copy"), "got: {err}");
        let PointerFile::Has(rel) = read_pointer(&pointer) else {
            panic!("pointer must still resolve");
        };
        assert_eq!(rel.current, old, "pointer untouched");
        assert_eq!(rel.previous, None);
        assert!(
            !new.join("config.toml").exists(),
            "no partial config installed"
        );
        assert!(
            !new.join(format!(".config.toml.tmp-{}", std::process::id()))
                .exists(),
            "partial copy cleaned up"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn same_path_is_a_noop_even_with_trailing_slash() {
        let root = tmp_root("same");
        let dir = root.join("data");
        fs::create_dir_all(&dir).unwrap();
        let pointer = root.join(".rstxt-location");
        write_pointer(
            &pointer,
            &Relocation {
                current: dir.clone(),
                previous: None,
            },
        )
        .unwrap();
        let before = fs::read(&pointer).unwrap();

        let with_slash = PathBuf::from(format!("{}/", dir.display()));
        let outcome = relocate_in(&with_slash, None, &pointer).unwrap();
        assert_eq!(outcome, RelocateOutcome::AlreadyCurrent);
        assert_eq!(fs::read(&pointer).unwrap(), before, "pointer untouched");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn env_guard_rejects_before_touching_anything() {
        let root = tmp_root("env");
        let pointer = root.join(".rstxt-location");
        let target = root.join("new");

        let err = relocate_in(
            &target,
            Some(std::ffi::OsString::from("/elsewhere")),
            &pointer,
        )
        .unwrap_err();
        assert!(err.contains("RSTXT_HOME"), "got: {err}");
        assert!(!pointer.exists());
        assert!(!target.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
