//! hyprpaper over its own socket (`<instance dir>/.hyprpaper.sock`, the requests
//! `hyprctl hyprpaper …` sends): setting the wallpaper. Images are listed from the user's
//! wallpaper folders with plain directory reads. When the awww (or swww) daemon is running
//! instead, Hyprland runs its client on the picked image.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use launch_search::desktop_entries::shell_quote;

use super::{Monitor, companion_socket, monitors, request};

const SOCKET: &str = ".hyprpaper.sock";

/// At most this many images are listed.
const MAX_IMAGES: usize = 1000;

/// Whether something is running that Launch can set wallpapers with.
pub fn available() -> bool {
    companion_socket(SOCKET).is_some() || animated_client().is_some()
}

/// The client of the running awww or swww daemon, found by the daemon's socket
/// (`$XDG_RUNTIME_DIR/wayland-1-awww-daemon.sock`).
fn animated_client() -> Option<&'static str> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let display = std::env::var("WAYLAND_DISPLAY").ok()?;
    let display = Path::new(&display).file_name()?.to_str()?.to_owned();
    ["awww", "swww"].into_iter().find(|name| {
        client_sockets(name, &display)
            .iter()
            .any(|socket| runtime.join(socket).exists())
    })
}

/// The names a daemon's socket has had: with a namespace since 0.10, `swww.socket` before.
fn client_sockets(name: &str, display: &str) -> [String; 3] {
    [
        format!("{display}-{name}-daemon.sock"),
        format!("{display}-{name}-daemon..sock"),
        format!("{name}-{display}.sock"),
    ]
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
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "jxl" | "bmp"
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

/// Whether an image of this size suits the monitor: both wide or both tall.
fn fits(image: (u32, u32), monitor: &Monitor) -> bool {
    let wide = f64::from(image.0) >= f64::from(image.1);
    wide == (monitor.width >= monitor.height)
}

/// The monitors `image` suits, or all of them when it suits none (or can't be read).
fn fitting(image: Option<(u32, u32)>, monitors: &[Monitor]) -> Vec<String> {
    let names = |list: Vec<&Monitor>| list.into_iter().map(|m| m.name.clone()).collect();
    let suited: Vec<&Monitor> = monitors
        .iter()
        .filter(|m| image.is_some_and(|size| fits(size, m)))
        .collect();
    if suited.is_empty() {
        names(monitors.iter().collect())
    } else {
        names(suited)
    }
}

/// The image's size, from its header.
fn image_size(path: &Path) -> Option<(u32, u32)> {
    image::image_dimensions(path).ok()
}

/// The image shown last on each monitor, as far as Launch set it.
static SHOWN: Mutex<BTreeMap<String, PathBuf>> = Mutex::new(BTreeMap::new());
/// The folder chosen in Settings, for [`next_wallpaper`].
static CHOSEN_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn set_chosen_dir(dir: Option<&Path>) {
    *CHOSEN_DIR.lock().unwrap_or_else(|e| e.into_inner()) = dir.map(Path::to_path_buf);
}

/// Shows `path` on the monitors named in `on`, or on those it suits (a tall image on a rotated
/// monitor, a wide one on the others). Returns the monitors it went to.
pub fn set_wallpaper(path: &Path, on: Option<&[String]>) -> Result<Vec<String>, String> {
    let on = on.map_or_else(
        || fitting(image_size(path), &monitors()),
        <[String]>::to_vec,
    );
    show(path, &on)?;
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    for name in &on {
        shown.insert(name.clone(), path.to_path_buf());
    }
    Ok(on)
}

/// Moves every monitor on to the next image that suits it.
pub fn next_wallpaper() -> Result<(), String> {
    let chosen = CHOSEN_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let images = images(&wallpaper_dirs(chosen.as_deref()));
    if images.is_empty() {
        return Err("No images in ~/Pictures/Wallpapers or the folder chosen in Settings".into());
    }
    let monitors = monitors();
    let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut sizes: HashMap<usize, Option<(u32, u32)>> = HashMap::new();
    for (name, image) in next_images(
        &images,
        &monitors,
        &shown,
        random_index(images.len()),
        |i| *sizes.entry(i).or_insert_with(|| image_size(&images[i])),
    ) {
        set_wallpaper(&images[image], Some(&[name]))?;
    }
    Ok(())
}

/// Each monitor's next image: the first after its current one that suits it and isn't already
/// taken by another monitor. A monitor Launch hasn't set yet starts at `start`.
fn next_images(
    images: &[PathBuf],
    monitors: &[Monitor],
    shown: &BTreeMap<String, PathBuf>,
    start: usize,
    mut size: impl FnMut(usize) -> Option<(u32, u32)>,
) -> Vec<(String, usize)> {
    let n = images.len();
    let mut out: Vec<(String, usize)> = Vec::new();
    for m in monitors {
        let from = shown
            .get(&m.name)
            .and_then(|now| images.iter().position(|p| p == now))
            .map_or(start, |i| i + 1);
        let order = (0..n).map(|step| (from + step) % n);
        let taken = |i: &usize| out.iter().any(|(_, t)| t == i);
        let pick = order
            .clone()
            .filter(|i| !taken(i))
            .find(|&i| size(i).is_some_and(|s| fits(s, m)))
            .or_else(|| order.clone().find(|i| !taken(i)))
            .or_else(|| order.clone().next());
        if let Some(pick) = pick {
            out.push((m.name.clone(), pick));
        }
    }
    out
}

/// Some index below `len`, different from run to run.
fn random_index(len: usize) -> usize {
    use std::hash::{BuildHasher, Hasher};
    let random = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    (random % len.max(1) as u64) as usize
}

/// The command that has awww (or swww) show `path`. It fades in with a random transition at
/// 60 fps, unless the user's own `AWWW_TRANSITION…` variables say otherwise.
fn animated_command(client: &str, path: &Path, on: &[String]) -> String {
    let var = client.to_uppercase();
    let outputs = if on.is_empty() {
        String::new()
    } else {
        format!(" -o {}", shell_quote(&on.join(",")))
    };
    format!(
        "{var}_TRANSITION=\"${{{var}_TRANSITION:-random}}\" \
         {var}_TRANSITION_FPS=\"${{{var}_TRANSITION_FPS:-60}}\" \
         {client} img{outputs} -- {}",
        shell_quote(&path.to_string_lossy())
    )
}

/// The requests that show `path` on each monitor (an empty monitor name is hyprpaper's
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

/// Shows `path` on the monitors `on`. Older hyprpaper wants the image preloaded first.
fn show(path: &Path, on: &[String]) -> Result<(), String> {
    let Some(socket) = companion_socket(SOCKET) else {
        let client = animated_client().ok_or("Neither hyprpaper nor awww is running")?;
        return super::run(&animated_command(client, path, on));
    };
    let path = paper_path(path)?;
    let _ = request(&socket, &format!("preload {path}"));
    for req in wallpaper_requests(&path, on) {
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
    fn awww_sockets_follow_the_display() {
        assert!(
            client_sockets("awww", "wayland-1").contains(&"wayland-1-awww-daemon.sock".to_owned())
        );
    }

    fn monitor(name: &str, width: f32, height: f32) -> Monitor {
        Monitor {
            id: 0,
            name: name.to_owned(),
            origin: (0.0, 0.0),
            x: 0.0,
            y: 0.0,
            width,
            height,
            focused: false,
        }
    }

    #[test]
    fn images_go_to_the_monitors_they_suit() {
        let monitors = [
            monitor("DP-1", 3440.0, 1440.0),
            monitor("DP-2", 1080.0, 1920.0),
        ];
        assert_eq!(fitting(Some((3840, 2160)), &monitors), ["DP-1"]);
        assert_eq!(fitting(Some((1000, 2000)), &monitors), ["DP-2"]);
        assert_eq!(fitting(None, &monitors), ["DP-1", "DP-2"]);
        assert_eq!(fitting(Some((1000, 2000)), &monitors[..1]), ["DP-1"]);
    }

    #[test]
    fn cycling_moves_each_monitor_to_its_next_fitting_image() {
        let images: Vec<PathBuf> = ["a", "b", "c", "d"].iter().map(PathBuf::from).collect();
        // b is tall, the rest wide.
        let size = |i: usize| Some(if i == 1 { (10, 20) } else { (20, 10) });
        let monitors = [
            monitor("L", 20.0, 10.0),
            monitor("P", 10.0, 20.0),
            monitor("R", 20.0, 10.0),
        ];
        let shown = BTreeMap::from([("L".to_owned(), PathBuf::from("a"))]);
        let next = next_images(&images, &monitors, &shown, 2, size);
        let next: Vec<(&str, usize)> = next.iter().map(|(m, i)| (m.as_str(), *i)).collect();
        assert_eq!(next, [("L", 2), ("P", 1), ("R", 3)]);
        // One image for every monitor still works.
        assert_eq!(
            next_images(&images[..1], &monitors, &shown, 0, size).len(),
            3
        );
    }

    #[test]
    fn awww_commands_name_the_outputs_and_quote_the_path() {
        assert_eq!(
            animated_command(
                "awww",
                Path::new("/w/my sky.png"),
                &["DP-1".into(), "DP-2".into()]
            ),
            "AWWW_TRANSITION=\"${AWWW_TRANSITION:-random}\" \
             AWWW_TRANSITION_FPS=\"${AWWW_TRANSITION_FPS:-60}\" \
             awww img -o DP-1,DP-2 -- '/w/my sky.png'"
        );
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
