//! Release metadata and manual update link (zero background network).

/// GitHub Releases URL opened only on explicit user action ("Check for Updates…").
///
/// Launch never performs automatic or background update checks.
pub const LAUNCH_RELEASES_URL: &str = "https://github.com/adrianprach/launch/releases";

#[cfg(test)]
mod tests {
    use super::LAUNCH_RELEASES_URL;

    #[test]
    fn releases_url_is_https_github_releases() {
        assert!(LAUNCH_RELEASES_URL.starts_with("https://"));
        assert!(LAUNCH_RELEASES_URL.ends_with("/releases"));
    }
}
