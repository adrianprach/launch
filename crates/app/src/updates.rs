//! Launch's own updates: the "Check for Updates…" command, the opt-in daily check, and
//! installing a new version when the user asks for it.
//!
//! With "Check for updates" on (off by default), Launch asks GitHub for the newest release at
//! most once a day, when it starts or its window opens, so there is no timer and nothing wakes an
//! idle Launch. A newer version is only suggested. On Linux, [`self_update`](crate::self_update)
//! installs it once the user picks it; elsewhere, and for copies Launch can't replace (a system
//! package, a development build), picking it opens the release page.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use launch_core::{
    Action, IconRef, ItemId, ItemKind, LAUNCH_LATEST_RELEASE_API, LAUNCH_RELEASES_URL, SearchItem,
    UserPrefs,
};
use rune::{Latest, Waker};
use serde::{Deserialize, Serialize};

pub(crate) const CHECK_UPDATES_CMD_ID: &str = "builtin:check-updates";

/// The version this copy was built as.
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// How long one answer from GitHub is good for.
const CHECK_INTERVAL_SECS: i64 = 24 * 60 * 60;
/// How long to wait before trying again after a failed check.
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(60 * 60);
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RELEASE_JSON_BYTES: u64 = 2 * 1024 * 1024;

/// A published release, reduced to what this computer needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Release {
    pub version: String,
    /// The build for this computer; `None` when the release has none.
    pub build: Option<Build>,
}

/// A downloadable build and the checksum GitHub publishes for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Build {
    pub url: String,
    pub sha256: String,
}

impl Release {
    /// Reads GitHub's release JSON. `None` when it isn't a published release with a version tag.
    fn parse(json: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct Asset {
            name: String,
            browser_download_url: String,
            digest: Option<String>,
        }
        #[derive(Deserialize)]
        struct Reply {
            tag_name: String,
            #[serde(default)]
            draft: bool,
            #[serde(default)]
            prerelease: bool,
            #[serde(default)]
            assets: Vec<Asset>,
        }
        let reply: Reply = serde_json::from_str(json).ok()?;
        if reply.draft || reply.prerelease {
            return None;
        }
        let version = reply.tag_name.strip_prefix('v').unwrap_or(&reply.tag_name);
        parse_version(version)?;
        let wanted = linux_asset_name(version);
        let build = reply
            .assets
            .into_iter()
            .find(|asset| asset.name == wanted)
            .and_then(|asset| {
                let sha256 = asset.digest?.strip_prefix("sha256:")?.to_ascii_lowercase();
                let valid = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
                valid.then_some(Build {
                    url: asset.browser_download_url,
                    sha256,
                })
            });
        Some(Self {
            version: version.to_owned(),
            build,
        })
    }

    fn is_newer_than(&self, current: &str) -> bool {
        match (parse_version(&self.version), parse_version(current)) {
            (Some(new), Some(old)) => new.cmp(&old) == Ordering::Greater,
            _ => false,
        }
    }
}

/// `scripts/package-linux.sh` names the archive this way.
fn linux_asset_name(version: &str) -> String {
    format!("Launch-{version}-linux-{}.tar.gz", std::env::consts::ARCH)
}

/// `1.2.3` only: Launch's release tags have no suffixes.
fn parse_version(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.');
    let mut next = || {
        let part = parts.next()?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let parsed = [next()?, next()?, next()?];
    parts.next().is_none().then_some(parsed)
}

fn release_api_url() -> String {
    // Lets a test build look at a pretend release; release builds only ever ask GitHub.
    #[cfg(feature = "tooling")]
    if let Ok(url) = std::env::var("LAUNCH_UPDATE_API") {
        return url;
    }
    LAUNCH_LATEST_RELEASE_API.to_owned()
}

/// One GET with the system's certificate store, as for currency rates.
pub(crate) fn http_agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .user_agent("Launch")
        .build()
        .into()
}

