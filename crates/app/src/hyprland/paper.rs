//! hyprpaper over its own socket (`<instance dir>/.hyprpaper.sock`, the requests
//! `hyprctl hyprpaper …` sends): setting the wallpaper. Images are listed from the user's
//! wallpaper folders with plain directory reads. Only when hyprpaper is running.

use std::path::{Path, PathBuf};

use super::{companion_socket, monitors, request};

const SOCKET: &str = ".hyprpaper.sock";

/// At most this many images are listed.
const MAX_IMAGES: usize = 1000;

pub fn available() -> bool {
    companion_socket(SOCKET).is_some()
}

/// The folders searched for wallpapers: the one chosen in Settings, then the usual places
/// (`~/Pictures/Wallpapers`, Omarchy's theme backgrounds, `~/.local/share/backgrounds`).
pub fn wallpaper_dirs(chosen: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = chosen.map(Path::to_path_buf).into_iter().collect();
    if let Some(home) = launch_core::xdg::home() {
        dirs.push(home.join("Pictures/Wallpapers"));
        dirs.push(home.join("Pictures/wallpapers"));
    }
    if let Some(config) = launch_core::xdg::config_home() {
        dirs.push(config.join("omarchy/current/theme/backgrounds"));
    }
    if let Some(data) = launch_core::xdg::data_home() {
        dirs.push(data.join("backgrounds"));
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(std::fs::canonicalize(d).unwrap_or_else(|_| d.clone())));
    dirs
}

fn is_image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "jxl" | "bmp"
        )
    })
}

/// The images in `dirs` (and one folder level below), sorted by name, deduplicated.
pub fn images(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in dirs {
        collect(dir, 0, &mut out, &mut seen);
    }
    out.sort_by_cached_key(|p| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    out
}

fn collect(
    dir: &Path,
    depth: u8,
    out: &mut Vec<PathBuf>,
    seen: &mut std::collections::HashSet<PathBuf>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_IMAGES {
            return;
        }
        let path = entry.path();
        let hidden = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'));
        if hidden {
            continue;
        }
        if path.is_dir() {
            if depth == 0 {
                collect(&path, 1, out, seen);
            }
        } else if is_image(&path) {
            let real = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.insert(real) {
                out.push(path);
            }
        }
    }
}

/// Path text for hyprpaper IPC. The wallpaper line is `wallpaper <monitor>,<path>`, so a
/// comma in the path would split the wrong way; spaces after the first comma are fine.
fn paper_path(path: &Path) -> Result<String, String> {
    let s = path.to_string_lossy();
    if s.contains(',') {
        return Err("Wallpaper path can't contain a comma.".to_owned());
    }
    Ok(s.into_owned())
}

/// The requests that show `path` on every monitor (an empty monitor name is hyprpaper's
/// fallback for all of them).
fn wallpaper_requests(path: &str, monitors: &[String]) -> Vec<String> {
    if monitors.is_empty() {
        vec![format!("wallpaper ,{path}")]
    } else {
        monitors
            .iter()
            .map(|m| format!("wallpaper {m},{path}"))
            .collect()
    }
}

/// Shows `path` on every monitor. Older hyprpaper wants the image preloaded first.
pub fn set_wallpaper(path: &Path) -> Result<(), String> {
    let socket = companion_socket(SOCKET).ok_or("hyprpaper isn't running")?;
    let path = paper_path(path)?;
    let _ = request(&socket, &format!("preload {path}"));
    let names: Vec<String> = monitors().into_iter().map(|m| m.name).collect();
    for req in wallpaper_requests(&path, &names) {
        let reply = request(&socket, &req).map_err(|e| e.to_string())?;
        let reply = reply.trim();
        if !reply.is_empty() && reply != "ok" {
            return Err(format!("hyprpaper: {reply}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch_core::test_support::TempDir;

    #[test]
    fn images_are_found_one_level_deep_and_sorted() {
        let tmp = TempDir::new("wallpapers");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("dark/deeper")).unwrap();
        for f in [
            "b.png",
            "A.JPG",
            "notes.txt",
            ".hidden.png",
            "dark/c.webp",
            "dark/deeper/d.png",
        ] {
            std::fs::write(root.join(f), b"x").unwrap();
        }
        let names: Vec<String> = images(&[root.to_path_buf()])
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["A.JPG", "b.png", "c.webp"]);
    }

    #[test]
    fn wallpaper_requests_cover_each_monitor() {
        let p = paper_path(Path::new("/w/sky.png")).unwrap();
        assert_eq!(wallpaper_requests(&p, &[]), ["wallpaper ,/w/sky.png"]);
        assert_eq!(
            wallpaper_requests(&p, &["eDP-1".into(), "DP-1".into()]),
            ["wallpaper eDP-1,/w/sky.png", "wallpaper DP-1,/w/sky.png"]
        );
        assert!(paper_path(Path::new("/w/a,b.png")).is_err());
        assert!(paper_path(Path::new("/w/My Wallpapers/a.png")).is_ok());
    }
}
