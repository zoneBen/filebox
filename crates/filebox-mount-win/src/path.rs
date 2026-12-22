//! Windows path normalization and VFS path resolution helpers.

use filebox_core::error::Error as CoreError;
use filebox_core::repo::PlainRelPath;
use filebox_mount::{FileAttr, FileKind, Vfs, VfsOps, ROOT_INO};
use widestring::U16CStr;
use winapi::shared::ntdef::NTSTATUS;
use winapi::shared::ntstatus::{
    STATUS_ACCESS_DENIED, STATUS_NOT_A_DIRECTORY, STATUS_OBJECT_NAME_INVALID,
    STATUS_OBJECT_NAME_NOT_FOUND,
};

use crate::winerr::ntstatus_from_vfs;

/// Convert a Dokan-supplied Windows path (`\dir\file.txt`) into a normalized
/// [`PlainRelPath`], rejecting characters/naming forms that are invalid on
/// Windows.
pub fn parse_win_path(file_name: &U16CStr) -> Result<PlainRelPath, NTSTATUS> {
    let raw = file_name.to_string_lossy();
    if raw.contains(':') {
        return Err(STATUS_OBJECT_NAME_INVALID);
    }
    let trimmed = raw.trim_start_matches('\\');
    let normalized = trimmed.replace('\\', "/");
    if normalized.is_empty() {
        return Ok(PlainRelPath::root());
    }
    for component in normalized.split('/') {
        if component.is_empty() {
            continue;
        }
        if component
            .chars()
            .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return Err(STATUS_OBJECT_NAME_INVALID);
        }
        if component.ends_with('.') || component.ends_with(' ') {
            return Err(STATUS_OBJECT_NAME_INVALID);
        }
    }
    PlainRelPath::parse(&normalized).map_err(|err| match err {
        CoreError::NameTooLong { .. } => winapi::shared::ntstatus::STATUS_NAME_TOO_LONG,
        _ => STATUS_OBJECT_NAME_INVALID,
    })
}

/// Resolve a plaintext path through the VFS.
pub(crate) fn resolve_attr(vfs: &Vfs, path: &PlainRelPath) -> Result<FileAttr, NTSTATUS> {
    if path.is_root() {
        return vfs.getattr(ROOT_INO).map_err(ntstatus_from_vfs);
    }
    let mut parent = ROOT_INO;
    let mut last: Option<FileAttr> = None;
    for component in path.components() {
        let attr = vfs.lookup(parent, component).map_err(ntstatus_from_vfs)?;
        parent = attr.ino;
        last = Some(attr);
    }
    last.ok_or(STATUS_OBJECT_NAME_NOT_FOUND)
}

/// Resolve the parent directory inode and leaf name for a non-root path.
pub(crate) fn resolve_parent(vfs: &Vfs, path: &PlainRelPath) -> Result<(u64, String), NTSTATUS> {
    if path.is_root() {
        return Err(STATUS_ACCESS_DENIED);
    }
    let parent_path = path.parent().unwrap_or_else(PlainRelPath::root);
    let parent = resolve_attr(vfs, &parent_path)?;
    if parent.kind != FileKind::Directory {
        return Err(STATUS_NOT_A_DIRECTORY);
    }
    let name = path
        .file_name()
        .ok_or(STATUS_OBJECT_NAME_INVALID)?
        .to_string();
    Ok((parent.ino, name))
}

/// Resolve a child's attributes inside a directory inode.
#[cfg(test)]
mod tests {
    use super::*;
    use widestring::U16CString;

    fn parse(s: &str) -> Result<PlainRelPath, NTSTATUS> {
        let wide = U16CString::from_str(s).unwrap();
        parse_win_path(&wide)
    }

    #[test]
    fn parses_root_and_nested_paths() {
        assert_eq!(parse(r"\").unwrap(), PlainRelPath::root());
        assert_eq!(parse(r"\docs\a.txt").unwrap().to_string(), "docs/a.txt");
        assert_eq!(
            parse(r"\docs\中文.txt").unwrap().to_string(),
            "docs/中文.txt"
        );
        assert_eq!(parse(r"docs\b.txt").unwrap().to_string(), "docs/b.txt");
    }

    #[test]
    fn rejects_invalid_windows_paths() {
        assert_eq!(parse(r"\a:b").unwrap_err(), STATUS_OBJECT_NAME_INVALID);
        assert_eq!(parse(r"\dir\a*b").unwrap_err(), STATUS_OBJECT_NAME_INVALID);
        assert_eq!(parse(r"\dir\a?b").unwrap_err(), STATUS_OBJECT_NAME_INVALID);
        assert_eq!(parse(r"\dir\").unwrap().to_string(), "dir");
        assert_eq!(parse(r"\file.").unwrap_err(), STATUS_OBJECT_NAME_INVALID);
        assert_eq!(parse(r"\file ").unwrap_err(), STATUS_OBJECT_NAME_INVALID);
        // Reserved FileBox names are rejected by the core name validator.
        assert_eq!(
            parse(r"\.filebox-dir").unwrap_err(),
            STATUS_OBJECT_NAME_INVALID
        );
        let long = format!("\\{}", "a".repeat(175));
        let wide = U16CString::from_str(&long).unwrap();
        assert_eq!(
            parse_win_path(&wide).unwrap_err(),
            winapi::shared::ntstatus::STATUS_NAME_TOO_LONG
        );
    }
}
