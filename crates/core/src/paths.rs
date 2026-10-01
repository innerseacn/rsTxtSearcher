use std::path::PathBuf;

/// Resolve the data directory: `$RSTXT_HOME` when set and non-empty, else `~/.rstxt`.
pub fn data_dir() -> PathBuf {
    resolve_data_dir(std::env::var_os("RSTXT_HOME"))
}

fn resolve_data_dir(env_value: Option<std::ffi::OsString>) -> PathBuf {
    if let Some(value) = env_value {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".rstxt")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn env_override_wins_when_set() {
        let value = resolve_data_dir(Some(OsString::from("/tmp/custom-rstxt")));
        assert_eq!(value, PathBuf::from("/tmp/custom-rstxt"));
    }

    #[test]
    fn empty_env_falls_back_to_home() {
        let value = resolve_data_dir(Some(OsString::new()));
        assert!(value.ends_with(".rstxt"), "got {value:?}");
        assert!(!value.starts_with("/tmp/custom"), "empty must not count as set");
    }

    #[test]
    fn unset_falls_back_to_home() {
        let value = resolve_data_dir(None);
        assert!(value.ends_with(".rstxt"), "got {value:?}");
        // default should live under the user's home, not CWD
        assert!(value.is_absolute(), "got {value:?}");
    }
}