fn fetch_latest(url: &str) -> Result<Release, String> {
    let json = http_agent(CHECK_TIMEOUT)
        .get(url)
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(MAX_RELEASE_JSON_BYTES)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    Release::parse(&json).ok_or_else(|| "unexpected release description".to_owned())
}

/// The last answer, kept so a restart neither asks again nor forgets the suggestion.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    checked_at: i64,
    latest: Option<Release>,
    /// The version the user answered "Later" to; its banner stays away.
    dismissed: Option<String>,
}

fn saved_path(data_dir: &Path) -> PathBuf {
    data_dir.join("update-check.json")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Install {
    #[default]
    Idle,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))] // only Linux installs by itself
    Running,
    /// In place; it starts the next time Launch does.
    Done,
    Failed(String),
}

/// What the launcher shows about an update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Banner {
    pub text: String,
    /// The button's label; `None` while there is nothing to press.
    pub button: Option<&'static str>,
    pub can_dismiss: bool,
}

/// What picking the update did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Picked {
    /// The download started, or already runs.
    Installing,
    /// The new version is in place: restart now.
    Restart,
    /// Launch can't install it: open this page.
    OpenPage(String),
}

#[derive(Default)]
pub(crate) struct Updates {
    enabled: bool,
    loaded: bool,
    saved: Saved,
    check: Latest<Result<Release, String>>,
    checking: bool,
    retry_after: Option<Instant>,
    install_job: Latest<Result<(), String>>,
    install: Install,
    /// The file an update would replace, when Launch may replace it.
    target: Option<PathBuf>,
}

impl Updates {
    pub(crate) fn set_waker(&self, waker: Waker) {
        self.check.set_waker(waker.clone());
        self.install_job.set_waker(waker);
    }

    /// Applies the preference and, the first time it's on, reads the last answer. True when that
    /// made a suggestion appear or go away.
    pub(crate) fn sync_enabled(&mut self, enabled: bool, data_dir: &Path) -> bool {
        let suggested = self.available().is_some();
        self.enabled = enabled;
        if enabled && !self.loaded {
            self.loaded = true;
            self.saved = std::fs::read(saved_path(data_dir))
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            self.find_target();
        }
        suggested != self.available().is_some()
    }

    /// Asks GitHub if the last answer is a day old. `allow_network` is false in headless runs
    /// and tests.
    pub(crate) fn check_if_due(&mut self, now_secs: i64, allow_network: bool) {
        if !allow_network || !self.is_due(now_secs) {
            return;
        }
        self.checking = true;
        self.check
            .request(release_api_url(), |url| fetch_latest(&url));
    }

    fn is_due(&self, now_secs: i64) -> bool {
        // A clock set back must not stop the checks, so an answer from the future is stale too.
        let age = now_secs - self.saved.checked_at;
        self.enabled
            && !self.checking
            && !(0..CHECK_INTERVAL_SECS).contains(&age)
            && self.retry_after.is_none_or(|t| Instant::now() >= t)
            && !matches!(self.install, Install::Running | Install::Done)
    }

    /// Call from `poll`. True when what [`Self::banner`] or [`Self::command_item`] show changed.
    pub(crate) fn take_landed(&mut self, data_dir: &Path, now_secs: i64) -> bool {
        let mut changed = false;
        if let Some(result) = self.check.take() {
            self.checking = false;
            match result {
                Ok(release) => {
                    self.retry_after = None;
                    self.saved.checked_at = now_secs;
                    self.saved.latest = Some(release);
                    self.save(data_dir);
                    self.find_target();
                    changed = true;
                }
                // Being offline is normal, so it isn't reported.
                Err(_) => self.retry_after = Some(Instant::now() + RETRY_AFTER_FAILURE),
            }
        }
        if let Some(result) = self.install_job.take() {
            self.install = match result {
                Ok(()) => Install::Done,
                Err(why) => {
                    eprintln!("launch: update failed: {why}");
                    Install::Failed(why)
                }
            };
            changed = true;
        }
        changed
    }

