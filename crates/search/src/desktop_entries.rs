//! Linux app discovery: freedesktop Desktop Entry files (`*.desktop`) from the XDG
//! `applications` directories.
//!
//! Follows the Desktop Entry spec where it matters for a launcher: only `Type=Application` in the
//! `[Desktop Entry]` group, `NoDisplay`/`Hidden` entries skipped, `OnlyShowIn`/`NotShowIn` matched
//! against `XDG_CURRENT_DESKTOP`, `TryExec` checked on `PATH`, and the first directory wins for a
//! desktop-file ID (`$XDG_DATA_HOME` overrides `$XDG_DATA_DIRS`, so a user's copy hides the
//! system one). Pure parsing plus `std::fs`; no processes, no D-Bus.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use launch_core::{Action, IconRef, ItemId, ItemKind, SearchItem};

/// Launch's own entry (`packaging/linux/dev.launch.app.desktop`), never listed.
pub const SELF_DESKTOP_ID: &str = "dev.launch.app.desktop";

/// One of an entry's extra actions (`[Desktop Action new-private-window]`): what docks and app
/// menus show when the app is right-clicked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopAction {
    pub id: String,
    pub name: String,
    /// Optional only for `DBusActivatable` apps, which take the action over the bus.
    pub exec: Option<String>,
}

/// The parts of a `[Desktop Entry]` a launcher uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopEntry {
    pub name: String,
    pub generic_name: Option<String>,
    pub comment: Option<String>,
    pub keywords: Vec<String>,
    pub exec: Option<String>,
    pub try_exec: Option<String>,
    pub icon: Option<String>,
    pub terminal: bool,
    pub categories: Vec<String>,
    pub no_display: bool,
    pub hidden: bool,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    pub is_application: bool,
    /// The window class the app's windows carry, when it differs from the desktop-file ID.
    pub startup_wm_class: Option<String>,
    /// `DBusActivatable=true`: the app is started with `org.freedesktop.Application.Activate`
    /// on the bus name of its desktop-file ID rather than its `Exec` line.
    pub dbus_activatable: bool,
    /// Its runnable actions, in the order of the `Actions` key.
    pub actions: Vec<DesktopAction>,
}

