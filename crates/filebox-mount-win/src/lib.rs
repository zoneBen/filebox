//! FileBox Windows Dokan mount adapter.
//!
//! Maps Dokan2 callbacks onto the platform-independent [`filebox_mount`] VFS
//! layer. Only built on Windows.

#![cfg(windows)]

pub mod fs;
pub mod mount;
pub mod path;
pub mod winerr;

pub use mount::{dokan_versions, driver_available, DokanMount, MountConfig};