    fn save(&self, data_dir: &Path) {
        // A failed save only costs one more check after the next start.
        let _ = launch_core::write_json_atomic(&saved_path(data_dir), &self.saved);
    }

    /// Looks for the file to replace, only when there is something to replace it with.
    fn find_target(&mut self) {
        #[cfg(target_os = "linux")]
        if self.target.is_none() && self.available().is_some_and(|r| r.build.is_some()) {
            self.target = crate::self_update::replaceable_exe();
        }
    }

    /// The newer release, if there is one and the setting is on.
    fn available(&self) -> Option<&Release> {
        self.saved
            .latest
            .as_ref()
            .filter(|r| self.enabled && r.is_newer_than(CURRENT_VERSION))
    }

    /// Whether Launch can put `release` in place itself.
    fn can_install(&self, release: &Release) -> bool {
        release.build.is_some() && self.target.is_some()
    }

    /// True once the new version is in place and only a restart is missing.
    pub(crate) fn ready_to_restart(&self) -> bool {
        self.install == Install::Done
    }

    /// Has the coming quit start the installed version.
    pub(crate) fn restart_after_quit(&self) {
        #[cfg(target_os = "linux")]
        if let Some(exe) = &self.target {
            crate::self_update::restart_after_quit(exe.clone());
        }
    }

    /// The launcher's home screen suggestion, if there is one to show.
    pub(crate) fn banner(&self) -> Option<Banner> {
        let release = self.available()?;
        let version = &release.version;
        Some(match &self.install {
            Install::Running => Banner {
                text: format!("Downloading Launch {version}…"),
                button: None,
                can_dismiss: false,
            },
            Install::Done => Banner {
                text: format!("Launch {version} is installed"),
                button: Some("Restart"),
                can_dismiss: false,
            },
            Install::Failed(why) => Banner {
                text: format!("Couldn't update Launch: {why}"),
                button: Some("Try again"),
                can_dismiss: true,
            },
            Install::Idle if self.saved.dismissed.as_ref() == Some(version) => return None,
            Install::Idle => Banner {
                text: format!("Launch {version} is available"),
                button: Some(if self.can_install(release) {
                    "Update"
                } else {
                    "Download"
                }),
                can_dismiss: true,
            },
        })
    }

    /// "Later": hides this version's banner. The command still offers it.
    pub(crate) fn dismiss(&mut self, data_dir: &Path) {
        self.saved.dismissed = self.available().map(|r| r.version.clone());
        if matches!(self.install, Install::Failed(_)) {
            self.install = Install::Idle;
        }
        self.save(data_dir);
    }

