//! Windows app discovery: Start Menu shortcuts (`*.lnk`) plus the apps of the Start menu's
//! "All apps" list (`shell:AppsFolder`, which holds the Store/UWP apps).
//!
//! Everything here is plain parsing and `std::fs`, so it is unit-tested on every platform: the
//! Start Menu walk, the `.lnk` target read (MS-SHLLINK `LinkInfo`, `StringData` and the
//! environment-variable block), the filter for uninstallers, help files and web links, and the
//! dedupe. The `shell:AppsFolder` list itself comes from COM in `launch-macos-ffi`.
//!
//! Shortcuts are opened as files (the shell follows them). An AppsFolder app is the path
//! `shell:AppsFolder\<AppUserModelID>`, which the shell also parses for its icon; the app starts
//! it with [`apps_folder_id`] and `launch_macos_ffi::activate_app`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use launch_core::{Action, IconRef, ItemId, ItemKind, SearchItem};

/// The prefix of an AppsFolder app's path.
pub const APPS_FOLDER_PREFIX: &str = r"shell:AppsFolder\";

/// How deep the Start Menu walk goes below each root.
const MAX_DEPTH: usize = 6;

/// The AppUserModelID (or parsing name) of an AppsFolder app's path, `None` for real paths.
pub fn apps_folder_id(path: &Path) -> Option<&str> {
    let raw = path.to_str()?;
    let prefix = raw.get(..APPS_FOLDER_PREFIX.len())?;
    if !prefix.eq_ignore_ascii_case(APPS_FOLDER_PREFIX) {
        return None;
    }
    Some(&raw[APPS_FOLDER_PREFIX.len()..]).filter(|id| !id.is_empty())
}

/// The path that stands for the AppsFolder app with this parsing name.
pub fn apps_folder_path(parsing_name: &str) -> PathBuf {
    PathBuf::from(format!("{APPS_FOLDER_PREFIX}{parsing_name}"))
}

/// A Start Menu shortcut and what it points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    /// The `.lnk` file.
    pub path: PathBuf,
    /// Its folder below the Start Menu root (`Accessories`), empty at the root.
    pub folder: String,
    /// The target file, when the shortcut names one (advertised MSI and Store shortcuts don't).
    pub target: Option<PathBuf>,
    /// The command-line arguments it passes.
    pub arguments: String,
}

/// Every `.lnk` below `dirs` (in order; within a root, shallower first, then by path), with its
/// target read from the file.
pub fn collect_shortcuts(dirs: &[PathBuf], env: &dyn Fn(&str) -> Option<String>) -> Vec<Shortcut> {
    let mut out = Vec::new();
    for root in dirs {
        let mut found = Vec::new();
        walk(root, 0, &mut found);
        found.sort_by_cached_key(|(depth, path)| (*depth, path.to_string_lossy().to_lowercase()));
        for (_, path) in found {
            let link = std::fs::read(&path)
                .ok()
                .and_then(|bytes| parse_lnk(&bytes, env))
                .unwrap_or_default();
            let folder = path
                .parent()
                .and_then(|dir| dir.strip_prefix(root).ok())
                .map(|rel| {
                    rel.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join(" › ")
                })
                .unwrap_or_default();
            out.push(Shortcut {
                path,
                folder,
                target: link.target,
                arguments: link.arguments,
            });
        }
    }
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<(usize, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if depth < MAX_DEPTH {
                walk(&path, depth + 1, out);
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            out.push((depth, path));
        }
    }
}

/// What a `.lnk` file points at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkTarget {
    pub target: Option<PathBuf>,
    pub arguments: String,
}