impl DesktopEntry {
    /// Parses the `[Desktop Entry]` group and the `[Desktop Action …]` groups it lists. `locales` are tried in order for localized keys
    /// (`Name[de_DE]`, then `Name[de]`), before the plain key.
    pub fn parse(text: &str, locales: &[String]) -> Option<Self> {
        let mut groups: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
        let mut group = "";
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') {
                group = line;
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                groups
                    .entry(group)
                    .or_default()
                    .entry(key.trim())
                    .or_insert(value.trim());
            }
        }
        let raw = groups.get("[Desktop Entry]")?;
        let get_in = |raw: &HashMap<&str, &str>, key: &str| -> Option<String> {
            locales
                .iter()
                .find_map(|l| raw.get(format!("{key}[{l}]").as_str()))
                .or_else(|| raw.get(key))
                .map(|v| unescape(v))
        };
        let get = |key: &str| get_in(raw, key);
        let flag = |key: &str| get(key).is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let list = |key: &str| get(key).map(|v| split_list(&v)).unwrap_or_default();

        let name = get("Name").filter(|n| !n.is_empty())?;
        let dbus_activatable = flag("DBusActivatable");
        let actions = list("Actions")
            .into_iter()
            .filter_map(|id| {
                let raw = groups.get(format!("[Desktop Action {id}]").as_str())?;
                let name = get_in(raw, "Name").filter(|n| !n.is_empty())?;
                let exec = get_in(raw, "Exec").filter(|e| !e.is_empty());
                (exec.is_some() || dbus_activatable).then_some(DesktopAction { id, name, exec })
            })
            .collect();
        Some(Self {
            name,
            generic_name: get("GenericName").filter(|s| !s.is_empty()),
            comment: get("Comment").filter(|s| !s.is_empty()),
            keywords: list("Keywords"),
            exec: get("Exec").filter(|s| !s.is_empty()),
            try_exec: get("TryExec").filter(|s| !s.is_empty()),
            icon: get("Icon").filter(|s| !s.is_empty()),
            terminal: flag("Terminal"),
            categories: list("Categories"),
            no_display: flag("NoDisplay"),
            hidden: flag("Hidden"),
            only_show_in: list("OnlyShowIn"),
            not_show_in: list("NotShowIn"),
            is_application: raw.get("Type").is_some_and(|t| *t == "Application"),
            startup_wm_class: get("StartupWMClass").filter(|s| !s.is_empty()),
            dbus_activatable,
            actions,
        })
    }

    /// The entry as its action `id` runs it: the same app with the action's `Exec` line.
    pub fn for_action(&self, id: &str) -> Option<Self> {
        let action = self.actions.iter().find(|a| a.id == id)?;
        Some(Self {
            exec: action.exec.clone(),
            ..self.clone()
        })
    }

    /// Whether a launcher should list it on `desktops` (`XDG_CURRENT_DESKTOP`, split on `:`).
    pub fn visible_on(&self, desktops: &[String]) -> bool {
        if !self.is_application || self.no_display || self.hidden || self.exec.is_none() {
            return false;
        }
        let on = |list: &[String]| {
            list.iter()
                .any(|d| desktops.iter().any(|c| c.eq_ignore_ascii_case(d)))
        };
        if !self.only_show_in.is_empty() && !on(&self.only_show_in) {
            return false;
        }
        !on(&self.not_show_in)
    }

    /// The program and arguments to run: `Exec` split into words by the spec's quoting rules,
    /// with field codes removed (no files or URLs are passed), `%c` as the name, `%i` as
    /// `--icon <icon>` and `%%` as `%`.
    pub fn argv(&self) -> Option<Vec<String>> {
        let mut argv = Vec::new();
        for word in exec_words(self.exec.as_deref()?)? {
            match word.as_str() {
                "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" | "%k" => {}
                "%i" => {
                    if let Some(icon) = &self.icon {
                        argv.push("--icon".to_owned());
                        argv.push(icon.clone());
                    }
                }
                _ => argv.push(expand_field_codes(&word, &self.name)),
            }
        }
        (!argv.is_empty() && !argv[0].is_empty()).then_some(argv)
    }

    /// The command line to run: [`Self::argv`] with every word shell-quoted, so nothing in the
    /// entry (`;`, `$(…)`, backticks) is read by the shell as anything but a literal argument.
    pub fn command_line(&self) -> Option<String> {
        let argv = self.argv()?;
        Some(
            argv.iter()
                .map(|a| shell_quote(a))
                .collect::<Vec<_>>()
                .join(" "),
        )
    }
}

/// Splits an `Exec` value into words: whitespace separates them, and a double-quoted part keeps
/// spaces, with `\"`, `` \` ``, `\$` and `\\` escaped inside it. `None` for an unclosed quote.
fn exec_words(exec: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            e @ ('"' | '`' | '$' | '\\') => word.push(e),
                            other => {
                                word.push('\\');
                                word.push(other);
                            }
                        },
                        other => word.push(other),
                    }
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    Some(words)
}

/// Expands field codes inside one word: `%%` to `%`, `%c` to `name`, others to nothing.
fn expand_field_codes(word: &str, name: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('%') => out.push('%'),
            Some('c') => out.push_str(name),
            _ => {}
        }
    }
    out
}

/// `XDG_CURRENT_DESKTOP`, split on `:`.
pub fn current_desktops() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .map(|s| split_list_on(&s, ':'))
        .unwrap_or_default()
}

/// Locale fallbacks for localized keys, from `LC_ALL`, `LC_MESSAGES`, then `LANG`:
/// `de_DE.UTF-8@euro` gives `de_DE@euro`, `de_DE`, `de@euro`, `de`.
pub fn locale_fallbacks() -> Vec<String> {
    let raw = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default();
    locale_fallbacks_for(&raw)
}

fn locale_fallbacks_for(raw: &str) -> Vec<String> {
    if raw.is_empty() || raw == "C" || raw.starts_with("C.") || raw == "POSIX" {
        return Vec::new();
    }
    let (rest, modifier) = match raw.split_once('@') {
        Some((r, m)) => (r, Some(m)),
        None => (raw, None),
    };
    let rest = rest.split('.').next().unwrap_or(rest);
    let (lang, country) = match rest.split_once('_') {
        Some((l, c)) => (l, Some(c)),
        None => (rest, None),
    };
    let mut out = Vec::new();
    if let (Some(c), Some(m)) = (country, modifier) {
        out.push(format!("{lang}_{c}@{m}"));
    }
    if let Some(c) = country {
        out.push(format!("{lang}_{c}"));
    }
    if let Some(m) = modifier {
        out.push(format!("{lang}@{m}"));
    }
    out.push(lang.to_owned());
    out
}

