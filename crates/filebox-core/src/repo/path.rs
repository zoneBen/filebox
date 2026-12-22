//! Normalized plaintext relative paths and their validation rules.

use std::fmt;

use crate::error::{Error, Result};
use crate::format::name::validate_plaintext_name;

/// A normalized plaintext path relative to the vault root.
///
/// Components are validated UTF-8 names (no `.`/`..`, `/`, NUL, reserved
/// FileBox names, and <= 174 bytes each). The root directory is represented by
/// an empty component list.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlainRelPath {
    components: Vec<String>,
}

impl PlainRelPath {
    /// The vault root.
    pub fn root() -> Self {
        Self {
            components: Vec::new(),
        }
    }

    /// Parse from a slash-separated relative path.
    ///
    /// A single leading `/` and a single trailing `/` are accepted and
    /// stripped (`"/"` is the root). Empty interior components, `.`, `..`,
    /// NUL bytes, reserved names and over-long names are rejected.
    pub fn parse(input: &str) -> Result<Self> {
        if input.contains('\0') {
            return Err(Error::InvalidPath("path contains NUL"));
        }
        let trimmed = input.strip_prefix('/').unwrap_or(input);
        let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
        if trimmed.is_empty() {
            return Ok(Self::root());
        }
        let mut components = Vec::new();
        for part in trimmed.split('/') {
            if part.is_empty() {
                return Err(Error::InvalidPath("empty path component"));
            }
            validate_plaintext_name(part)?;
            components.push(part.to_string());
        }
        Ok(Self { components })
    }

    /// Build from an already-split component list.
    pub fn from_components(components: Vec<String>) -> Result<Self> {
        for component in &components {
            validate_plaintext_name(component)?;
        }
        Ok(Self { components })
    }

    /// Normalized components (root has none).
    pub fn components(&self) -> &[String] {
        &self.components
    }

    /// Whether this path is the vault root.
    pub fn is_root(&self) -> bool {
        self.components.is_empty()
    }

    /// Number of path components.
    pub fn depth(&self) -> usize {
        self.components.len()
    }

    /// Final component for non-root paths.
    pub fn file_name(&self) -> Option<&str> {
        self.components.last().map(String::as_str)
    }

    /// Parent path; `None` for the root.
    pub fn parent(&self) -> Option<PlainRelPath> {
        if self.components.is_empty() {
            None
        } else {
            Some(Self {
                components: self.components[..self.components.len() - 1].to_vec(),
            })
        }
    }

    /// Return a child path with `name` appended.
    pub fn join(&self, name: &str) -> Result<Self> {
        validate_plaintext_name(name)?;
        let mut components = self.components.clone();
        components.push(name.to_string());
        Ok(Self { components })
    }

    /// Whether `self` is `prefix` or is located beneath `prefix`.
    pub fn starts_with(&self, prefix: &PlainRelPath) -> bool {
        prefix.components.len() <= self.components.len()
            && self.components[..prefix.components.len()] == prefix.components[..]
    }

    /// Build a descendant path from a relative component suffix.
    pub fn join_components<I, S>(&self, names: I) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut components = self.components.clone();
        for name in names {
            validate_plaintext_name(name.as_ref())?;
            components.push(name.as_ref().to_string());
        }
        Ok(Self { components })
    }

    /// Append a raw component list without re-validating (internal use for
    /// already-validated decrypted names).
    pub(crate) fn join_validated(&self, name: String) -> Self {
        let mut components = self.components.clone();
        components.push(name);
        Self { components }
    }
}

impl fmt::Display for PlainRelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.components.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_normalizes_and_validates() {
        assert_eq!(PlainRelPath::parse("").unwrap(), PlainRelPath::root());
        assert_eq!(PlainRelPath::parse("/").unwrap(), PlainRelPath::root());
        let p = PlainRelPath::parse("/a/b/c.txt/").unwrap();
        assert_eq!(p.components(), &["a", "b", "c.txt"]);
        assert_eq!(p.to_string(), "a/b/c.txt");
        assert_eq!(p.depth(), 3);
        assert_eq!(p.file_name(), Some("c.txt"));
        assert!(!p.is_root());

        assert_eq!(
            PlainRelPath::parse("a//b").unwrap_err().to_string(),
            "invalid path: empty path component"
        );
        assert_eq!(
            PlainRelPath::parse("a/../b").unwrap_err().to_string(),
            "invalid name: '.' and '..' are not allowed"
        );
        assert!(PlainRelPath::parse("a/./b").is_err());
        assert!(PlainRelPath::parse("a\0b").is_err());
        assert!(PlainRelPath::parse(".filebox").is_err());
        assert!(PlainRelPath::parse("a/.filebox-dir").is_err());
        assert!(PlainRelPath::parse("//a").is_err());
        assert!(PlainRelPath::parse(&"a".repeat(175)).is_err());
    }

    #[test]
    fn parent_join_and_prefix_relations() {
        let root = PlainRelPath::root();
        assert!(root.parent().is_none());
        assert!(root.is_root());
        assert_eq!(root.to_string(), "");

        let dir = PlainRelPath::parse("a/b").unwrap();
        assert_eq!(dir.parent().unwrap().to_string(), "a");
        assert_eq!(PlainRelPath::parse("a").unwrap().parent().unwrap(), root);
        assert_eq!(dir.join("c").unwrap().to_string(), "a/b/c");
        assert!(dir.join("..").is_err());
        assert!(dir.join(".filebox").is_err());

        let other = PlainRelPath::parse("ab").unwrap();
        assert!(dir.starts_with(&PlainRelPath::parse("a").unwrap()));
        assert!(dir.starts_with(&dir));
        assert!(dir.starts_with(&root));
        assert!(!dir.starts_with(&other));
        assert!(!other.starts_with(&dir));

        let joined = dir.join_components(["c", "d.txt"]).unwrap();
        assert_eq!(joined.to_string(), "a/b/c/d.txt");
        assert_eq!(joined.components(), &["a", "b", "c", "d.txt"]);
        assert!(dir.join_components(["ok", "bad/name"]).is_err());
    }

    #[test]
    fn from_components_validates() {
        assert_eq!(
            PlainRelPath::from_components(Vec::new()).unwrap(),
            PlainRelPath::root()
        );
        assert!(PlainRelPath::from_components(vec!["a".into(), "b".into()]).is_ok());
        assert!(PlainRelPath::from_components(vec!["a".into(), "..".into()]).is_err());
        assert!(PlainRelPath::from_components(vec!["".into()]).is_err());
    }
}
