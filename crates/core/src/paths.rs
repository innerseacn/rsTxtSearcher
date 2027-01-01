use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Pointer file name, kept at the same level as the default data dir (outside
/// any data dir, so a relocation can never move the thing that points at it).
pub const POINTER_FILE_NAME: &str = ".rstxt-location";

/// Resolved relocation state stored in the pointer file (ADR-0002).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relocation {
    pub current: PathBuf,
    pub previous: Option<PathBuf>,
}

/// Result of reading the pointer file. Anything unreadable is `Corrupt` and
/// falls through to the default — the chain never hard-fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointerFile {
    Missing,
    Corrupt,
    Has(Relocation),
}

/// Pointer state as the settings page sees it (票 #52, #50 decision a). Both
/// paths `None` means "nothing to show": no pointer file, or one that could not
/// be parsed — the resolution chain already handles those cases and the UI has
/// nothing honest to say about a pointer it could not read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PointerStatus {
    pub current: Option<PathBuf>,
    pub previous: Option<PathBuf>,
    /// Whether `previous` still resolves to a directory. A reachable
    /// `previous` is a *working* fallback (the safety net ADR-0002 step 5 is
    /// for), not a problem — callers only surface it as residue when false.
    pub previous_reachable: bool,
}

/// Resolve the data directory: `$RSTXT_HOME` when set and non-empty, else the
/// pointer file (`current`, then `previous`), else `~/.rstxt`.
pub fn data_dir() -> PathBuf {
    resolve_data_dir(std::env::var_os("RSTXT_HOME"), &pointer_path(), &home_dir())
}

/// Same as [`data_dir`] with an injected pointer path; its parent directory
/// serves as the home the default `~/.rstxt` is anchored to.
pub fn data_dir_at(env_value: Option<OsString>, pointer_path: &Path) -> PathBuf {
    let home = match pointer_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    resolve_data_dir(env_value, pointer_path, &home)
}

/// `~/.rstxt-location` — see ticket #37 for the location rationale.
pub fn pointer_path() -> PathBuf {
    home_dir().join(POINTER_FILE_NAME)
}

/// Home directory, with the Windows-native variable first.
///
/// On Windows `HOME` may be inherited from MSYS/Git Bash and point at a
/// Unix-style path that Windows APIs cannot open; `USERPROFILE` is the
/// authoritative value there. Unix keeps `HOME` first.
pub fn home_dir() -> PathBuf {
    let vars: [&str; 2] = if cfg!(windows) {
        ["USERPROFILE", "HOME"]
    } else {
        ["HOME", "USERPROFILE"]
    };
    vars.iter()
        .filter_map(std::env::var_os)
        .find(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_data_dir(env_value: Option<OsString>, pointer_path: &Path, home: &Path) -> PathBuf {
    if let Some(value) = env_value {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    let default = home.join(".rstxt");
    match read_pointer(pointer_path) {
        PointerFile::Missing => default,
        PointerFile::Corrupt => {
            log_fallback(&default, "pointer file unreadable; using default ~/.rstxt");
            default
        }
        PointerFile::Has(relocation) => {
            if relocation.current.is_dir() {
                relocation.current
            } else if let Some(previous) = relocation.previous.filter(|p| p.is_dir()) {
                log_fallback(
                    &previous,
                    &format!(
                        "current data dir unreachable ({}); using previous",
                        relocation.current.display()
                    ),
                );
                previous
            } else {
                log_fallback(
                    &default,
                    &format!(
                        "current data dir unreachable ({}); using default ~/.rstxt",
                        relocation.current.display()
                    ),
                );
                default
            }
        }
    }
}

/// Read the `current=` / `previous=` pointer format (UTF-8, one `key=value`
/// per line). A missing file is `Missing`; every other surprise — bad UTF-8,
/// a line without `=`, an empty or unknown key, a duplicate key, no `current`
/// — is `Corrupt`.
pub fn read_pointer(path: &Path) -> PointerFile {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return PointerFile::Missing,
        Err(_) => return PointerFile::Corrupt,
    };
    let text = match std::str::from_utf8(&raw) {
        Ok(text) => text,
        Err(_) => return PointerFile::Corrupt,
    };
    let mut current: Option<PathBuf> = None;
    let mut previous: Option<PathBuf> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return PointerFile::Corrupt;
        };
        let value = value.trim();
        if value.is_empty() {
            return PointerFile::Corrupt;
        }
        let slot = match key.trim() {
            "current" => &mut current,
            "previous" => &mut previous,
            _ => return PointerFile::Corrupt,
        };
        if slot.is_some() {
            return PointerFile::Corrupt;
        }
        *slot = Some(PathBuf::from(value));
    }
    match current {
        Some(current) => PointerFile::Has(Relocation { current, previous }),
        None => PointerFile::Corrupt,
    }
}

