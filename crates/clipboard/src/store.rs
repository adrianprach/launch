use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

use crate::filter::{normalize_capture, truncate_utf8};
use crate::{ClipboardCapture, ClipboardConfig, ClipboardFilter, ClipboardItem, now_unix_secs};

const STORE_FILE: &str = "clipboard.json";
const IMAGES_DIR: &str = "clipboard-images";

#[derive(Serialize, Deserialize)]
struct PersistedStore {
    schema_version: u32,
    items: Vec<ClipboardItem>,
}

pub struct ClipboardStore {
    data_dir: Option<PathBuf>,
    image_root: Option<PathBuf>,
    config: ClipboardConfig,
    items: Vec<ClipboardItem>,
    next_seq: u64,
}

impl ClipboardStore {
    /// Opens or initializes the local clipboard store inside `data_dir`.
    /// Corrupt JSON files are moved aside to `clipboard.json.corrupt.<ts>`.
    pub fn open(data_dir: PathBuf, config: ClipboardConfig) -> Self {
        let store_path = data_dir.join(STORE_FILE);
        let image_root = data_dir.join(IMAGES_DIR);
        let mut items = Vec::new();

        if let Ok(raw) = std::fs::read_to_string(&store_path) {
            match serde_json::from_str::<PersistedStore>(&raw) {
                Ok(parsed) => {
                    items = parsed.items;
                }
                Err(_) => {
                    let backup = data_dir.join(format!("{STORE_FILE}.corrupt.{}", now_unix_secs()));
                    let _ = std::fs::copy(&store_path, &backup);
                    let _ = std::fs::remove_file(&store_path);
                }
            }
        }

        let next_seq = items.len() as u64 + 1;
        let mut store = Self {
            data_dir: Some(data_dir),
            image_root: Some(image_root),
            config,
            items,
            next_seq,
        };
        store.sort_canonical();
        if store.prune_internal(now_unix_secs()) > 0 {
            let _ = store.save_atomic();
        } else {
            store.cleanup_orphan_images();
        }
        store
    }

    /// Creates an in-memory store (no `clipboard.json` disk writes), intended for tests and
    /// headless `--scene` snapshots.
    pub fn in_memory(
        items: Vec<ClipboardItem>,
        image_root: Option<PathBuf>,
        config: ClipboardConfig,
    ) -> Self {
        let next_seq = items.len() as u64 + 1;
        let mut store = Self {
            data_dir: None,
            image_root,
            config,
            items,
            next_seq,
        };
        store.sort_canonical();
        store
    }

    pub fn config(&self) -> &ClipboardConfig {
        &self.config
    }

    pub fn items(&self) -> &[ClipboardItem] {
        &self.items
    }

    pub fn get(&self, index: usize) -> Option<&ClipboardItem> {
        self.items.get(index)
    }

    pub fn resolve_image_path(&self, item: &ClipboardItem) -> Option<PathBuf> {
        let rel = item.image_rel_path.as_deref()?;
        Some(self.image_root.as_ref()?.join(rel))
    }

    pub fn pinned_count(&self) -> usize {
        self.items.iter().filter(|item| item.pinned).count()
    }

    pub fn update_config(&mut self, config: ClipboardConfig, now_secs: i64) {
        self.config = config;
        self.prune_internal(now_secs);
        let _ = self.save_atomic();
    }

    pub fn ingest(&mut self, capture: ClipboardCapture, now_secs: i64) -> Option<String> {
        let normalized = normalize_capture(capture, &self.config)?;

        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|item| item.fingerprint == normalized.fingerprint)
        {
            existing.updated_at_secs = now_secs;
            if normalized.source_bundle_id.is_some() {
                existing.source_bundle_id = normalized.source_bundle_id;
            }
            if normalized.source_name.is_some() {
                existing.source_name = normalized.source_name;
            }
            let id = existing.id.clone();
            self.sort_canonical();
            let _ = self.save_atomic();
            return Some(id);
        }

        self.next_seq = self.next_seq.wrapping_add(1);
        let id = format!("{now_secs:x}-{:04x}", self.next_seq);

        let (image_rel_path, image_width, image_height) = match normalized.image_blob {
            Some(blob) => {
                let rel = format!("{id}.{}", blob.ext);
                if let Some(root) = &self.image_root {
                    let _ = write_blob_atomic(&root.join(&rel), &blob.bytes);
                }
                (Some(rel), blob.width, blob.height)
            }
            None => (None, None, None),
        };

        self.items.push(ClipboardItem {
            id: id.clone(),
            kind: normalized.kind,
            content: normalized.content,
            preview: normalized.preview,
            fingerprint: normalized.fingerprint,
            pinned: false,
            pinned_order: 0,
            source_bundle_id: normalized.source_bundle_id,
            source_name: normalized.source_name,
            image_rel_path,
            image_width,
            image_height,
            byte_size: normalized.byte_size,
            created_at_secs: now_secs,
            updated_at_secs: now_secs,
        });

