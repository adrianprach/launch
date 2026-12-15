//! XDG base directories (`$XDG_CONFIG_HOME` …), each falling back to its `$HOME` default. A
//! variable that is unset, empty or relative is ignored, as the spec says.

use std::path::PathBuf;

/// `$HOME`, when it's an absolute path.
pub fn home() -> Option<PathBuf> {
    absolute(std::env::var_os("HOME"))
}

/// `$XDG_CONFIG_HOME`, else `~/.config`.
pub fn config_home() -> Option<PathBuf> {
    base("XDG_CONFIG_HOME", ".config")
}

/// `$XDG_DATA_HOME`, else `~/.local/share`.
pub fn data_home() -> Option<PathBuf> {
    base("XDG_DATA_HOME", ".local/share")
}

/// `$XDG_CACHE_HOME`, else `~/.cache`.
pub fn cache_home() -> Option<PathBuf> {
    base("XDG_CACHE_HOME", ".cache")
}

/// `$XDG_STATE_HOME`, else `~/.local/state`.
pub fn state_home() -> Option<PathBuf> {
    base("XDG_STATE_HOME", ".local/state")
}

/// Like [`data_home`], but with an explicit `$HOME` (for tests).
pub fn data_home_from(home: Option<PathBuf>) -> Option<PathBuf> {
    resolve(std::env::var_os("XDG_DATA_HOME"), home, ".local/share")
}

/// Like [`state_home`], but with an explicit `$HOME` (for tests).
pub fn state_home_from(home: Option<PathBuf>) -> Option<PathBuf> {
    resolve(std::env::var_os("XDG_STATE_HOME"), home, ".local/state")
}

fn base(var: &str, fallback: &str) -> Option<PathBuf> {
    resolve(std::env::var_os(var), home(), fallback)
}

fn resolve(
    value: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
    fallback: &str,
) -> Option<PathBuf> {
    absolute(value).or_else(|| Some(home?.join(fallback)))
}

fn absolute(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|p| p.is_absolute())
}

// Unix paths: on Windows `/x/cfg` isn't absolute.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn relative_or_empty_values_fall_back_to_home() {
        let home = Some(PathBuf::from("/home/u"));
        let get = |v: &str| resolve(Some(v.into()), home.clone(), ".config");
        assert_eq!(get("/x/cfg"), Some(PathBuf::from("/x/cfg")));
        assert_eq!(get("rel/cfg"), Some(PathBuf::from("/home/u/.config")));
        assert_eq!(get(""), Some(PathBuf::from("/home/u/.config")));
        assert_eq!(resolve(None, None, ".config"), None);
        assert_eq!(
            resolve(None, home.clone(), ".local/state"),
            Some(PathBuf::from("/home/u/.local/state"))
        );
    }
}
