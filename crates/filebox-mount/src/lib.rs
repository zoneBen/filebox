//! FileBox platform-independent VFS layer.
//!
//! Translates between mount drivers (Linux FUSE, Windows Dokan) and the
//! encrypted repository in `filebox-core`, managing inode mappings, attribute
//! caching, open handles, rename/delete semantics and change events.

pub mod attrs;
pub mod cache;
pub mod config;
pub mod error;
pub mod events;
pub mod handle;
pub mod id;
pub mod locking;
pub mod ops;
pub mod statfs;

pub use attrs::{FileAttr, FileKind};
pub use config::VfsConfig;
pub use error::{Result, VfsError};
pub use events::{PathChangeKind, PathChanged, VfsEventSink};
pub use handle::{OpenFlags, Target};
pub use id::ROOT_INO;
pub use ops::{DirEntry, RenameFlags, SetAttr, Vfs, VfsOps};
pub use statfs::StatFs;
