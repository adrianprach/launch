pub mod filter;
pub mod macos;
pub mod store;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
pub use wayland::{
    Saved, history_supported, read_selected_text, read_text, save, set_source_app, write,
};
#[cfg(any(target_os = "windows", test))]
mod windows;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use filter::{has_concealed_marker, is_blacklisted, normalize_capture};
pub use macos::{
    ClipboardWatcher, current_change_count, post_cmd_v_delayed, write_files_to_pasteboard,
    write_gif_to_pasteboard, write_png_to_pasteboard, write_text_to_pasteboard,
};
#[cfg(target_os = "windows")]
pub use macos::{PasteFallback, paste_blocked_to, paste_into_window};
pub use store::ClipboardStore;

pub const MAX_TEXT_LENGTH: usize = 100_000;
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const DEFAULT_MAX_ITEMS: usize = 500;
pub const DEFAULT_RETENTION_DAYS: u32 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardKind {
    Text,
    Link,
    Image,
    File,
}

impl ClipboardKind {
    pub const fn tag(self) -> &'static str {
        match self {
            ClipboardKind::Text => "TEXT",
            ClipboardKind::Link => "LINK",
            ClipboardKind::Image => "IMAGE",
            ClipboardKind::File => "FILE",
        }
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            ClipboardKind::Text => "TXT",
            ClipboardKind::Link => "URL",
            ClipboardKind::Image => "IMG",
            ClipboardKind::File => "FILE",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClipboardFilter {
    #[default]
    All,
    Pinned,
    Text,
    Link,
    Image,
    File,
}

impl ClipboardFilter {
    pub const ALL: [ClipboardFilter; 6] = [
        ClipboardFilter::All,
        ClipboardFilter::Pinned,
        ClipboardFilter::Text,
        ClipboardFilter::Link,
        ClipboardFilter::Image,
        ClipboardFilter::File,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            ClipboardFilter::All => "ALL",
            ClipboardFilter::Pinned => "PIN",
            ClipboardFilter::Text => "TXT",
            ClipboardFilter::Link => "URL",
            ClipboardFilter::Image => "IMG",
            ClipboardFilter::File => "FILE",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            ClipboardFilter::All => ClipboardFilter::Pinned,
            ClipboardFilter::Pinned => ClipboardFilter::Text,
            ClipboardFilter::Text => ClipboardFilter::Link,
            ClipboardFilter::Link => ClipboardFilter::Image,
            ClipboardFilter::Image => ClipboardFilter::File,
            ClipboardFilter::File => ClipboardFilter::All,
        }
    }

