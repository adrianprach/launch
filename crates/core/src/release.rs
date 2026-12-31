//! Where Launch's releases live.

/// GitHub Releases page, opened from "Check for Updates…" and for updates Launch can't install
/// itself.
pub const LAUNCH_RELEASES_URL: &str = "https://github.com/adrianprach/launch/releases";

/// GitHub's description of the newest release. Read at most once a day, and only while
/// "Check for updates" is on in Settings (off by default).
pub const LAUNCH_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/adrianprach/launch/releases/latest";

#[cfg(test)]
mod tests {
    use super::{LAUNCH_LATEST_RELEASE_API, LAUNCH_RELEASES_URL};

    #[test]
    fn release_urls_are_https_github() {
        assert!(LAUNCH_RELEASES_URL.starts_with("https://github.com/"));
        assert!(LAUNCH_RELEASES_URL.ends_with("/releases"));
        assert!(LAUNCH_LATEST_RELEASE_API.starts_with("https://api.github.com/"));
    }
}
