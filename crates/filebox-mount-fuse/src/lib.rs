//! FileBox Linux FUSE mount adapter.
//!
//! Maps `fuser` callbacks onto the platform-independent [`filebox_mount`]
//! VFS layer. Only built on Unix targets.

#![cfg(unix)]

pub mod errno;
pub mod fs;
pub mod mount;

pub use fs::FuseFilesystem;
pub use mount::{FuseMount, MountConfig};