    pub fn matches(self, item: &ClipboardItem) -> bool {
        match self {
            ClipboardFilter::All => true,
            ClipboardFilter::Pinned => item.pinned,
            ClipboardFilter::Text => item.kind == ClipboardKind::Text,
            ClipboardFilter::Link => item.kind == ClipboardKind::Link,
            ClipboardFilter::Image => item.kind == ClipboardKind::Image,
            ClipboardFilter::File => item.kind == ClipboardKind::File,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Gif,
    Jpeg,
    Webp,
    Tiff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedImage {
    pub bytes: Vec<u8>,
    pub format: ImageFormat,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardCapture {
    pub pasteboard_types: Vec<String>,
    pub text: Option<String>,
    pub files: Vec<PathBuf>,
    pub image: Option<CapturedImage>,
    pub source_bundle_id: Option<String>,
    pub source_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardConfig {
    pub enabled: bool,
    pub max_items: usize,
    pub retention_days: u32,
    pub skip_concealed: bool,
    pub app_blacklist: Vec<String>,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_items: DEFAULT_MAX_ITEMS,
            retention_days: DEFAULT_RETENTION_DAYS,
            skip_concealed: true,
            app_blacklist: vec![
                "com.1password.1password".to_owned(),
                "com.agilebits.onepassword7".to_owned(),
                "com.bitwarden.desktop".to_owned(),
                "org.keepassxc.keepassxc".to_owned(),
                "com.apple.keychainaccess".to_owned(),
                "com.apple.Passwords".to_owned(),
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardItem {
    pub id: String,
    pub kind: ClipboardKind,
    pub content: String,
    pub preview: String,
    pub fingerprint: String,
    pub pinned: bool,
    pub pinned_order: u64,
    pub source_bundle_id: Option<String>,
    pub source_name: Option<String>,
    pub image_rel_path: Option<String>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub byte_size: usize,
    pub created_at_secs: i64,
    pub updated_at_secs: i64,
}

impl ClipboardItem {
    pub fn file_paths(&self) -> Vec<PathBuf> {
        if self.kind != ClipboardKind::File {
            return Vec::new();
        }
        self.content
            .lines()
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect()
    }
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub fn format_relative_age(now_secs: i64, then_secs: i64) -> String {
    let delta = now_secs.saturating_sub(then_secs);
    if delta < 45 {
        "just now".to_owned()
    } else if delta < 3_600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86_400 {
        format!("{}h ago", delta / 3_600)
    } else {
        format!("{}d ago", delta / 86_400)
    }
}

pub fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Deterministic fixture set for headless scenes and UI tests.
/// When `image_dir` is provided, writes a small generated PNG blueprint diagram there.
pub fn sample_items(image_dir: Option<&Path>) -> Vec<ClipboardItem> {
    let base = 1_795_820_400_i64;
    let rust_snippet =
        "pub fn clipboard_guard() -> ClipboardOpGuard {\n    ClipboardOpGuard::acquire()\n}";
    let json_sample = "{\n  \"schema_version\": 1,\n  \"theme\": \"blueprint\",\n  \"clipboard_enabled\": true\n}";

    let mut image_rel_path = None;
    let mut image_bytes = 2_480_usize;
    if let Some(dir) = image_dir
        && std::fs::create_dir_all(dir).is_ok()
    {
        let img_path = dir.join("sample-blueprint.png");
        if let Some(len) = write_sample_blueprint_png(&img_path) {
            image_rel_path = Some("sample-blueprint.png".to_owned());
            image_bytes = len;
        }
    }

    vec![
        ClipboardItem {
            id: "clip-001".to_owned(),
            kind: ClipboardKind::Text,
            content: rust_snippet.to_owned(),
            preview: "pub fn clipboard_guard() -> ClipboardOpGuard { ... }".to_owned(),
            fingerprint: blake3::hash(rust_snippet.as_bytes()).to_hex().to_string(),
            pinned: true,
            pinned_order: 2,
            source_bundle_id: Some("com.apple.Terminal".to_owned()),
            source_name: Some("Terminal".to_owned()),
            image_rel_path: None,
            image_width: None,
            image_height: None,
            byte_size: rust_snippet.len(),
            created_at_secs: base - 120,
            updated_at_secs: base - 30,
        },
        ClipboardItem {
            id: "clip-002".to_owned(),
            kind: ClipboardKind::Link,
            content: "https://doc.rust-lang.org/std/sync/struct.Condvar.html".to_owned(),
            preview: "https://doc.rust-lang.org/std/sync/struct.Condvar.html".to_owned(),
            fingerprint: blake3::hash(b"https://doc.rust-lang.org/std/sync/struct.Condvar.html")
                .to_hex()
                .to_string(),
            pinned: false,
            pinned_order: 0,
            source_bundle_id: Some("com.apple.Safari".to_owned()),
            source_name: Some("Safari".to_owned()),
            image_rel_path: None,
            image_width: None,
            image_height: None,
            byte_size: 54,
            created_at_secs: base - 600,
            updated_at_secs: base - 240,
        },
        ClipboardItem {
            id: "clip-003".to_owned(),
            kind: ClipboardKind::Image,
            content: "PNG · 240×140 blueprint schematic".to_owned(),
            preview: "PNG · 240×140 blueprint schematic".to_owned(),
            fingerprint: blake3::hash(b"sample-blueprint-png").to_hex().to_string(),
            pinned: false,
            pinned_order: 0,
            source_bundle_id: Some("com.apple.Preview".to_owned()),
            source_name: Some("Preview".to_owned()),
            image_rel_path,
            image_width: Some(240),
            image_height: Some(140),
            byte_size: image_bytes,
            created_at_secs: base - 1_200,
            updated_at_secs: base - 540,
        },
        ClipboardItem {
            id: "clip-004".to_owned(),
            kind: ClipboardKind::File,
            content: "/Applications/Safari.app\n/Applications/Utilities/Terminal.app".to_owned(),
            preview: "Safari.app (+1 more)".to_owned(),
            fingerprint: blake3::hash(
                b"/Applications/Safari.app\n/Applications/Utilities/Terminal.app",
            )
            .to_hex()
            .to_string(),
            pinned: false,
            pinned_order: 0,
            source_bundle_id: Some("com.apple.finder".to_owned()),
            source_name: Some("Finder".to_owned()),
            image_rel_path: None,
            image_width: None,
            image_height: None,
            byte_size: 61,
            created_at_secs: base - 3_600,
            updated_at_secs: base - 1_800,
        },
        ClipboardItem {
            id: "clip-005".to_owned(),
            kind: ClipboardKind::Text,
            content: json_sample.to_owned(),
            preview: r#"{ "schema_version": 1, "theme": "blueprint", "clipboard_enabled": true }"#
                .to_owned(),
            fingerprint: blake3::hash(json_sample.as_bytes()).to_hex().to_string(),
            pinned: false,
            pinned_order: 0,
            source_bundle_id: Some("com.apple.TextEdit".to_owned()),
            source_name: Some("TextEdit".to_owned()),
            image_rel_path: None,
            image_width: None,
            image_height: None,
            byte_size: json_sample.len(),
            created_at_secs: base - 7_200,
            updated_at_secs: base - 4_200,
        },
    ]
}

fn write_sample_blueprint_png(path: &Path) -> Option<usize> {
    let w = 240_u32;
    let h = 140_u32;
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let outer_border = x < 2 || y < 2 || x >= w - 2 || y >= h - 2;
        let inner_box = (x == 36 || x == w - 37) && (24..h - 24).contains(&y)
            || (y == 24 || y == h - 25) && (36..w - 36).contains(&x);
        let center_cross =
            (x == w / 2 && (50..h - 50).contains(&y)) || (y == h / 2 && (96..w - 96).contains(&x));
        let major_grid = x % 48 == 0 || y % 48 == 0;
        let minor_grid = x % 16 == 0 || y % 16 == 0;
        if outer_border || inner_box || center_cross {
            image::Rgba([56, 189, 248, 255])
        } else if major_grid {
            image::Rgba([38, 92, 138, 255])
        } else if minor_grid {
            image::Rgba([22, 54, 86, 255])
        } else {
            image::Rgba([11, 29, 52, 255])
        }
    });
    img.save_with_format(path, image::ImageFormat::Png).ok()?;
    std::fs::metadata(path)
        .ok()
        .map(|m| usize::try_from(m.len()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    use launch_core::ClipboardOpGuard;
    use nucleo_matcher::{Config, Matcher};

    use super::*;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    /// `ClipboardOpGuard` is process-wide, so the test that holds one runs
    /// alone (write lock) while every other test shares the read lock.
    static GUARD_LOCK: std::sync::RwLock<()> = std::sync::RwLock::new(());

    fn shared() -> std::sync::RwLockReadGuard<'static, ()> {
        GUARD_LOCK.read().unwrap_or_else(|e| e.into_inner())
    }

    fn temp_dir(label: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "launch-clipboard-{label}-{}-{n}",
            std::process::id()
        ))
    }

    fn tiny_image_bytes(format: image::ImageFormat) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(4, 4, |x, y| {
            image::Rgba([(x * 60) as u8, (y * 60) as u8, 220, 255])
        });
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), format).unwrap();
        out
    }

    #[test]
    fn skips_concealed_transient_blacklisted_and_guarded_captures() {
        let _serial = GUARD_LOCK.write().unwrap_or_else(|e| e.into_inner());
        let cfg = ClipboardConfig::default();
        let mut store = ClipboardStore::in_memory(Vec::new(), None, cfg);

        for concealed in [
            "org.nspasteboard.ConcealedType",
            "org.nspasteboard.TransientType",
            "org.nspasteboard.AutoGeneratedType",
        ] {
            let cap = ClipboardCapture {
                pasteboard_types: vec![concealed.to_owned(), "public.utf8-plain-text".to_owned()],
                text: Some("super-secret-password".to_owned()),
                ..Default::default()
            };
            assert!(store.ingest(cap, 1_000).is_none());
        }

        let blacklisted = ClipboardCapture {
            pasteboard_types: vec!["public.utf8-plain-text".to_owned()],
            text: Some("vault-secret".to_owned()),
            source_bundle_id: Some("COM.1PASSWORD.1PASSWORD".to_owned()),
            source_name: Some("1Password".to_owned()),
            ..Default::default()
        };
        assert!(store.ingest(blacklisted, 1_001).is_none());

        {
            let _guard = ClipboardOpGuard::acquire();
            let guarded = ClipboardCapture {
                pasteboard_types: vec!["public.utf8-plain-text".to_owned()],
                text: Some("expanded-snippet-swap".to_owned()),
                ..Default::default()
            };
            assert!(store.ingest(guarded, 1_002).is_none());
        }
        assert!(store.items().is_empty());

        let allowed = ClipboardCapture {
            pasteboard_types: vec!["public.utf8-plain-text".to_owned()],
            text: Some("hello launch".to_owned()),
            source_bundle_id: Some("com.apple.Terminal".to_owned()),
            source_name: Some("Terminal".to_owned()),
            ..Default::default()
        };
        assert!(store.ingest(allowed, 1_003).is_some());
        assert_eq!(store.items().len(), 1);
    }

    #[test]
    fn finder_file_copy_produces_one_entry_and_ignores_icon_and_filename_text() {
        let _serial = shared();
        let cfg = ClipboardConfig::default();
        let mut store = ClipboardStore::in_memory(Vec::new(), None, cfg);
        let cap = ClipboardCapture {
            pasteboard_types: vec![
                "public.file-url".to_owned(),
                "public.tiff".to_owned(),
                "public.utf8-plain-text".to_owned(),
            ],
            text: Some("report.pdf".to_owned()),
            files: vec![
                PathBuf::from("/tmp/report.pdf"),
                PathBuf::from("/tmp/report.pdf"),
            ],
            image: Some(CapturedImage {
                bytes: tiny_image_bytes(image::ImageFormat::Png),
                format: ImageFormat::Png,
            }),
            source_bundle_id: Some("com.apple.finder".to_owned()),
            source_name: Some("Finder".to_owned()),
        };

        assert!(store.ingest(cap, 2_000).is_some());
        assert_eq!(store.items().len(), 1);
        let item = &store.items()[0];
        assert_eq!(item.kind, ClipboardKind::File);
        assert_eq!(item.content, "/tmp/report.pdf");
        assert_eq!(item.preview, "report.pdf");
        assert!(item.image_rel_path.is_none());
    }

    #[test]
    fn dedupe_bumps_recency_and_preserves_pin_and_persists_corrupt_recovery() {
        let _serial = shared();
        let dir = temp_dir("persist");
        let mut store = ClipboardStore::open(dir.clone(), ClipboardConfig::default());

        let id1 = store
            .ingest(
                ClipboardCapture {
                    pasteboard_types: vec!["public.utf8-plain-text".to_owned()],
                    text: Some("https://launch.example/docs".to_owned()),
                    source_name: Some("Safari".to_owned()),
                    ..Default::default()
                },
                100,
            )
            .unwrap();
        assert_eq!(store.items()[0].kind, ClipboardKind::Link);
        assert_eq!(store.toggle_pin(&id1, 105), Some(true));

        let id2 = store
            .ingest(
                ClipboardCapture {
                    pasteboard_types: vec!["public.utf8-plain-text".to_owned()],
                    text: Some("https://launch.example/docs".to_owned()),
                    source_name: Some("Terminal".to_owned()),
                    ..Default::default()
                },
                200,
            )
            .unwrap();
        assert_eq!(id1, id2);
        assert_eq!(store.items().len(), 1);
        assert!(store.items()[0].pinned);
        assert_eq!(store.items()[0].updated_at_secs, 200);

        drop(store);
        let reopened = ClipboardStore::open(dir.clone(), ClipboardConfig::default());
        assert_eq!(reopened.items().len(), 1);
        assert!(reopened.items()[0].pinned);
        drop(reopened);

        // Corrupt JSON recovery creates backup file and loads empty cleanly.
        std::fs::write(dir.join("clipboard.json"), "{broken json!!!").unwrap();
        let recovered = ClipboardStore::open(dir.clone(), ClipboardConfig::default());
        assert!(recovered.items().is_empty());
        let has_corrupt_backup = std::fs::read_dir(&dir).unwrap().flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("clipboard.json.corrupt.")
        });
        assert!(has_corrupt_backup);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn retention_pruning_deletes_orphan_image_blobs_and_preserves_pinned() {
        let _serial = shared();
        let dir = temp_dir("images");
        let mut cfg = ClipboardConfig {
            enabled: true,
            max_items: 2,
            retention_days: 7,
            skip_concealed: true,
            app_blacklist: Vec::new(),
        };
        let mut store = ClipboardStore::open(dir.clone(), cfg.clone());

        let pinned_id = store
            .ingest(
                ClipboardCapture {
                    pasteboard_types: vec!["com.compuserve.gif".to_owned()],
                    image: Some(CapturedImage {
                        bytes: tiny_image_bytes(image::ImageFormat::Gif),
                        format: ImageFormat::Gif,
                    }),
                    ..Default::default()
                },
                1_000,
            )
            .unwrap();
        store.toggle_pin(&pinned_id, 1_000);

        let tiff_id = store
            .ingest(
                ClipboardCapture {
                    pasteboard_types: vec!["public.tiff".to_owned()],
                    image: Some(CapturedImage {
                        bytes: tiny_image_bytes(image::ImageFormat::Tiff),
                        format: ImageFormat::Tiff,
                    }),
                    ..Default::default()
                },
                2_000,
            )
            .unwrap();
        let tiff_item = store.items().iter().find(|i| i.id == tiff_id).unwrap();
        let tiff_blob = store.resolve_image_path(tiff_item).unwrap();
        assert!(tiff_blob.exists());
        assert!(tiff_blob.extension().is_some_and(|e| e == "png"));

        let pinned_item = store.items().iter().find(|i| i.id == pinned_id).unwrap();
        let gif_blob = store.resolve_image_path(pinned_item).unwrap();
        assert!(gif_blob.exists());
        assert!(gif_blob.extension().is_some_and(|e| e == "gif"));

        // Orphan image leftover on disk should be deleted by prune.
        let orphan_blob = dir.join("clipboard-images").join("orphan-999.png");
        std::fs::write(&orphan_blob, b"stale").unwrap();

        // Exceed retention age & max cap; pinned GIF survives while old TIFF is evicted.
        cfg.retention_days = 1;
        store.update_config(cfg, 2_000 + 2 * 86_400);
        assert_eq!(store.items().len(), 1);
        assert_eq!(store.items()[0].id, pinned_id);
        assert!(gif_blob.exists());
        assert!(!tiff_blob.exists());
        assert!(!orphan_blob.exists());

        // Oversized image is rejected cleanly.
        let huge = ClipboardCapture {
            pasteboard_types: vec!["public.png".to_owned()],
            image: Some(CapturedImage {
                bytes: vec![0u8; MAX_IMAGE_BYTES + 1],
                format: ImageFormat::Png,
            }),
            ..Default::default()
        };
        assert!(store.ingest(huge, 3_000_000).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_1000_items_within_5ms_and_respects_filters() {
        let _serial = shared();
        let mut items = Vec::with_capacity(1_000);
        for i in 0..1_000_usize {
            let is_link = i % 10 == 0;
            let content = if i == 777 {
                "launch blueprint clipboard needle".to_owned()
            } else if is_link {
                format!("https://example.invalid/item/{i}")
            } else {
                format!("clipboard entry number {i:04} from local buffer")
            };
            items.push(ClipboardItem {
                id: format!("id-{i:04}"),
                kind: if is_link {
                    ClipboardKind::Link
                } else {
                    ClipboardKind::Text
                },
                preview: content.clone(),
                content,
                fingerprint: format!("fp-{i}"),
                pinned: i == 500,
                pinned_order: u64::from(i == 500),
                source_bundle_id: None,
                source_name: Some("Notes".to_owned()),
                image_rel_path: None,
                image_width: None,
                image_height: None,
                byte_size: 48,
                created_at_secs: i as i64,
                updated_at_secs: i as i64,
            });
        }
        let store = ClipboardStore::in_memory(items, None, ClipboardConfig::default());
        let mut matcher = Matcher::new(Config::DEFAULT);

        let started = Instant::now();
        let hits = store.search(&mut matcher, "needle", ClipboardFilter::All);
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert!(!hits.is_empty());
        assert!(store.items()[hits[0]].content.contains("needle"));
        assert!(
            elapsed_ms <= 5.0,
            "1000-item clipboard search took {elapsed_ms:.3} ms (> 5 ms)"
        );

        let pinned_hits = store.search(&mut matcher, "", ClipboardFilter::Pinned);
        assert_eq!(pinned_hits.len(), 1);
        assert_eq!(store.items()[pinned_hits[0]].id, "id-0500");

        let link_hits = store.search(&mut matcher, "", ClipboardFilter::Link);
        assert_eq!(link_hits.len(), 100);
    }

    #[test]
    fn default_cap_prunes_ingest_to_last_500_items() {
        let _serial = shared();
        let cfg = ClipboardConfig::default();
        assert_eq!(cfg.max_items, 500);

        let mut store = ClipboardStore::in_memory(Vec::new(), None, cfg);
        for i in 0..505_i64 {
            let cap = ClipboardCapture {
                pasteboard_types: vec!["public.utf8-plain-text".to_owned()],
                text: Some(format!("clipboard item {i:04}")),
                ..Default::default()
            };
            assert!(store.ingest(cap, 1_000 + i).is_some());
        }

        assert_eq!(store.items().len(), 500);
        assert_eq!(store.items()[0].content, "clipboard item 0504");
        assert_eq!(store.items()[499].content, "clipboard item 0005");
    }

    #[test]
    fn skip_concealed_controls_concealed_and_transient_capture_ingestion() {
        let _serial = shared();
        let mut skipping_store =
            ClipboardStore::in_memory(Vec::new(), None, ClipboardConfig::default());
        assert!(skipping_store.config().skip_concealed);

        let concealed = ClipboardCapture {
            pasteboard_types: vec![
                "org.nspasteboard.ConcealedType".to_owned(),
                "public.utf8-plain-text".to_owned(),
            ],
            text: Some("concealed-secret".to_owned()),
            ..Default::default()
        };
        let transient = ClipboardCapture {
            pasteboard_types: vec![
                "org.nspasteboard.TransientType".to_owned(),
                "public.utf8-plain-text".to_owned(),
            ],
            text: Some("transient-secret".to_owned()),
            ..Default::default()
        };

        assert!(skipping_store.ingest(concealed.clone(), 1_000).is_none());
        assert!(skipping_store.ingest(transient.clone(), 1_001).is_none());
        assert!(skipping_store.items().is_empty());

        let allow_cfg = ClipboardConfig {
            skip_concealed: false,
            ..ClipboardConfig::default()
        };
        let mut allowing_store = ClipboardStore::in_memory(Vec::new(), None, allow_cfg);
        assert!(allowing_store.ingest(concealed, 1_000).is_some());
        assert!(allowing_store.ingest(transient, 1_001).is_some());
        assert_eq!(allowing_store.items().len(), 2);
    }

    #[test]
    fn default_blacklist_blocks_keychain_and_passwords_case_insensitively() {
        let _serial = shared();
        let cfg = ClipboardConfig::default();

        assert!(is_blacklisted(
            Some("com.apple.keychainaccess"),
            &cfg.app_blacklist
        ));
        assert!(is_blacklisted(
            Some("COM.APPLE.KEYCHAINACCESS"),
            &cfg.app_blacklist
        ));
        assert!(is_blacklisted(
            Some("com.apple.Passwords"),
            &cfg.app_blacklist
        ));
        assert!(is_blacklisted(
            Some("com.apple.passwords"),
            &cfg.app_blacklist
        ));
        assert!(is_blacklisted(
            Some("COM.APPLE.PASSWORDS"),
            &cfg.app_blacklist
        ));

        assert!(!is_blacklisted(
            Some("com.apple.Terminal"),
            &cfg.app_blacklist
        ));
        assert!(!is_blacklisted(None, &cfg.app_blacklist));
    }

    #[test]
    fn watcher_suppress_change_count_updates_without_starting_os_thread() {
        let _serial = shared();
        let watcher = ClipboardWatcher::new();
        assert!(!watcher.is_running());
        watcher.suppress_change_count(42);
        assert!(!watcher.is_running());
    }
}
