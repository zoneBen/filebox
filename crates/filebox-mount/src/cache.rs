//! Short-TTL attribute cache keyed by inode number.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::attrs::FileAttr;

struct CachedAttr {
    attr: FileAttr,
    stored_at: Instant,
}

/// Thread-safe attribute cache with TTL.
pub struct AttrCache {
    ttl: Duration,
    entries: Mutex<HashMap<u64, CachedAttr>>,
}

impl AttrCache {
    /// Create a cache with the given TTL; `Duration::ZERO` disables caching.
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Return a fresh cached attribute if present.
    pub fn get(&self, ino: u64) -> Option<FileAttr> {
        if self.ttl.is_zero() {
            return None;
        }
        let now = Instant::now();
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        match map.get(&ino) {
            Some(entry) if now.duration_since(entry.stored_at) <= self.ttl => {
                Some(entry.attr.clone())
            }
            Some(_) => {
                map.remove(&ino);
                None
            }
            None => None,
        }
    }

    /// Insert or replace a cached attribute.
    pub fn insert(&self, attr: FileAttr) {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        map.insert(
            attr.ino,
            CachedAttr {
                attr,
                stored_at: Instant::now(),
            },
        );
    }

    /// Drop a single inode entry.
    pub fn invalidate(&self, ino: u64) {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(&ino);
    }

    /// Drop all entries.
    pub fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Number of cached entries (diagnostics/tests).
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Whether the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attrs::FileKind;
    use std::time::SystemTime;

    fn attr(ino: u64) -> FileAttr {
        FileAttr {
            ino,
            size: 0,
            blocks: 0,
            atime: SystemTime::UNIX_EPOCH,
            mtime: SystemTime::UNIX_EPOCH,
            ctime: SystemTime::UNIX_EPOCH,
            crtime: SystemTime::UNIX_EPOCH,
            kind: FileKind::File,
            perm: 0o644,
            nlink: 1,
            uid: 0,
            gid: 0,
        }
    }

    #[test]
    fn get_insert_invalidate() {
        let cache = AttrCache::new(Duration::from_secs(60));
        assert!(cache.is_empty());
        cache.insert(attr(3));
        assert_eq!(cache.get(3).unwrap().ino, 3);
        assert_eq!(cache.len(), 1);
        cache.insert(attr(4));
        cache.invalidate(3);
        assert!(cache.get(3).is_none());
        assert!(cache.get(4).is_some());
        cache.clear();
        assert!(cache.is_empty());
        assert!(cache.get(4).is_none());
    }

    #[test]
    fn zero_ttl_disables_cache_until_insert_queried() {
        let cache = AttrCache::new(Duration::ZERO);
        cache.insert(attr(1));
        assert!(cache.get(1).is_none());
    }

    #[test]
    fn expired_entries_are_evicted() {
        let cache = AttrCache::new(Duration::from_millis(1));
        cache.insert(attr(9));
        std::thread::sleep(Duration::from_millis(5));
        assert!(cache.get(9).is_none());
        assert!(cache.is_empty());
    }
}
