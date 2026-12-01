//! Manual update check root command (zero background network).

use launch_core::{Action, IconRef, ItemId, ItemKind, LAUNCH_RELEASES_URL, SearchItem, UserPrefs};

pub(crate) const CHECK_UPDATES_CMD_ID: &str = "builtin:check-updates";

/// Returns the manual "Check for Updates…" root command when enabled.
///
/// Clicking or running it opens [`LAUNCH_RELEASES_URL`] in the user's browser; Launch never
/// makes background update requests.
pub(crate) fn update_command_items(prefs: &UserPrefs) -> Vec<SearchItem> {
    if !prefs.command_pref(CHECK_UPDATES_CMD_ID).enabled {
        return Vec::new();
    }
    vec![SearchItem {
        id: ItemId(CHECK_UPDATES_CMD_ID.to_owned()),
        kind: ItemKind::Builtin,
        title: "Check for Updates…".to_owned(),
        subtitle: "Open GitHub Releases in your browser".to_owned(),
        icon: IconRef::Symbol("↗"),
        keywords: vec![
            "update".to_owned(),
            "updates".to_owned(),
            "check for updates".to_owned(),
            "release".to_owned(),
            "releases".to_owned(),
            "version".to_owned(),
            "github".to_owned(),
        ],
        actions: vec![Action::OpenUrl(LAUNCH_RELEASES_URL.to_owned())],
    }]
}

#[cfg(test)]
mod tests {
    use launch_core::CommandPref;

    use super::*;

    #[test]
    fn default_prefs_include_check_updates_command() {
        let items = update_command_items(&UserPrefs::default());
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
        assert!(update_command_items(&prefs).is_empty());
    }

    #[test]
    fn opening_releases_url_is_explicit_and_headless_safe() {
        let _ = crate::url_open::take_requests();
        let items = update_command_items(&UserPrefs::default());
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
}