/// Discovers launchable apps in `dirs` (precedence order) as search items. Each item's icon and
/// action point at its `.desktop` file: Rune resolves `Icon=` through the icon theme, and the app
/// runs it through [`DesktopEntry::command_line`].
pub fn discover(dirs: &[PathBuf], desktops: &[String], locales: &[String]) -> Vec<SearchItem> {
    let mut items = Vec::new();
    for_each_entry(dirs, locales, |id, path, entry| {
        let runnable = entry.try_exec.as_deref().is_none_or(on_path);
        if entry.visible_on(desktops) && runnable {
            items.push(search_item(&id, &path, &entry));
        }
    });
    items
}

/// Calls `f(id, path, entry)` for each `.desktop` file in `dirs` (precedence order). The first
/// directory to define an ID wins, even if that entry is hidden; Launch's own entry is skipped.
fn for_each_entry(
    dirs: &[PathBuf],
    locales: &[String],
    mut f: impl FnMut(String, PathBuf, DesktopEntry),
) {
    let mut claimed: HashSet<String> = HashSet::new();
    for dir in dirs {
        let mut files = Vec::new();
        collect_desktop_files(dir, dir, 0, &mut files);
        files.sort();
        for (id, path) in files {
            if !claimed.insert(id.clone()) || id == SELF_DESKTOP_ID {
                continue;
            }
            if let Some(entry) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| DesktopEntry::parse(&text, locales))
            {
                f(id, path, entry);
            }
        }
    }
}

fn search_item(id: &str, path: &Path, entry: &DesktopEntry) -> SearchItem {
    let mut keywords: Vec<String> = entry.keywords.iter().map(|k| k.to_lowercase()).collect();
    if let Some(generic) = &entry.generic_name {
        keywords.push(generic.to_lowercase());
    }
    keywords.extend(exec_program(entry.exec.as_deref()));
    keywords.sort();
    keywords.dedup();
    let subtitle = entry
        .generic_name
        .clone()
        .or_else(|| entry.comment.clone())
        .unwrap_or_default();
    SearchItem {
        id: ItemId(format!("app:{id}")),
        kind: ItemKind::App,
        title: entry.name.clone(),
        subtitle,
        icon: IconRef::AppBundle(path.to_path_buf()),
        keywords,
        actions: vec![Action::OpenPath(path.to_path_buf())],
    }
}

/// An installed application, for naming running processes and windows (System Monitor,
/// Open Ports).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledApp {
    pub path: PathBuf,
    pub name: String,
    /// Desktop-file ID without `.desktop`, lowercased (`org.xfce.mousepad`).
    id: String,
    wm_class: Option<String>,
    /// The `Exec` program's file name, lowercased (`mousepad`).
    exec_bin: Option<String>,
    /// Shown in menus (not `NoDisplay`), so a matching background process counts as an app.
    pub listed: bool,
}

/// Every application entry in `dirs` (first ID wins), hidden ones included, for matching.
pub fn installed_apps(dirs: &[PathBuf], locales: &[String]) -> Vec<InstalledApp> {
    let mut apps = Vec::new();
    for_each_entry(dirs, locales, |id, path, entry| {
        if entry.is_application && !entry.hidden {
            apps.push(InstalledApp {
                id: id.trim_end_matches(".desktop").to_lowercase(),
                wm_class: entry.startup_wm_class.as_deref().map(str::to_lowercase),
                exec_bin: exec_program(entry.exec.as_deref()),
                listed: !entry.no_display,
                name: entry.name,
                path,
            });
        }
    });
    apps
}

/// The `Exec` line's program file name, skipping an `env VAR=…` prefix.
fn exec_program(exec: Option<&str>) -> Option<String> {
    let words = exec_words(exec?)?;
    let mut words = words.iter();
    let mut program = words.next()?;
    if Path::new(program).file_name().and_then(|n| n.to_str()) == Some("env") {
        program = words.find(|w| !w.contains('=') && !w.starts_with('-'))?;
    }
    Path::new(program)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_lowercase)
}

