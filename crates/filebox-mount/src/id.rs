//! Bidirectional inode ↔ plaintext path mapping.

use std::collections::HashMap;

use filebox_core::repo::PlainRelPath;

/// Root directory inode number (fixed).
pub const ROOT_INO: u64 = 1;

/// Maps inode numbers to normalized plaintext paths and back.
pub struct IdMap {
    forward: HashMap<u64, PlainRelPath>,
    reverse: HashMap<PlainRelPath, u64>,
    next_ino: u64,
}

impl Default for IdMap {
    fn default() -> Self {
        Self::new()
    }
}

impl IdMap {
    /// Create a map with the root directory at [`ROOT_INO`].
    pub fn new() -> Self {
        let root = PlainRelPath::root();
        let mut forward = HashMap::new();
        forward.insert(ROOT_INO, root.clone());
        let mut reverse = HashMap::new();
        reverse.insert(root, ROOT_INO);
        Self {
            forward,
            reverse,
            next_ino: 2,
        }
    }

    fn allocate(&mut self) -> u64 {
        loop {
            let ino = self.next_ino;
            self.next_ino = if ino == u64::MAX { 2 } else { ino + 1 };
            if ino != ROOT_INO && !self.forward.contains_key(&ino) {
                return ino;
            }
        }
    }

    /// Return the existing inode for `path`, assigning a new one if needed.
    pub fn ino_for_path(&mut self, path: &PlainRelPath) -> u64 {
        if let Some(&ino) = self.reverse.get(path) {
            return ino;
        }
        let ino = self.allocate();
        self.forward.insert(ino, path.clone());
        self.reverse.insert(path.clone(), ino);
        ino
    }

    /// Existing inode for `path`, if assigned.
    pub fn ino_of(&self, path: &PlainRelPath) -> Option<u64> {
        self.reverse.get(path).copied()
    }

    /// Path for an inode, if known.
    pub fn path_for_ino(&self, ino: u64) -> Option<PlainRelPath> {
        self.forward.get(&ino).cloned()
    }

    /// Remove an inode mapping.
    pub fn remove_ino(&mut self, ino: u64) -> Option<PlainRelPath> {
        let path = self.forward.remove(&ino)?;
        self.reverse.remove(&path);
        Some(path)
    }

    /// Remove a path mapping.
    pub fn remove_path(&mut self, path: &PlainRelPath) -> Option<u64> {
        let ino = self.reverse.remove(path)?;
        self.forward.remove(&ino);
        Some(ino)
    }

    /// Whether an inode is mapped.
    pub fn contains_ino(&self, ino: u64) -> bool {
        self.forward.contains_key(&ino)
    }

    /// Snapshot of all `(ino, path)` pairs.
    pub fn entries(&self) -> Vec<(u64, PlainRelPath)> {
        self.forward
            .iter()
            .map(|(&ino, path)| (ino, path.clone()))
            .collect()
    }

    /// Number of mapped inodes.
    pub fn len(&self) -> usize {
        self.forward.len()
    }

    /// Whether the map is empty (never true after construction).
    pub fn is_empty(&self) -> bool {
        self.forward.is_empty()
    }

    /// Update mappings for `old` and every descendant to live under `new`.
    pub fn rename_prefix(&mut self, old: &PlainRelPath, new: &PlainRelPath) {
        let updates: Vec<(u64, PlainRelPath, PlainRelPath)> = self
            .forward
            .iter()
            .filter_map(|(&ino, path)| {
                if !path.starts_with(old) {
                    return None;
                }
                let suffix = &path.components()[old.components().len()..];
                let mut components = new.components().to_vec();
                components.extend_from_slice(suffix);
                let new_path = PlainRelPath::from_components(components).ok()?;
                Some((ino, path.clone(), new_path))
            })
            .collect();
        for (ino, old_path, new_path) in updates {
            if old_path != new_path {
                self.reverse.remove(&old_path);
                self.forward.insert(ino, new_path.clone());
                self.reverse.insert(new_path, ino);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assigns_stable_inodes_and_root_is_one() {
        let mut map = IdMap::new();
        let root = PlainRelPath::root();
        assert_eq!(map.ino_for_path(&root), 1);
        let a = PlainRelPath::parse("a").unwrap();
        let b = PlainRelPath::parse("a/b").unwrap();
        let ino_a = map.ino_for_path(&a);
        let ino_b = map.ino_for_path(&b);
        assert_ne!(ino_a, 1);
        assert_ne!(ino_a, ino_b);
        assert_eq!(map.ino_for_path(&a), ino_a);
        assert_eq!(map.ino_of(&b), Some(ino_b));
        assert_eq!(map.path_for_ino(ino_a).unwrap(), a);
        assert_eq!(map.len(), 3);
    }

    #[test]
    fn rename_prefix_updates_tree() {
        let mut map = IdMap::new();
        let old = PlainRelPath::parse("dir").unwrap();
        let new = PlainRelPath::parse("moved").unwrap();
        let child = PlainRelPath::parse("dir/sub/f.txt").unwrap();
        let other = PlainRelPath::parse("dir2/f.txt").unwrap();
        let ino_dir = map.ino_for_path(&old);
        let ino_child = map.ino_for_path(&child);
        let ino_other = map.ino_for_path(&other);

        map.rename_prefix(&old, &new);
        assert_eq!(map.path_for_ino(ino_dir).unwrap(), new);
        let expected_child = PlainRelPath::parse("moved/sub/f.txt").unwrap();
        assert_eq!(map.path_for_ino(ino_child).unwrap(), expected_child);
        assert_eq!(map.ino_of(&expected_child), Some(ino_child));
        assert_eq!(map.path_for_ino(ino_other).unwrap(), other);
    }

    #[test]
    fn remove_entries() {
        let mut map = IdMap::new();
        let a = PlainRelPath::parse("a").unwrap();
        let ino = map.ino_for_path(&a);
        assert_eq!(map.remove_path(&a), Some(ino));
        assert!(map.path_for_ino(ino).is_none());
        assert!(map.ino_of(&a).is_none());
        let b = PlainRelPath::parse("b").unwrap();
        let ino_b = map.ino_for_path(&b);
        assert_eq!(map.remove_ino(ino_b), Some(b));
        assert!(!map.contains_ino(ino_b));
    }
}