const HAS_ID_LIST: u32 = 1 << 0;
const HAS_LINK_INFO: u32 = 1 << 1;
const HAS_NAME: u32 = 1 << 2;
const HAS_RELATIVE_PATH: u32 = 1 << 3;
const HAS_WORKING_DIR: u32 = 1 << 4;
const HAS_ARGUMENTS: u32 = 1 << 5;
const HAS_ICON_LOCATION: u32 = 1 << 6;
const IS_UNICODE: u32 = 1 << 7;
const HAS_EXP_STRING: u32 = 1 << 9;
const ENVIRONMENT_BLOCK: u32 = 0xA000_0001;
const LINK_CLSID: [u8; 16] = [
    0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];

/// Reads a Shell Link (`.lnk`, MS-SHLLINK): the target from `LinkInfo` (local base path plus
/// common suffix), else from the environment-variable block with `%VAR%` expanded by `env`; and
/// the arguments. `None` when the bytes aren't a shell link.
pub fn parse_lnk(bytes: &[u8], env: &dyn Fn(&str) -> Option<String>) -> Option<LinkTarget> {
    if u32_at(bytes, 0)? != 0x4C || bytes.get(4..20)? != LINK_CLSID {
        return None;
    }
    let flags = u32_at(bytes, 20)?;
    let mut pos = 0x4C;
    if flags & HAS_ID_LIST != 0 {
        pos += 2 + usize::from(u16_at(bytes, pos)?);
    }
    let mut target = None;
    if flags & HAS_LINK_INFO != 0 {
        let size = u32_at(bytes, pos)? as usize;
        target = bytes
            .get(pos..pos.checked_add(size)?)
            .and_then(link_info_path);
        pos += size;
    }
    let unicode = flags & IS_UNICODE != 0;
    let mut arguments = String::new();
    for (flag, keep) in [
        (HAS_NAME, false),
        (HAS_RELATIVE_PATH, false),
        (HAS_WORKING_DIR, false),
        (HAS_ARGUMENTS, true),
        (HAS_ICON_LOCATION, false),
    ] {
        if flags & flag == 0 {
            continue;
        }
        let chars = usize::from(u16_at(bytes, pos)?);
        let len = if unicode { chars * 2 } else { chars };
        let raw = bytes.get(pos + 2..pos + 2 + len)?;
        if keep {
            arguments = decode(raw, unicode).trim().to_owned();
        }
        pos += 2 + len;
    }
    if target.is_none() && flags & HAS_EXP_STRING != 0 {
        target = env_block_target(bytes, pos).map(|t| PathBuf::from(expand_env(&t, env)));
    }
    Some(LinkTarget {
        target: target.filter(|t| !t.as_os_str().is_empty()),
        arguments,
    })
}

/// `LocalBasePath` + `CommonPathSuffix` of a `LinkInfo` structure (Unicode forms when present).
fn link_info_path(info: &[u8]) -> Option<PathBuf> {
    let header = u32_at(info, 4)? as usize;
    let flags = u32_at(info, 8)?;
    if flags & 1 == 0 {
        return None; // no VolumeIDAndLocalBasePath: a network-only link
    }
    let (base, suffix) = if header >= 0x24 {
        (
            wide_cstr(info, u32_at(info, 28)? as usize),
            wide_cstr(info, u32_at(info, 32)? as usize),
        )
    } else {
        (
            ansi_cstr(info, u32_at(info, 16)? as usize),
            ansi_cstr(info, u32_at(info, 24)? as usize),
        )
    };
    let base = base?;
    let suffix = suffix.unwrap_or_default();
    let joined = match (base.ends_with('\\'), suffix.is_empty()) {
        (_, true) => base,
        (true, false) => format!("{base}{suffix}"),
        (false, false) => format!("{base}\\{suffix}"),
    };
    (!joined.is_empty()).then(|| PathBuf::from(joined))
}