/// The app a window with this class belongs to: by `StartupWMClass`, desktop-file ID (or its
/// last dotted part), then `Exec` program.
pub fn app_for_window_class<'a>(apps: &'a [InstalledApp], class: &str) -> Option<&'a InstalledApp> {
    let class = class.to_lowercase();
    if class.is_empty() {
        return None;
    }
    apps.iter()
        .find(|a| a.wm_class.as_deref() == Some(class.as_str()))
        .or_else(|| apps.iter().find(|a| a.id == class))
        .or_else(|| {
            apps.iter()
                .find(|a| a.id.rsplit('.').next() == Some(class.as_str()))
        })
        .or_else(|| {
            apps.iter()
                .find(|a| a.exec_bin.as_deref() == Some(class.as_str()))
        })
}

/// The listed app whose `Exec` program is `executable` (a process's file name).
pub fn app_for_executable<'a>(
    apps: &'a [InstalledApp],
    executable: &str,
) -> Option<&'a InstalledApp> {
    let executable = executable.to_lowercase();
    apps.iter()
        .find(|a| a.listed && a.exec_bin.as_deref() == Some(executable.as_str()))
}

/// `(desktop-file ID, path)` for each `*.desktop` under `root`; the ID is the path relative to
/// `root` with `/` replaced by `-`.
fn collect_desktop_files(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if depth < 4 {
                collect_desktop_files(root, &path, depth + 1, out);
            }
        } else if path.extension().is_some_and(|e| e == "desktop")
            && let Ok(rel) = path.strip_prefix(root)
            && let Some(rel) = rel.to_str()
        {
            out.push((rel.replace('/', "-"), path));
        }
    }
}

