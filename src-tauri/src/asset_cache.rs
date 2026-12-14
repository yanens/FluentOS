//! Bounded in-memory LRU byte cache for transient assets served over
//! `fluent-asset://` (`/thumb/{hash}` file thumbnails).
//!
//! Icons keep their own disk-backed cache in `win32::icons`; these assets are
//! cheap to regenerate, so they live in RAM only and are evicted aggressively.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone)]
pub struct Asset {
    pub mime: &'static str,
    pub bytes: Arc<Vec<u8>>,
}

pub struct LruAssets {
    capacity: usize,
    max_bytes: usize,
    inner: Mutex<(HashMap<String, Asset>, VecDeque<String>)>,
}

impl LruAssets {
    pub fn new(capacity: usize, max_bytes: usize) -> Self {
        Self { capacity: capacity.max(1), max_bytes, inner: Mutex::new((HashMap::new(), VecDeque::new())) }
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, (HashMap<String, Asset>, VecDeque<String>)> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Inserts (or refreshes) `key`; evicts least-recently-used entries until both
    /// the entry count and the byte budget are respected. Returns evicted keys.
    pub fn insert(&self, key: &str, asset: Asset) -> Vec<String> {
        let mut g = self.guard();
        let (map, order) = &mut *g;
        order.retain(|k| k != key);
        order.push_back(key.to_string());
        map.insert(key.to_string(), asset);
        let mut evicted = Vec::new();
        loop {
            let total: usize = map.values().map(|a| a.bytes.len()).sum();
            if order.len() <= self.capacity && (total <= self.max_bytes || order.len() <= 1) {
                break;
            }
            let Some(old) = order.pop_front() else { break };
            map.remove(&old);
            evicted.push(old);
        }
        evicted
    }

    /// Lookup that also marks the entry as recently used.
    pub fn get(&self, key: &str) -> Option<Asset> {
        let mut g = self.guard();
        let (map, order) = &mut *g;
        let a = map.get(key).cloned()?;
        if order.back().map(String::as_str) != Some(key) {
            order.retain(|k| k != key);
            order.push_back(key.to_string());
        }
        Some(a)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.guard().0.contains_key(key)
    }

    pub fn clear(&self) {
        let mut g = self.guard();
        g.0.clear();
        g.1.clear();
    }

    pub fn len(&self) -> usize {
        self.guard().1.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub const THUMB_CAPACITY: usize = 128;
pub const THUMB_MAX_BYTES: usize = 20 * 1024 * 1024;

/// File thumbnails for the context overlay: 128 entries / 20 MB, keyed by
/// [`thumb_key`] so an edited file (new mtime/size) gets a fresh URL.
pub fn thumb() -> &'static LruAssets {
    static C: OnceLock<LruAssets> = OnceLock::new();
    C.get_or_init(|| LruAssets::new(THUMB_CAPACITY, THUMB_MAX_BYTES))
}

/// Thumbnail cache key from `(canonical_path, mtime, size)`; the path is
/// case-folded because NTFS names are case-insensitive.
pub fn thumb_key(canonical_path: &str, modified_ms: u64, size: u64) -> String {
    fnv_hex(&[canonical_path.to_lowercase().as_bytes(), &modified_ms.to_le_bytes(), &size.to_le_bytes()])
}

/// FNV-1a 64-bit as 16 lowercase hex chars (asset keys; not security sensitive).
pub fn fnv_hex(parts: &[&[u8]]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in *p {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Image MIME sniffing for artwork delivered as an opaque stream.
pub fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        [b'B', b'M', ..] => Some("image/bmp"),
        _ => None,
    }
}

pub fn valid_hash(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(n: usize) -> Asset {
        Asset { mime: "image/png", bytes: Arc::new(vec![0; n]) }
    }

    #[test]
    fn lru_evicts_oldest_by_count() {
        let c = LruAssets::new(2, usize::MAX);
        assert!(c.insert("a", a(1)).is_empty());
        assert!(c.insert("b", a(1)).is_empty());
        assert!(c.get("a").is_some()); // a is now most recent
        assert_eq!(c.insert("c", a(1)), vec!["b".to_string()]);
        assert!(c.contains("a") && c.contains("c") && !c.contains("b"));
    }

    #[test]
    fn lru_respects_byte_budget_but_keeps_newest() {
        let c = LruAssets::new(10, 100);
        c.insert("a", a(60));
        assert_eq!(c.insert("b", a(60)), vec!["a".to_string()]);
        // A single oversized entry is still kept (it is the one being shown).
        assert_eq!(c.insert("big", a(500)), vec!["b".to_string()]);
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn reinsert_refreshes_without_duplicates() {
        let c = LruAssets::new(2, usize::MAX);
        c.insert("a", a(1));
        c.insert("a", a(2));
        assert_eq!(c.len(), 1);
        assert_eq!(c.get("a").map(|x| x.bytes.len()), Some(2));
    }

    #[test]
    fn thumb_cache_is_byte_capped() {
        // 20 MB budget: 3 × 8 MB thumbnails cannot coexist; the oldest goes first.
        let c = LruAssets::new(THUMB_CAPACITY, THUMB_MAX_BYTES);
        let mb = 1024 * 1024;
        assert!(c.insert("t1", a(8 * mb)).is_empty());
        assert!(c.insert("t2", a(8 * mb)).is_empty());
        assert_eq!(c.insert("t3", a(8 * mb)), vec!["t1".to_string()]);
        assert!(!c.contains("t1") && c.contains("t2") && c.contains("t3"));
        // Count cap: 129 tiny entries keep exactly 128.
        let c = LruAssets::new(THUMB_CAPACITY, THUMB_MAX_BYTES);
        for i in 0..=THUMB_CAPACITY {
            c.insert(&format!("k{i}"), a(10));
        }
        assert_eq!(c.len(), THUMB_CAPACITY);
        assert!(!c.contains("k0"));
    }

    #[test]
    fn thumb_keys_track_identity() {
        let k = thumb_key(r"C:\Users\u\Desktop\a.png", 1_700_000_000_000, 42);
        assert!(valid_hash(&k));
        assert_eq!(k, thumb_key(r"c:\users\u\desktop\A.PNG", 1_700_000_000_000, 42), "case-insensitive");
        assert_ne!(k, thumb_key(r"C:\Users\u\Desktop\a.png", 1_700_000_000_001, 42), "mtime");
        assert_ne!(k, thumb_key(r"C:\Users\u\Desktop\a.png", 1_700_000_000_000, 43), "size");
    }

    #[test]
    fn hashing_and_sniffing() {
        let h = fnv_hex(&[b"C:\\a.txt", b"1"]);
        assert!(valid_hash(&h));
        assert_ne!(h, fnv_hex(&[b"C:\\a.txt", b"2"]));
        // Part boundaries matter.
        assert_ne!(fnv_hex(&[b"ab", b"c"]), fnv_hex(&[b"a", b"bc"]));
        assert_eq!(sniff_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(sniff_mime(b"\x89PNG\r\n"), Some("image/png"));
        assert_eq!(sniff_mime(b"nope"), None);
    }
}
