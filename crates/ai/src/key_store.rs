//! Separate `0600` local file storage for the Quick AI API key (never written to `settings.json`).

use std::io::Write as _;
use std::path::Path;

pub const KEY_FILE: &str = "ai_key";

/// Reads the saved API key from `<data_dir>/ai_key`, or returns an empty string if missing.
pub fn load_api_key(data_dir: &Path) -> String {
    std::fs::read_to_string(data_dir.join(KEY_FILE))
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// Atomically writes `key` to `<data_dir>/ai_key` with `0600` permissions on Unix, or removes
/// the file when `key` is empty/whitespace.
pub fn save_api_key(data_dir: &Path, key: &str) -> std::io::Result<()> {
    let trimmed = key.trim();
    let path = data_dir.join(KEY_FILE);
    if trimmed.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        };
    }

    std::fs::create_dir_all(data_dir)?;
    let tmp = data_dir.join(format!("{KEY_FILE}.tmp"));
    let mut file = open_private_file(&tmp)?;
    file.write_all(trimmed.as_bytes())?;
    file.sync_all()?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(tmp, path)
}

pub fn has_api_key(data_dir: &Path) -> bool {
    !load_api_key(data_dir).is_empty()
}

fn open_private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    opts.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let unique = format!(
                "launch-ai-key-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            );
            let dir = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn round_trips_key_with_private_permissions_and_deletes_when_empty() {
        let dir = TempDir::new("roundtrip");
        assert!(!has_api_key(&dir.0));
        assert_eq!(load_api_key(&dir.0), "");

        save_api_key(&dir.0, "  sk-test-12345 \n").unwrap();
        assert!(has_api_key(&dir.0));
        assert_eq!(load_api_key(&dir.0), "sk-test-12345");
        assert!(!dir.0.join("ai_key.tmp").exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.0.join(KEY_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        save_api_key(&dir.0, "   ").unwrap();
        assert!(!has_api_key(&dir.0));
        assert!(!dir.0.join(KEY_FILE).exists());
        // Clearing when already missing is a no-op success.
        save_api_key(&dir.0, "").unwrap();
    }
}