/// Whether `program` is an existing file, either as given (absolute) or on `PATH`.
pub fn on_path(program: &str) -> bool {
    let p = Path::new(program);
    if p.is_absolute() {
        return p.is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// Single-quotes `s` for `sh -c`.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@".contains(c))
    {
        return s.to_owned();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            // Keep `\;` for list splitting.
            Some(';') => out.push_str("\\;"),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn split_list(v: &str) -> Vec<String> {
    split_list_on(v, ';')
}

fn split_list_on(v: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = v.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&sep) {
            cur.push(sep);
            chars.next();
        } else if c == sep {
            if !cur.trim().is_empty() {
                out.push(cur.trim().to_owned());
            }
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_owned());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_keep_their_order_and_run_their_own_exec() {
        let text = "[Desktop Entry]\nType=Application\nName=Browser\nExec=browser %U\n\
            Actions=private;new;missing;no-exec;\n\
            [Desktop Action new]\nName=New Window\nExec=browser --new-window %u\n\
            [Desktop Action private]\nName=New Private Window\n\
            Name[de]=Neues privates Fenster\nExec=browser --private-window %u\n\
            [Desktop Action no-exec]\nName=Broken\n\
            [Desktop Action unlisted]\nName=Unlisted\nExec=browser --unlisted\n";
        let names = |entry: &DesktopEntry| -> Vec<String> {
            entry.actions.iter().map(|a| a.name.clone()).collect()
        };
        let entry = DesktopEntry::parse(text, &[]).unwrap();
        assert_eq!(names(&entry), ["New Private Window", "New Window"]);
        // The action groups don't leak into the entry itself.
        assert_eq!(entry.name, "Browser");
        assert_eq!(entry.command_line().as_deref(), Some("browser"));
        let private = entry.for_action("private").unwrap();
        assert_eq!(
            private.command_line().as_deref(),
            Some("browser --private-window")
        );
        assert_eq!(entry.for_action("unlisted"), None);

        let german = DesktopEntry::parse(text, &["de".to_owned()]).unwrap();
        assert_eq!(names(&german), ["Neues privates Fenster", "New Window"]);

        // A D-Bus app's actions need no Exec line.
        let dbus = text.replace("Exec=browser %U", "Exec=browser %U\nDBusActivatable=true");
        let dbus = DesktopEntry::parse(&dbus, &[]).unwrap();
        assert_eq!(names(&dbus), ["New Private Window", "New Window", "Broken"]);
    }

    #[test]
    fn installed_apps_match_window_classes_and_executables() {
        let tmp = launch_core::test_support::TempDir::new("installed");
        let dir = tmp.path().to_path_buf();
        let write = |name: &str, body: &str| {
            std::fs::write(
                dir.join(name),
                format!("[Desktop Entry]\nType=Application\n{body}"),
            )
            .unwrap();
        };
        write(
            "org.xfce.mousepad.desktop",
            "Name=Mousepad\nExec=mousepad %U\n",
        );
        write(
            "code.desktop",
            "Name=Code\nExec=env FOO=1 /usr/bin/code-oss --x\nStartupWMClass=Code-OSS\n",
        );
        write(
            "helper.desktop",
            "Name=Helper\nExec=helperd\nNoDisplay=true\n",
        );
        let apps = installed_apps(std::slice::from_ref(&dir), &[]);
        let name = |a: Option<&InstalledApp>| a.map(|a| a.name.clone());
        assert_eq!(
            name(app_for_window_class(&apps, "org.xfce.mousepad")),
            Some("Mousepad".into())
        );
        assert_eq!(
            name(app_for_window_class(&apps, "mousepad")),
            Some("Mousepad".into())
        );
        assert_eq!(
            name(app_for_window_class(&apps, "code-oss")),
            Some("Code".into())
        );
        assert_eq!(
            name(app_for_executable(&apps, "code-oss")),
            Some("Code".into())
        );
        assert_eq!(
            app_for_executable(&apps, "helperd"),
            None,
            "NoDisplay entries aren't apps"
        );
        assert_eq!(
            name(app_for_window_class(&apps, "helperd")),
            Some("Helper".into())
        );
    }

    const FIREFOX: &str = "\
[Desktop Entry]
Version=1.0
Name=Firefox
Name[de]=Firefox-Browser
GenericName=Web Browser
Comment=Browse the World Wide Web
Keywords=Internet;WWW;Browser;Web;Explorer;
Exec=/usr/lib/firefox/firefox %u
Icon=firefox
Terminal=false
Type=Application
Categories=Network;WebBrowser;

[Desktop Action new-window]
Name=New Window
Exec=/usr/lib/firefox/firefox --new-window %u
";

    #[test]
    fn parses_main_group_only() {
        let e = DesktopEntry::parse(FIREFOX, &[]).unwrap();
        assert_eq!(e.name, "Firefox");
        assert_eq!(e.generic_name.as_deref(), Some("Web Browser"));
        assert_eq!(
            e.keywords,
            ["Internet", "WWW", "Browser", "Web", "Explorer"]
        );
        assert_eq!(e.exec.as_deref(), Some("/usr/lib/firefox/firefox %u"));
        assert_eq!(e.icon.as_deref(), Some("firefox"));
        assert!(e.is_application && !e.terminal);
        assert_eq!(e.categories, ["Network", "WebBrowser"]);
    }

    #[test]
    fn localized_keys_follow_locale_fallbacks() {
        let locales = locale_fallbacks_for("de_DE.UTF-8");
        assert_eq!(locales, ["de_DE", "de"]);
        let e = DesktopEntry::parse(FIREFOX, &locales).unwrap();
        assert_eq!(e.name, "Firefox-Browser");
        assert_eq!(
            locale_fallbacks_for("sr_RS@latin"),
            ["sr_RS@latin", "sr_RS", "sr@latin", "sr"]
        );
        assert!(locale_fallbacks_for("C.UTF-8").is_empty());
    }

    #[test]
    fn command_line_drops_field_codes() {
        let e = DesktopEntry::parse(FIREFOX, &[]).unwrap();
        assert_eq!(
            e.command_line().as_deref(),
            Some("/usr/lib/firefox/firefox")
        );
        let e = DesktopEntry {
            name: "My App".into(),
            icon: Some("my-app".into()),
            exec: Some("app --name %c %i --files %F 100%%".into()),
            ..Default::default()
        };
        assert_eq!(
            e.command_line().as_deref(),
            Some("app --name 'My App' --icon my-app --files '100%'")
        );
    }

    #[test]
    fn exec_follows_the_quoting_rules_and_never_reaches_the_shell() {
        let entry = |exec: &str| DesktopEntry {
            name: "A".into(),
            exec: Some(exec.into()),
            ..Default::default()
        };
        assert_eq!(
            entry(r#""/opt/My App/run" --title "say \"hi\" \$HOME" %U"#).argv(),
            Some(vec![
                "/opt/My App/run".to_owned(),
                "--title".to_owned(),
                r#"say "hi" $HOME"#.to_owned(),
            ])
        );
        assert_eq!(
            entry("app; touch /tmp/x $(id) `id`")
                .command_line()
                .as_deref(),
            Some("'app;' touch /tmp/x '$(id)' '`id`'")
        );
        assert_eq!(
            entry(r#"sh -c "echo 1; echo 2""#).command_line().as_deref(),
            Some("sh -c 'echo 1; echo 2'")
        );
        assert_eq!(entry(r#"app "unclosed"#).argv(), None);
        assert_eq!(entry("%U").argv(), None);
    }

    #[test]
    fn visibility_rules() {
        let base = DesktopEntry::parse(FIREFOX, &[]).unwrap();
        let hypr = vec!["Hyprland".to_owned()];
        assert!(base.visible_on(&hypr));
        assert!(
            !DesktopEntry {
                no_display: true,
                ..base.clone()
            }
            .visible_on(&hypr)
        );
        assert!(
            !DesktopEntry {
                hidden: true,
                ..base.clone()
            }
            .visible_on(&hypr)
        );
        let gnome_only = DesktopEntry {
            only_show_in: vec!["GNOME".into()],
            ..base.clone()
        };
        assert!(!gnome_only.visible_on(&hypr));
        assert!(gnome_only.visible_on(&["GNOME".into()]));
        let not_hypr = DesktopEntry {
            not_show_in: vec!["Hyprland".into()],
            ..base.clone()
        };
        assert!(!not_hypr.visible_on(&hypr));
        assert!(
            !DesktopEntry {
                is_application: false,
                ..base
            }
            .visible_on(&hypr)
        );
    }

    #[test]
    fn unescapes_values_and_lists() {
        let text = "[Desktop Entry]\nType=Application\nName=A\\sB\nExec=a\nKeywords=x\\;y;z;\n";
        let e = DesktopEntry::parse(text, &[]).unwrap();
        assert_eq!(e.name, "A B");
        assert_eq!(e.keywords, ["x;y", "z"]);
    }

    #[test]
    #[cfg(unix)] // XDG paths and desktop-file IDs are Unix-shaped.
    fn application_dirs_order_and_defaults() {
        assert_eq!(
            launch_core::xdg_application_dirs_from(Some("/home/u/.local/share".into()), None),
            [
                PathBuf::from("/home/u/.local/share/applications"),
                PathBuf::from("/usr/local/share/applications"),
                PathBuf::from("/usr/share/applications"),
            ]
        );
        assert_eq!(
            launch_core::xdg_application_dirs_from(Some("/d".into()), Some("/a:rel:/a:/b".into())),
            [
                PathBuf::from("/d/applications"),
                PathBuf::from("/a/applications"),
                PathBuf::from("/b/applications"),
            ]
        );
    }

    #[test]
    #[cfg(unix)] // XDG paths and desktop-file IDs are Unix-shaped.
    fn discover_prefers_first_dir_and_skips_hidden() {
        let tmp = launch_core::test_support::TempDir::new("desktop");
        let root = tmp.path().to_path_buf();
        let user = root.join("user");
        let system = root.join("system");
        std::fs::create_dir_all(user.join("vendor")).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        let app = |name: &str, extra: &str| {
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec=true\n{extra}")
        };
        std::fs::write(system.join("firefox.desktop"), app("Firefox", "")).unwrap();
        std::fs::write(user.join("firefox.desktop"), app("Firefox (mine)", "")).unwrap();
        std::fs::write(
            system.join("hidden.desktop"),
            app("Hidden", "NoDisplay=true"),
        )
        .unwrap();
        std::fs::write(
            user.join("vendor/tool.desktop"),
            app("Tool", "Keywords=util;"),
        )
        .unwrap();
        std::fs::write(
            system.join("missing.desktop"),
            app("Missing", "TryExec=/nonexistent/launch-test-bin"),
        )
        .unwrap();

        let items = discover(&[user.clone(), system.clone()], &[], &[]);
        let mut titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
        titles.sort();
        assert_eq!(titles, ["Firefox (mine)", "Tool"]);
        let tool = items.iter().find(|i| i.title == "Tool").unwrap();
        assert_eq!(tool.id.0, "app:vendor-tool.desktop");
        assert!(tool.keywords.contains(&"util".to_owned()));
        assert!(matches!(&tool.icon, IconRef::AppBundle(p) if p.ends_with("vendor/tool.desktop")));
    }

    #[test]
    fn shell_quote_cases() {
        assert_eq!(shell_quote("firefox"), "firefox");
        assert_eq!(shell_quote("My App"), "'My App'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }
}