        self.sort_canonical();
        self.prune_internal(now_secs);
        let _ = self.save_atomic();
        Some(id)
    }

    pub fn touch_used(&mut self, id: &str, now_secs: i64) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else {
            return false;
        };
        item.updated_at_secs = now_secs;
        self.sort_canonical();
        let _ = self.save_atomic();
        true
    }

    pub fn toggle_pin(&mut self, id: &str, now_secs: i64) -> Option<bool> {
        let max_order = self
            .items
            .iter()
            .filter(|i| i.pinned)
            .map(|i| i.pinned_order)
            .max()
            .unwrap_or(0);
        let item = self.items.iter_mut().find(|i| i.id == id)?;
        item.pinned = !item.pinned;
        item.pinned_order = if item.pinned { max_order + 1 } else { 0 };
        item.updated_at_secs = now_secs;
        let pinned_now = item.pinned;
        self.sort_canonical();
        let _ = self.save_atomic();
        Some(pinned_now)
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let Some(pos) = self.items.iter().position(|i| i.id == id) else {
            return false;
        };
        let removed = self.items.remove(pos);
        self.remove_image_blob(&removed);
        let _ = self.save_atomic();
        true
    }

    pub fn clear_unpinned(&mut self) -> usize {
        let before = self.items.len();
        let mut removed_paths = Vec::new();
        self.items.retain(|item| {
            if item.pinned {
                true
            } else {
                if let Some(rel) = &item.image_rel_path {
                    removed_paths.push(rel.clone());
                }
                false
            }
        });
        if let Some(root) = &self.image_root {
            for rel in removed_paths {
                let _ = std::fs::remove_file(root.join(rel));
            }
        }
        let evicted = before - self.items.len();
        if evicted > 0 {
            let _ = self.save_atomic();
        }
        evicted
    }

    pub fn prune(&mut self, now_secs: i64) -> usize {
        let evicted = self.prune_internal(now_secs);
        if evicted > 0 {
            let _ = self.save_atomic();
        }
        evicted
    }

    pub fn search(
        &self,
        matcher: &mut Matcher,
        query: &str,
        filter: ClipboardFilter,
    ) -> Vec<usize> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self
                .items
                .iter()
                .enumerate()
                .filter_map(|(idx, item)| filter.matches(item).then_some(idx))
                .collect();
        }

        let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored: Vec<(u32, bool, i64, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                if !filter.matches(item) {
                    return None;
                }
                let best = best_item_score(&pattern, matcher, item, &mut buf)?;
                Some((best, item.pinned, item.updated_at_secs, idx))
            })
            .collect();

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.3.cmp(&b.3))
        });

        scored.into_iter().map(|(_, _, _, idx)| idx).collect()
    }

    fn sort_canonical(&mut self) {
        self.items.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| {
                    if a.pinned {
                        b.pinned_order.cmp(&a.pinned_order)
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
                .then_with(|| b.updated_at_secs.cmp(&a.updated_at_secs))
                .then_with(|| b.id.cmp(&a.id))
        });
    }

    fn prune_internal(&mut self, now_secs: i64) -> usize {
        let before = self.items.len();
        let max_age_secs = if self.config.retention_days == 0 {
            None
        } else {
            Some(i64::from(self.config.retention_days) * 86_400)
        };

        let mut removed = Vec::new();
        if let Some(max_age) = max_age_secs {
            let mut kept = Vec::with_capacity(self.items.len());
            for item in self.items.drain(..) {
                let expired =
                    !item.pinned && now_secs.saturating_sub(item.updated_at_secs) > max_age;
                if expired {
                    removed.push(item);
                } else {
                    kept.push(item);
                }
            }
            self.items = kept;
        }

        // Enforce max_items cap by dropping oldest unpinned entries first.
        let cap = self.config.max_items.max(1);
        while self.items.len() > cap {
            if let Some(pos) = self.items.iter().rposition(|item| !item.pinned) {
                removed.push(self.items.remove(pos));
            } else {
                break;
            }
        }

        for item in &removed {
            self.remove_image_blob(item);
        }
        self.cleanup_orphan_images();

        before - self.items.len()
    }

    fn remove_image_blob(&self, item: &ClipboardItem) {
        if let (Some(root), Some(rel)) = (&self.image_root, &item.image_rel_path) {
            let _ = std::fs::remove_file(root.join(rel));
        }
    }

    fn cleanup_orphan_images(&self) {
        let Some(root) = &self.image_root else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(root) else {
            return;
        };
        let live: HashSet<&str> = self
            .items
            .iter()
            .filter_map(|item| item.image_rel_path.as_deref())
            .collect();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
                && !live.contains(name)
            {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    fn save_atomic(&self) -> std::io::Result<()> {
        let Some(dir) = &self.data_dir else {
            return Ok(());
        };
        std::fs::create_dir_all(dir)?;
        let path = dir.join(STORE_FILE);
        let tmp = dir.join(format!("{STORE_FILE}.tmp"));
        let payload = PersistedStore {
            schema_version: 1,
            items: self.items.clone(),
        };
        let json = serde_json::to_vec(&payload).map_err(std::io::Error::other)?;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(tmp, path)
    }
}

fn best_item_score(
    pattern: &Pattern,
    matcher: &mut Matcher,
    item: &ClipboardItem,
    buf: &mut Vec<char>,
) -> Option<u32> {
    let mut best: Option<u32> = None;
    let preview_score = pattern.score(Utf32Str::new(&item.preview, buf), matcher);
    if let Some(s) = preview_score {
        best = Some(best.map_or(s, |b| b.max(s)));
    }
    let prefix = truncate_utf8(&item.content, 2_048);
    if prefix != item.preview
        && let Some(s) = pattern.score(Utf32Str::new(prefix, buf), matcher)
    {
        best = Some(best.map_or(s, |b| b.max(s)));
    }
    if let Some(src) = item.source_name.as_deref()
        && let Some(s) = pattern.score(Utf32Str::new(src, buf), matcher)
    {
        best = Some(best.map_or(s, |b| b.max(s)));
    }
    if let Some(s) = pattern.score(Utf32Str::new(item.kind.tag(), buf), matcher) {
        best = Some(best.map_or(s, |b| b.max(s)));
    }
    best
}

fn write_blob_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(tmp, path)
}
