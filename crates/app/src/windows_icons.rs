//! Windows app icons from the shell (`IShellItemImageFactory`, in launch-macos-ffi), so `.lnk`
//! shortcuts show their target's icon and Store apps (`shell:AppsFolder\<AUMID>`) show theirs.
//! Rune's own Windows `app_icon` reads only `.exe`/`.ico` files.
//!
//! Icons load on the shell's icon worker; [`icon`] returns `None` until one is ready and wakes
//! the app when it is, so the list never waits on the shell. Pixels are kept per path for the
//! session (a few KB each), and the view turns them into a cached [`rune::Image`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use rune::Waker;

/// Icon side in pixels: the rows draw icons at 22 pt, so this covers up to 2× scale.
const ICON_PX: u32 = 48;

/// Straight-alpha RGBA pixels of one icon.
pub(crate) type IconPixels = (u32, u32, Arc<[u8]>);

enum Slot {
    Pending,
    Ready(Option<IconPixels>),
}

static ICONS: Mutex<Option<HashMap<PathBuf, Slot>>> = Mutex::new(None);
static WAKER: OnceLock<Waker> = OnceLock::new();

/// The waker to call when an icon finishes loading (the launcher's, from `AppSpec::setup`).
pub(crate) fn set_waker(waker: Waker) {
    let _ = WAKER.set(waker);
}

/// The pixels of `path`'s shell icon: `None` while it loads (the first call starts it) and when
/// there is none.
pub(crate) fn icon(path: &Path) -> Option<IconPixels> {
    let mut guard = ICONS.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    match map.get(path) {
        Some(Slot::Ready(pixels)) => return pixels.clone(),
        Some(Slot::Pending) => return None,
        None => {}
    }
    let key = path.to_path_buf();
    let queued = launch_macos_ffi::request_shell_icon(path, ICON_PX, {
        let key = key.clone();
        move |shell_icon| {
            let pixels = shell_icon.map(|i| (i.width, i.height, Arc::<[u8]>::from(i.rgba)));
            ICONS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert_with(HashMap::new)
                .insert(key, Slot::Ready(pixels));
            if let Some(wake) = WAKER.get() {
                wake();
            }
        }
    });
    map.insert(
        key,
        if queued {
            Slot::Pending
        } else {
            Slot::Ready(None)
        },
    );
    None
}
