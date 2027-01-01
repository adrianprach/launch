//! Small previews of the wallpapers. A wallpaper is several megabytes, so each is decoded once
//! on a worker thread, shrunk and kept in `~/.cache/launch/wallpapers`. Workers live only while
//! there are previews to make.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use rune::Waker;

/// The preview's longest side, in pixels.
const MAX_PX: u32 = 480;
const WORKERS: usize = 3;
/// Previews scrolled past before their turn are dropped; they are asked for again when seen.
const MAX_QUEUED: usize = 48;

/// A preview as straight RGBA.
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub enum Preview {
    Ready(Thumb),
    Pending,
    /// Not an image Launch can read (JPEG XL, say, which the wallpaper daemon may still show).
    Failed,
}

#[derive(Default)]
struct State {
    /// Newest last, taken first: what the user is looking at now.
    queue: Vec<PathBuf>,
    working: HashSet<PathBuf>,
    done: HashMap<PathBuf, Option<Thumb>>,
    workers: usize,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The preview of `path`, handed over once; asks for it when it isn't there yet and calls
/// `waker` when it is.
pub fn take(path: &Path, waker: &Waker) -> Preview {
    let mut guard = state();
    let state = guard.get_or_insert_with(State::default);
    match state.done.remove(path) {
        Some(Some(thumb)) => return Preview::Ready(thumb),
        Some(None) => {
            state.done.insert(path.to_path_buf(), None);
            return Preview::Failed;
        }
        None => {}
    }
    if state.working.contains(path) || state.queue.iter().any(|p| p == path) {
        return Preview::Pending;
    }
    state.queue.push(path.to_path_buf());
    if state.queue.len() > MAX_QUEUED {
        state.queue.remove(0);
    }
    if state.workers < WORKERS {
        let waker = waker.clone();
        let spawned = std::thread::Builder::new()
            .name("launch-wallpapers".to_owned())
            .spawn(move || work(&waker));
        state.workers += usize::from(spawned.is_ok());
    }
    Preview::Pending
}

fn work(waker: &Waker) {
    loop {
        let path = {
            let mut guard = state();
            let state = guard.get_or_insert_with(State::default);
            let Some(path) = state.queue.pop() else {
                state.workers -= 1;
                return;
            };
            state.working.insert(path.clone());
            path
        };
        let thumb = load(&path, launch_core::xdg::cache_home().as_deref());
        {
            let mut guard = state();
            let state = guard.get_or_insert_with(State::default);
            state.working.remove(&path);
            state.done.insert(path, thumb);
        }
        waker();
    }
}

fn load(path: &Path, cache_home: Option<&Path>) -> Option<Thumb> {
    let cached = cache_home.and_then(|dir| cache_file(path, dir));
    if let Some(img) = cached.as_deref().and_then(decode) {
        return Some(thumb(&img));
    }
    let img = decode(path)?;
    let img = if img.width().max(img.height()) > MAX_PX {
        img.thumbnail(MAX_PX, MAX_PX)
    } else {
        img
    };
    if let Some(file) = cached {
        let _ = store(&img, &file);
    }
    Some(thumb(&img))
}

fn thumb(img: &image::DynamicImage) -> Thumb {
    let rgba = img.to_rgba8();
    Thumb {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    }
}

fn decode(path: &Path) -> Option<image::DynamicImage> {
    image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()
}

/// Named after the image's path, size and date, so an edited one gets a new preview.
fn cache_file(path: &Path, cache_home: &Path) -> Option<PathBuf> {
    let meta = std::fs::metadata(path).ok()?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok()?, MAX_PX).hash(&mut hash);
    Some(
        cache_home
            .join("launch/wallpapers")
            .join(format!("{:016x}.jpg", hash.finish())),
    )
}

fn store(img: &image::DynamicImage, file: &Path) -> Option<()> {
    std::fs::create_dir_all(file.parent()?).ok()?;
    let partial = file.with_extension("partial");
    img.to_rgb8()
        .save_with_format(&partial, image::ImageFormat::Jpeg)
        .ok()?;
    std::fs::rename(partial, file).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch_core::test_support::TempDir;

    #[test]
    fn previews_are_shrunk_and_cached() {
        let tmp = TempDir::new("wallpaper-thumbs");
        let wide = tmp.path().join("wide.png");
        image::RgbImage::from_pixel(960, 400, image::Rgb([10, 20, 30]))
            .save(&wide)
            .unwrap();
        let first = load(&wide, Some(tmp.path())).unwrap();
        assert_eq!((first.width, first.height), (480, 200));
        assert!(cache_file(&wide, tmp.path()).unwrap().is_file());
        let again = load(&wide, Some(tmp.path())).unwrap();
        assert_eq!((again.width, again.height), (480, 200));

        let broken = tmp.path().join("broken.png");
        std::fs::write(&broken, b"x").unwrap();
        assert!(load(&broken, Some(tmp.path())).is_none());
    }
}