    /// The user picked the update. `None` when there is nothing newer.
    pub(crate) fn pick(&mut self, data_dir: &Path) -> Option<Picked> {
        let release = self.available()?.clone();
        match self.install {
            Install::Running => return Some(Picked::Installing),
            Install::Done => return Some(Picked::Restart),
            Install::Idle | Install::Failed(_) => {}
        }
        #[cfg(target_os = "linux")]
        if let (Some(build), Some(target)) = (release.build.clone(), self.target.clone()) {
            self.install = Install::Running;
            let backup = data_dir.join("launch-previous");
            self.install_job.request((), move |()| {
                crate::self_update::install(&build, &target, &backup)
            });
            return Some(Picked::Installing);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = data_dir;
        Some(Picked::OpenPage(format!(
            "{LAUNCH_RELEASES_URL}/tag/v{}",
            release.version
        )))
    }

    /// The root command: "Check for Updates…" (opens the releases page), or the update itself
    /// once one is known. Empty when the user turned the command off.
    pub(crate) fn command_items(&self, prefs: &UserPrefs) -> Vec<SearchItem> {
        if !prefs.command_pref(CHECK_UPDATES_CMD_ID).enabled {
            return Vec::new();
        }
        let (title, subtitle, action) = match self.available() {
            Some(release) => (
                format!("Update Launch to {}", release.version),
                if self.can_install(release) {
                    format!("You have {CURRENT_VERSION} · download, install and restart")
                } else {
                    format!("You have {CURRENT_VERSION} · open the release page")
                },
                Action::UpdateLaunch,
            ),
            None => (
                "Check for Updates…".to_owned(),
                "Open GitHub Releases in your browser".to_owned(),
                Action::OpenUrl(LAUNCH_RELEASES_URL.to_owned()),
            ),
        };
        vec![SearchItem {
            id: ItemId(CHECK_UPDATES_CMD_ID.to_owned()),
            kind: ItemKind::Builtin,
            title,
            subtitle,
            icon: IconRef::Symbol("↗"),
            keywords: [
                "update",
                "updates",
                "check for updates",
                "upgrade",
                "release",
                "releases",
                "version",
                "github",
            ]
            .map(str::to_owned)
            .to_vec(),
            actions: vec![action],
        }]
    }

    /// Pretends the last check found `version`, with a build for this computer.
    #[cfg(test)]
    pub(crate) fn pretend_available(&mut self, version: &str, target: Option<PathBuf>) {
        self.enabled = true;
        self.loaded = true;
        self.saved.latest = Some(Release {
            version: version.to_owned(),
            build: Some(Build {
                url: "http://127.0.0.1:9/launch.tar.gz".to_owned(),
                sha256: "0".repeat(64),
            }),
        });
        self.target = target;
    }
}

#[cfg(test)]
mod tests {
    use launch_core::CommandPref;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("launch-updates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn release_json(tag: &str, asset: &str) -> String {
        serde_json::json!({
            "tag_name": tag, "draft": false, "prerelease": false,
            "assets": [
                { "name": "SHA256SUMS.txt", "browser_download_url": "https://x/sums", "digest": null },
                { "name": asset, "browser_download_url": "https://x/launch.tar.gz",
                  "digest": format!("sha256:{}", "AB".repeat(32)) },
            ],
        })
        .to_string()
    }

    #[test]
    fn default_prefs_include_check_updates_command() {
        let items = Updates::default().command_items(&UserPrefs::default());
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.id.0, CHECK_UPDATES_CMD_ID);
        assert_eq!(item.kind, ItemKind::Builtin);
        assert_eq!(item.title, "Check for Updates…");
        assert_eq!(
            item.actions,
            vec![Action::OpenUrl(LAUNCH_RELEASES_URL.to_owned())]
        );
    }

    #[test]
    fn disabled_command_pref_hides_check_updates_command() {
        let mut prefs = UserPrefs::default();
        prefs.commands.insert(
            CHECK_UPDATES_CMD_ID.to_owned(),
            CommandPref {
                enabled: false,
                ..CommandPref::default()
            },
        );
        assert!(Updates::default().command_items(&prefs).is_empty());
    }