/// The Unicode (else ANSI) target of the `EnvironmentVariableDataBlock` among the extra-data
/// blocks starting at `pos`.
fn env_block_target(bytes: &[u8], mut pos: usize) -> Option<String> {
    loop {
        let size = u32_at(bytes, pos)? as usize;
        if size < 8 {
            return None; // terminal block
        }
        if u32_at(bytes, pos + 4)? == ENVIRONMENT_BLOCK && size >= 8 + 260 + 520 {
            let block = bytes.get(pos..pos + size)?;
            return wide_cstr(&block[8 + 260..8 + 260 + 520], 0)
                .filter(|s| !s.is_empty())
                .or_else(|| ansi_cstr(&block[8..8 + 260], 0));
        }
        pos = pos.checked_add(size)?;
    }
}

/// Replaces `%NAME%` with `env(NAME)`, leaving unknown names as they are.
fn expand_env(raw: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => match env(&after[..end]) {
                Some(value) => {
                    out.push_str(&value);
                    rest = &after[end + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            },
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn decode(raw: &[u8], unicode: bool) -> String {
    if unicode {
        let units: Vec<u16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        // The system code page; Latin-1 is right for ASCII paths and harmless for matching.
        raw.iter().map(|&b| char::from(b)).collect()
    }
}

fn ansi_cstr(b: &[u8], at: usize) -> Option<String> {
    let tail = b.get(at..)?;
    let end = tail.iter().position(|&c| c == 0)?;
    Some(decode(&tail[..end], false))
}

fn wide_cstr(b: &[u8], at: usize) -> Option<String> {
    let tail = b.get(at..)?;
    let end = tail.as_chunks::<2>().0.iter().position(|c| *c == [0, 0])?;
    Some(decode(&tail[..end * 2], true))
}

/// Start Menu entries a launcher shouldn't list: uninstallers, help, documentation, readmes,
/// release notes, licences and website links.
pub fn skip_name(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return true;
    }
    let has = |w: &str| words.contains(&w);
    let has_pair = |a: &str, b: &str| words.windows(2).any(|p| p[0] == a && p[1] == b);
    words.iter().any(|w| {
        w.starts_with("uninstall")
            || w.starts_with("deinstall")
            || w.starts_with("manual")
            || matches!(
                *w,
                "uninst"
                    | "readme"
                    | "changelog"
                    | "website"
                    | "homepage"
                    | "eula"
                    | "license"
                    | "licence"
                    | "faq"
                    | "documentation"
            )
    }) || has("help")
        || has_pair("read", "me")
        || has_pair("release", "notes")
        || has_pair("web", "site")
        || has_pair("home", "page")
        || has_pair("user", "guide")
}

/// Shortcut targets a launcher shouldn't list: uninstallers, help and documents, web links.
pub fn skip_target(target: &Path) -> bool {
    let (stem, ext) = stem_and_extension(target);
    if matches!(
        ext.as_str(),
        "chm" | "hlp" | "txt" | "rtf" | "pdf" | "htm" | "html" | "url" | "md" | "log"
    ) {
        return true;
    }
    stem.starts_with("unins") || stem.starts_with("uninstall")
}

/// A Windows path's file stem and extension, lowercased. Splits on `\` and `/` whatever the
/// host, so it reads Windows paths the same in tests on macOS and Linux.
fn stem_and_extension(path: &Path) -> (String, String) {
    let raw = path.to_string_lossy();
    let name = raw
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_owned(), ext.to_owned()),
        _ => (name, String::new()),
    }
}

/// An AppsFolder parsing name that is a web link or a document rather than an app.
fn skip_parsing_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with("http:") || lower.starts_with("https:") || skip_target(Path::new(name))
}

/// A path's case-insensitive identity, for dedupe.
fn path_key(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let raw = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|r| format!(r"\\{r}"))
        .unwrap_or_else(|| raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_owned());
    raw.trim_end_matches('\\').to_lowercase()
}

