//! Filesystem statistics for the underlying ciphertext volume.

use std::path::Path;

/// Platform-independent `statfs` data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatFs {
    pub blocks: u64,
    pub bfree: u64,
    pub bavail: u64,
    pub files: u64,
    pub ffree: u64,
    pub bsize: u32,
    pub namelen: u32,
    pub frsize: u32,
}

fn fallback() -> StatFs {
    StatFs {
        blocks: 1 << 20,
        bfree: 1 << 19,
        bavail: 1 << 19,
        files: 1 << 20,
        ffree: 1 << 19,
        bsize: 4096,
        namelen: 255,
        frsize: 4096,
    }
}

/// Query filesystem statistics for the volume hosting `root`.
pub(crate) fn statfs_for_path(root: &Path) -> StatFs {
    #[cfg(unix)]
    {
        if let Ok(stats) = rustix::fs::statvfs(root) {
            let bsize = u32::try_from(stats.f_bsize).unwrap_or(4096);
            let frsize = u32::try_from(stats.f_frsize).unwrap_or(bsize);
            let namelen = u32::try_from(stats.f_namemax).unwrap_or(255);
            return StatFs {
                blocks: stats.f_blocks,
                bfree: stats.f_bfree,
                bavail: stats.f_bavail,
                files: stats.f_files,
                ffree: stats.f_ffree,
                bsize: if bsize == 0 { 4096 } else { bsize },
                namelen: if namelen == 0 { 255 } else { namelen },
                frsize: if frsize == 0 { 4096 } else { frsize },
            };
        }
        fallback()
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        fallback()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_has_sane_values() {
        let s = fallback();
        assert_eq!(s.bsize, 4096);
        assert_eq!(s.namelen, 255);
        assert!(s.blocks >= s.bfree);
        assert!(s.bfree >= s.bavail);
    }

    #[test]
    fn statfs_for_temp_dir_returns_nonzero_block_size() {
        let tmp = tempfile::tempdir().unwrap();
        let s = statfs_for_path(tmp.path());
        assert!(s.bsize > 0);
        assert!(s.frsize > 0);
        assert_eq!(s.namelen, 255);
        assert!(s.blocks > 0);
    }
}