/// Replace `to` with `from` atomically. On Unix this is a plain rename;
/// on Windows `std::fs::rename` refuses to overwrite an existing target, so
/// use `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`.
#[cfg(windows)]
pub fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    let from = wide(from);
    let to = wide(to);
    let ok = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
pub fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}

/// Atomic write: temp file beside the target, then rename over it.
pub fn write_pointer(path: &Path, relocation: &Relocation) -> std::io::Result<()> {
    let current = relocation.current.to_str().ok_or_else(invalid_utf8)?;
    let mut body = format!("current={current}\n");
    if let Some(previous) = &relocation.previous {
        let previous = previous.to_str().ok_or_else(invalid_utf8)?;
        body.push_str(&format!("previous={previous}\n"));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let tmp = temp_sibling(path);
    if let Err(e) = fs::write(&tmp, body.as_bytes()) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = replace_file(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Read the pointer file into UI-facing state (票 #52). `Missing` and `Corrupt`
/// both collapse to the empty status — see [`PointerStatus`].
pub fn pointer_status(path: &Path) -> PointerStatus {
    match read_pointer(path) {
        PointerFile::Has(relocation) => PointerStatus {
            previous_reachable: relocation.previous.as_ref().is_some_and(|p| p.is_dir()),
            current: Some(relocation.current),
            previous: relocation.previous,
        },
        PointerFile::Missing | PointerFile::Corrupt => PointerStatus::default(),
    }
}

/// Forget a stale `previous=` slot by rewriting the pointer with `current=`
/// alone (tmp + rename, reusing [`write_pointer`]).
///
/// Deliberately **not** "delete the pointer file": a missing pointer resolves
/// to the default `~/.rstxt`, so removing it would silently move storage back
/// to the default behind a button labelled "clear residue". Rewriting keeps
/// `current` — next start still resolves to the same directory, with one less
/// fallback level if `current` itself is unreachable.
///
/// No user bytes are touched: the directory this forgets about is already
/// unreachable, so falling back to it could never have worked. Pointers are
/// read once per process, so the new value takes effect on the next start
/// without a restart.
///
/// Returns whether anything was rewritten. A missing, corrupt, or
/// `previous`-less pointer is a no-op (`Ok(false)`) — never an error, so the
/// UI button is idempotent.
pub fn clear_previous(path: &Path) -> std::io::Result<bool> {
    let PointerFile::Has(relocation) = read_pointer(path) else {
        return Ok(false);
    };
    if relocation.previous.is_none() {
        return Ok(false);
    }
    write_pointer(
        path,
        &Relocation {
            current: relocation.current,
            previous: None,
        },
    )?;
    Ok(true)
}

/// Append one `[unix] message` line to `log_path`, creating its parent
/// directory. Best-effort: a logging failure must never affect the caller.
pub fn append_log_line(log_path: &Path, message: &str) {
    if let Some(dir) = log_path.parent() {
        if fs::create_dir_all(dir).is_err() {
            return;
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        let _ = file.write_all(format!("[{now}] {message}\n").as_bytes());
    }
}

/// Append one line to `<data dir>/logs/data-dir.log` recording why the chain
/// fell back. Best-effort: a logging failure must not affect resolution.
fn log_fallback(dir: &Path, message: &str) {
    append_log_line(&dir.join("logs").join("data-dir.log"), message);
}

fn invalid_utf8() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, "path is not valid UTF-8")
}

fn temp_sibling(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!("{name}.tmp-{}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rstxt-paths-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tmp home");
        dir
    }

    fn pointer_of(home: &Path) -> PathBuf {
        home.join(POINTER_FILE_NAME)
    }

    fn set_pointer(home: &Path, current: &str, previous: Option<&str>) {
        write_pointer(
            &pointer_of(home),
            &Relocation {
                current: PathBuf::from(current),
                previous: previous.map(PathBuf::from),
            },
        )
        .expect("write pointer");
    }

    #[test]
    fn write_pointer_replaces_existing_target() {
        let home = tmp_home("pointer-replace");
        let pointer = pointer_of(&home);
        write_pointer(
            &pointer,
            &Relocation {
                current: home.join("first"),
                previous: None,
            },
        )
        .unwrap();
        write_pointer(
            &pointer,
            &Relocation {
                current: home.join("second"),
                previous: Some(home.join("first")),
            },
        )
        .unwrap();
        assert_eq!(
            read_pointer(&pointer),
            PointerFile::Has(Relocation {
                current: home.join("second"),
                previous: Some(home.join("first")),
            }),
            "the second write must overwrite the existing pointer"
        );
        let leftovers: Vec<String> = fs::read_dir(&home)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "tmp file leaked: {leftovers:?}");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn env_override_wins_when_set() {
        let home = tmp_home("env-wins");
        let target = home.join("pointer-dir");
        fs::create_dir_all(&target).unwrap();
        set_pointer(&home, target.to_str().unwrap(), None);
        let value = resolve_data_dir(
            Some(OsString::from("/tmp/custom-rstxt")),
            &pointer_of(&home),
            &home,
        );
        assert_eq!(value, PathBuf::from("/tmp/custom-rstxt"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn empty_env_falls_back_to_pointer() {
        let home = tmp_home("empty-pointer");
        let target = home.join("data");
        fs::create_dir_all(&target).unwrap();
        set_pointer(&home, target.to_str().unwrap(), None);
        let value = resolve_data_dir(Some(OsString::new()), &pointer_of(&home), &home);
        assert_eq!(value, target, "empty env must not count as set");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn unset_falls_back_to_default_silently() {
        let home = tmp_home("unset");
        let value = resolve_data_dir(None, &pointer_of(&home), &home);
        assert_eq!(value, home.join(".rstxt"));
        assert!(value.is_absolute());
        assert!(
            !value.join("logs").exists(),
            "nothing to fall back from → no log"
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn unreachable_current_falls_back_to_previous_and_logs() {
        let home = tmp_home("fallback-prev");
        let previous = home.join("prev");
        fs::create_dir_all(&previous).unwrap();
        let missing = home.join("missing");
        set_pointer(
            &home,
            missing.to_str().unwrap(),
            Some(previous.to_str().unwrap()),
        );
        let value = resolve_data_dir(None, &pointer_of(&home), &home);
        assert_eq!(value, previous);
        let log = previous.join("logs").join("data-dir.log");
        let text = fs::read_to_string(&log).expect("fallback must be logged");
        assert!(
            text.contains("missing"),
            "log names the unreachable dir: {text}"
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn all_unreachable_falls_back_to_default_and_logs() {
        let home = tmp_home("fallback-default");
        set_pointer(&home, "/nowhere/at/all", Some("/nowhere/either"));
        let value = resolve_data_dir(None, &pointer_of(&home), &home);
        assert_eq!(value, home.join(".rstxt"));
        let log = value.join("logs").join("data-dir.log");
        let text = fs::read_to_string(&log).expect("fallback must be logged");
        assert!(text.contains("/nowhere/at/all"), "got: {text}");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn corrupt_pointer_falls_back_to_default_and_logs() {
        let home = tmp_home("corrupt");
        fs::write(pointer_of(&home), b"not a pointer line").unwrap();
        let value = resolve_data_dir(None, &pointer_of(&home), &home);
        assert_eq!(value, home.join(".rstxt"));
        let log = value.join("logs").join("data-dir.log");
        let text = fs::read_to_string(&log).expect("corruption must be logged");
        assert!(text.contains("pointer file unreadable"), "got: {text}");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn unknown_key_is_corrupt() {
        let home = tmp_home("unknown-key");
        fs::write(pointer_of(&home), b"current=/a\nbogus=/b\n").unwrap();
        assert_eq!(read_pointer(&pointer_of(&home)), PointerFile::Corrupt);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn pointer_roundtrip_preserves_fields_and_leaves_no_tmp() {
        let home = tmp_home("roundtrip");
        let relocation = Relocation {
            current: home.join("new"),
            previous: Some(home.join("old")),
        };
        write_pointer(&pointer_of(&home), &relocation).unwrap();
        assert_eq!(
            read_pointer(&pointer_of(&home)),
            PointerFile::Has(relocation)
        );
        let leftovers: Vec<String> = fs::read_dir(&home)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "tmp file leaked: {leftovers:?}");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn pointer_status_reports_both_slots_and_reachability() {
        let home = tmp_home("status-both");
        let current = home.join("new");
        let previous = home.join("old");
        fs::create_dir_all(&current).unwrap();
        fs::create_dir_all(&previous).unwrap();
        set_pointer(
            &home,
            current.to_str().unwrap(),
            Some(previous.to_str().unwrap()),
        );
        assert_eq!(
            pointer_status(&pointer_of(&home)),
            PointerStatus {
                current: Some(current),
                previous: Some(previous),
                previous_reachable: true,
            },
            "a reachable previous is a live fallback, not residue"
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn pointer_status_flags_unreachable_previous() {
        let home = tmp_home("status-stale");
        let current = home.join("new");
        fs::create_dir_all(&current).unwrap();
        // the old dir was removed by hand → the slot survives, the dir does not
        set_pointer(&home, current.to_str().unwrap(), Some("/nowhere/at/all"));
        let status = pointer_status(&pointer_of(&home));
        assert_eq!(status.previous, Some(PathBuf::from("/nowhere/at/all")));
        assert!(!status.previous_reachable, "missing dir → residue");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn pointer_status_is_empty_without_a_usable_pointer() {
        let home = tmp_home("status-empty");
        assert_eq!(pointer_status(&pointer_of(&home)), PointerStatus::default());
        fs::write(pointer_of(&home), b"not a pointer line").unwrap();
        assert_eq!(
            pointer_status(&pointer_of(&home)),
            PointerStatus::default(),
            "a corrupt pointer has nothing to show — never a row about a path"
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn clear_previous_drops_only_that_slot_and_keeps_resolution() {
        let home = tmp_home("clear-prev");
        let current = home.join("new");
        let previous = home.join("old");
        fs::create_dir_all(&current).unwrap();
        fs::create_dir_all(&previous).unwrap();
        set_pointer(
            &home,
            current.to_str().unwrap(),
            Some(previous.to_str().unwrap()),
        );

        assert!(clear_previous(&pointer_of(&home)).expect("clear"));
        assert_eq!(
            read_pointer(&pointer_of(&home)),
            PointerFile::Has(Relocation {
                current: current.clone(),
                previous: None,
            }),
            "current survives, previous slot gone"
        );
        assert_eq!(
            fs::read_to_string(pointer_of(&home)).unwrap(),
            format!("current={}\n", current.display()),
            "the file keeps exactly one line"
        );
        assert_eq!(
            data_dir_at(None, &pointer_of(&home)),
            current,
            "next start still resolves to current, not ~/.rstxt"
        );
        assert!(
            previous.exists(),
            "clearing metadata must not touch user bytes"
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn clear_previous_is_idempotent_and_leaves_no_tmp() {
        let home = tmp_home("clear-idem");
        let pointer = pointer_of(&home);
        assert!(
            !clear_previous(&pointer).expect("no pointer is not an error"),
            "nothing to clear without a pointer"
        );
        fs::write(&pointer, b"garbage\n").unwrap();
        assert!(!clear_previous(&pointer).expect("corrupt is not an error"));
        set_pointer(&home, "/some/where", None);
        assert!(
            !clear_previous(&pointer).expect("no previous slot is not an error"),
            "idempotent: the button may be pressed twice"
        );
        assert_eq!(
            read_pointer(&pointer),
            PointerFile::Has(Relocation {
                current: PathBuf::from("/some/where"),
                previous: None,
            })
        );
        let leftovers: Vec<String> = fs::read_dir(&home)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "tmp file leaked: {leftovers:?}");
        let _ = fs::remove_dir_all(&home);
    }
}