/// The search items for `shortcuts` then `apps_folder` (`(name, parsing name)`), skipping
/// what [`skip_name`] / [`skip_target`] reject, `self_exe`, and duplicates: the first entry for
/// a target and arguments, or for a name (case-insensitive), wins, so a shortcut beats the same
/// app in AppsFolder.
pub fn build_items(
    shortcuts: &[Shortcut],
    apps_folder: &[(String, String)],
    self_exe: Option<&Path>,
) -> Vec<SearchItem> {
    let self_key = self_exe.map(path_key);
    let mut seen_targets: HashSet<(String, String)> = HashSet::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut items = Vec::new();

    for link in shortcuts {
        let Some(title) = link
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        if skip_name(title) || link.target.as_deref().is_some_and(skip_target) {
            continue;
        }
        let target_key = link.target.as_deref().map(path_key);
        if target_key.is_some() && target_key == self_key {
            continue;
        }
        if let Some(key) = &target_key
            && seen_targets.contains(&(key.clone(), link.arguments.to_lowercase()))
        {
            continue;
        }
        if !seen_names.insert(title.to_lowercase()) {
            continue;
        }
        if let Some(key) = target_key {
            seen_targets.insert((key, link.arguments.to_lowercase()));
        }
        let mut keywords = Vec::new();
        if let Some(stem) = link
            .target
            .as_deref()
            .map(|t| stem_and_extension(t).0)
            .filter(|s| !s.is_empty() && *s != title.to_lowercase())
        {
            keywords.push(stem);
        }
        items.push(SearchItem {
            id: ItemId(format!("app:{}", link.path.display())),
            kind: ItemKind::App,
            title: title.to_owned(),
            subtitle: link.folder.clone(),
            icon: IconRef::AppBundle(link.path.clone()),
            keywords,
            actions: vec![Action::OpenPath(link.path.clone())],
        });
    }

    for (name, parsing_name) in apps_folder {
        let (name, parsing_name) = (name.trim(), parsing_name.trim());
        if name.is_empty()
            || parsing_name.is_empty()
            || skip_name(name)
            || skip_parsing_name(parsing_name)
            || !seen_names.insert(name.to_lowercase())
        {
            continue;
        }
        let path = apps_folder_path(parsing_name);
        items.push(SearchItem {
            id: ItemId(format!("app:{}", path.display())),
            kind: ItemKind::App,
            title: name.to_owned(),
            subtitle: String::new(),
            icon: IconRef::AppBundle(path.clone()),
            keywords: Vec::new(),
            actions: vec![Action::OpenPath(path)],
        });
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn header(flags: u32) -> Vec<u8> {
        let mut b = vec![0u8; 0x4C];
        b[0..4].copy_from_slice(&0x4Cu32.to_le_bytes());
        b[4..20].copy_from_slice(&LINK_CLSID);
        b[20..24].copy_from_slice(&flags.to_le_bytes());
        b
    }

    /// A `LinkInfo` with an ANSI local base path and suffix.
    fn link_info(base: &str, suffix: &str) -> Vec<u8> {
        let header_size = 0x1Cu32;
        let base_off = header_size;
        let suffix_off = base_off + base.len() as u32 + 1;
        let size = suffix_off + suffix.len() as u32 + 1;
        let mut b = Vec::new();
        for v in [size, header_size, 1, 0, base_off, 0, suffix_off] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(base.as_bytes());
        b.push(0);
        b.extend_from_slice(suffix.as_bytes());
        b.push(0);
        b
    }

    fn counted(s: &str) -> Vec<u8> {
        let mut b = (s.encode_utf16().count() as u16).to_le_bytes().to_vec();
        b.extend(utf16(s));
        b
    }

    #[test]
    fn reads_the_target_and_arguments_of_a_shortcut() {
        let mut b =
            header(HAS_ID_LIST | HAS_LINK_INFO | HAS_WORKING_DIR | HAS_ARGUMENTS | IS_UNICODE);
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&[9, 9, 9]); // opaque ID list
        b.extend(link_info(
            r"C:\Program Files\",
            r"Mozilla Firefox\firefox.exe",
        ));
        b.extend(counted(r"C:\Program Files\Mozilla Firefox"));
        b.extend(counted(" -private-window "));
        b.extend_from_slice(&0u32.to_le_bytes());
        let link = parse_lnk(&b, &no_env).expect("a shell link");
        assert_eq!(
            link.target,
            Some(PathBuf::from(
                r"C:\Program Files\Mozilla Firefox\firefox.exe"
            ))
        );
        assert_eq!(link.arguments, "-private-window");
    }

    #[test]
    fn joins_base_and_suffix_with_one_backslash() {
        let mut b = header(HAS_LINK_INFO);
        b.extend(link_info(r"C:\Windows", r"notepad.exe"));
        assert_eq!(
            parse_lnk(&b, &no_env).and_then(|l| l.target),
            Some(PathBuf::from(r"C:\Windows\notepad.exe"))
        );
    }

    #[test]
    fn falls_back_to_the_environment_block() {
        let mut b = header(HAS_EXP_STRING | IS_UNICODE);
        let mut block = vec![0u8; 8 + 260 + 520];
        let size = block.len() as u32;
        block[0..4].copy_from_slice(&size.to_le_bytes());
        block[4..8].copy_from_slice(&ENVIRONMENT_BLOCK.to_le_bytes());
        let target = utf16(r"%windir%\system32\mspaint.exe");
        block[268..268 + target.len()].copy_from_slice(&target);
        b.extend(block);
        b.extend_from_slice(&0u32.to_le_bytes());
        let env = |k: &str| (k.eq_ignore_ascii_case("windir")).then(|| r"C:\Windows".to_owned());
        assert_eq!(
            parse_lnk(&b, &env).and_then(|l| l.target),
            Some(PathBuf::from(r"C:\Windows\system32\mspaint.exe"))
        );
    }

    #[test]
    fn rejects_non_links_and_truncated_files() {
        assert_eq!(parse_lnk(b"not a link", &no_env), None);
        let mut b = header(HAS_LINK_INFO);
        b.extend_from_slice(&200u32.to_le_bytes());
        assert_eq!(parse_lnk(&b, &no_env).and_then(|l| l.target), None);
        // An advertised shortcut: only an ID list, no file target.
        let mut b = header(HAS_ID_LIST);
        b.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(
            parse_lnk(&b, &no_env),
            Some(LinkTarget::default()),
            "a link without a target still parses"
        );
    }

    #[test]
    fn expands_known_variables_only() {
        let env = |k: &str| (k == "A").then(|| "x".to_owned());
        assert_eq!(expand_env("%A%\\%B%\\50%", &env), "x\\%B%\\50%");
    }

    #[test]
    fn skips_uninstallers_help_and_links_but_keeps_apps() {
        for name in [
            "Uninstall Visual Studio Code",
            "Foo Uninstaller",
            "Read Me",
            "README",
            "Python 3.12 Manuals",
            "Python 3.12 Documentation",
            "Release Notes",
            "Help",
            "GIMP Help",
            "Website",
            "Mozilla Web Site",
            "License",
            "  ",
        ] {
            assert!(skip_name(name), "{name} should be skipped");
        }
        for name in [
            "Visual Studio Code",
            "Notepad++",
            "Python 3.12 (64-bit)",
            "Helper Tool Pro", // "helper" is not "help"
            "Firefox Private Browsing",
            "Windows PowerShell",
        ] {
            assert!(!skip_name(name), "{name} should be kept");
        }
        assert!(skip_target(Path::new(r"C:\App\unins000.exe")));
        assert!(skip_target(Path::new(r"C:\App\docs\guide.chm")));
        assert!(skip_target(Path::new(r"C:\App\readme.txt")));
        assert!(!skip_target(Path::new(r"C:\App\app.exe")));
        assert!(skip_parsing_name("https://example.com/"));
        assert!(!skip_parsing_name(
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        ));
    }

    fn shortcut(path: &str, target: Option<&str>, args: &str) -> Shortcut {
        Shortcut {
            path: PathBuf::from(path),
            folder: String::new(),
            target: target.map(PathBuf::from),
            arguments: args.to_owned(),
        }
    }

    #[test]
    fn dedupes_by_target_and_name_and_prefers_shortcuts() {
        let shortcuts = [
            shortcut("All/Code.lnk", Some(r"C:\VS Code\Code.exe"), ""),
            shortcut(
                "User/Visual Studio Code.lnk",
                Some(r"c:\vs code\code.exe"),
                "",
            ),
            shortcut("User/Code.lnk", Some(r"C:\Other\code.exe"), ""),
            shortcut("All/Firefox.lnk", Some(r"C:\FF\firefox.exe"), ""),
            shortcut(
                "All/Firefox Private.lnk",
                Some(r"C:\FF\firefox.exe"),
                "-private-window",
            ),
            shortcut(
                "All/Uninstall Firefox.lnk",
                Some(r"C:\FF\uninstall\helper.exe"),
                "",
            ),
            shortcut("All/Launch.lnk", Some(r"C:\Launch\launch.exe"), ""),
        ];
        let apps = [
            (
                "Calculator".to_owned(),
                "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".to_owned(),
            ),
            ("firefox".to_owned(), "308046B0AF4A39CB".to_owned()),
            ("Mozilla".to_owned(), "https://mozilla.org".to_owned()),
        ];
        let items = build_items(&shortcuts, &apps, Some(Path::new(r"C:\LAUNCH\Launch.exe")));
        let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Code", "Firefox", "Firefox Private", "Calculator"]);
        assert_eq!(items[0].keywords, Vec::<String>::new(), "stem equals title");
        let calc = &items[3];
        assert_eq!(
            calc.actions,
            vec![Action::OpenPath(PathBuf::from(
                r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
            ))]
        );
        assert_eq!(calc.icon, IconRef::AppBundle(apps_folder_path(&apps[0].1)));
    }

    #[test]
    fn keywords_carry_the_program_name() {
        let items = build_items(
            &[shortcut("All/Word.lnk", Some(r"C:\Office\WINWORD.EXE"), "")],
            &[],
            None,
        );
        assert_eq!(items[0].keywords, ["winword"]);
    }

    #[test]
    fn apps_folder_ids_round_trip() {
        let path = apps_folder_path("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App");
        assert_eq!(
            apps_folder_id(&path),
            Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
        );
        assert_eq!(
            apps_folder_id(Path::new(r"SHELL:appsfolder\x")),
            Some("x"),
            "case-insensitive"
        );
        assert_eq!(apps_folder_id(Path::new(r"shell:AppsFolder\")), None);
        assert_eq!(apps_folder_id(Path::new(r"C:\Apps\x.lnk")), None);
    }

    #[test]
    fn walks_start_menu_folders_in_a_stable_order() {
        let root = std::env::temp_dir().join(format!(
            "launch-start-menu-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let sub = root.join("Accessories");
        std::fs::create_dir_all(&sub).expect("temp start menu");
        let mut lnk = header(HAS_LINK_INFO);
        lnk.extend(link_info(r"C:\Windows", "notepad.exe"));
        std::fs::write(sub.join("Notepad.lnk"), &lnk).expect("write shortcut");
        std::fs::write(root.join("Zed.LNK"), b"not a link").expect("write junk shortcut");
        std::fs::write(root.join("desktop.ini"), b"").expect("write desktop.ini");
        std::fs::write(root.join("Site.url"), b"").expect("write url");

        let found = collect_shortcuts(std::slice::from_ref(&root), &no_env);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].path, root.join("Zed.LNK"));
        assert_eq!(found[0].target, None);
        assert_eq!(found[1].folder, "Accessories");
        assert_eq!(
            found[1].target,
            Some(PathBuf::from(r"C:\Windows\notepad.exe"))
        );
    }
}
