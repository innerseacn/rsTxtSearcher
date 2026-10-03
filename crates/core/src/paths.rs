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

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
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
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Append one line to `<data dir>/logs/data-dir.log` recording why the chain
/// fell back. Best-effort: a logging failure must not affect resolution.
fn log_fallback(dir: &Path, message: &str) {
    let logs = dir.join("logs");
    if fs::create_dir_all(&logs).is_err() {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[{now}] {message}\n");
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join("data-dir.log"))
    {
        let _ = file.write_all(line.as_bytes());
    }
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
}