    #[test]
    fn opening_releases_url_is_explicit_and_headless_safe() {
        let _ = crate::url_open::take_requests();
        let items = Updates::default().command_items(&UserPrefs::default());
        let Some(Action::OpenUrl(url)) = items[0].actions.first() else {
            panic!("expected OpenUrl action");
        };
        crate::url_open::open(&launch_quicklinks::OpenTarget::Url(url.clone()), None)
            .expect("test url_open should record without launching a browser");
        let recorded = crate::url_open::take_requests();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0].target,
            launch_quicklinks::OpenTarget::Url(LAUNCH_RELEASES_URL.to_owned())
        );
        assert_eq!(recorded[0].app, None);
    }

    #[test]
    fn versions_compare_as_numbers_and_reject_anything_else() {
        let release = |v: &str| Release {
            version: v.to_owned(),
            build: None,
        };
        assert!(release("0.5.13").is_newer_than("0.5.12"));
        assert!(release("0.10.0").is_newer_than("0.9.9"));
        assert!(!release("0.5.12").is_newer_than("0.5.12"));
        assert!(!release("0.5.9").is_newer_than("0.5.12"));
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1.2.+3",
            "1..3",
            "1.2.3-rc1",
        ] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn release_json_picks_this_computers_build_and_its_checksum() {
        let release =
            Release::parse(&release_json("v9.1.0", &linux_asset_name("9.1.0"))).expect("release");
        assert_eq!(release.version, "9.1.0");
        assert_eq!(
            release.build,
            Some(Build {
                url: "https://x/launch.tar.gz".to_owned(),
                sha256: "ab".repeat(32),
            })
        );
        // No build for this computer: still a release to suggest.
        let other = Release::parse(&release_json("v9.1.0", "Launch-9.1.0-universal.dmg"));
        assert_eq!(other.expect("release").build, None);
        // A build without a checksum is not one Launch may install.
        let json = release_json("v9.1.0", &linux_asset_name("9.1.0")).replace("sha256:", "md5:");
        assert_eq!(Release::parse(&json).expect("release").build, None);

        let prerelease =
            release_json("v9.1.0", "x").replace("\"prerelease\":false", "\"prerelease\":true");
        assert_eq!(Release::parse(&prerelease), None);
        assert_eq!(Release::parse(&release_json("nightly", "x")), None);
        assert_eq!(Release::parse("{\"message\":\"rate limit\"}"), None);
    }

    #[test]
    fn checks_only_when_on_and_a_day_after_the_last_answer() {
        let day = CHECK_INTERVAL_SECS;
        let mut updates = Updates::default();
        assert!(!updates.is_due(10 * day), "off by default");
        updates.enabled = true;
        assert!(updates.is_due(10 * day));
        updates.check_if_due(10 * day, false);
        assert!(!updates.checking, "no network in headless runs");

        updates.saved.checked_at = 10 * day;
        assert!(!updates.is_due(10 * day + 60));
        assert!(updates.is_due(11 * day));
        assert!(updates.is_due(9 * day), "clock set back");
        updates.retry_after = Some(Instant::now() + RETRY_AFTER_FAILURE);
        assert!(!updates.is_due(11 * day), "just failed");
        updates.retry_after = None;
        updates.install = Install::Running;
        assert!(!updates.is_due(11 * day), "installing");
    }

    #[test]
    fn suggestion_survives_a_restart_and_later_hides_only_that_version() {
        let dir = temp_dir("later");
        let mut updates = Updates::default();
        updates.pretend_available("99.0.0", None);
        let banner = updates.banner().expect("banner");
        assert_eq!(banner.text, "Launch 99.0.0 is available");
        assert_eq!(banner.button, Some("Download"));
        updates.dismiss(&dir);
        assert_eq!(updates.banner(), None);

        let mut again = Updates::default();
        again.sync_enabled(false, &dir);
        assert_eq!(
            again.command_items(&UserPrefs::default())[0].title,
            "Check for Updates…"
        );
        assert!(again.sync_enabled(true, &dir));
        assert_eq!(again.banner(), None);
        let item = again.command_items(&UserPrefs::default()).remove(0);
        assert_eq!(item.title, "Update Launch to 99.0.0");
        assert_eq!(item.actions, vec![Action::UpdateLaunch]);
        again.saved.latest.as_mut().expect("latest").version = "99.0.1".to_owned();
        assert!(again.banner().is_some());

        // Turning the setting off stops the suggestions at once.
        again.sync_enabled(false, &dir);
        assert_eq!(again.banner(), None);
        assert_eq!(again.pick(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copies_launch_cannot_replace_open_the_release_page() {
        let dir = temp_dir("page");
        let mut updates = Updates::default();
        updates.pretend_available("99.0.0", None);
        assert_eq!(
            updates.pick(&dir),
            Some(Picked::OpenPage(format!(
                "{LAUNCH_RELEASES_URL}/tag/v99.0.0"
            )))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
