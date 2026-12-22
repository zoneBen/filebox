//! Conflict copy path naming helpers.

use std::collections::BTreeSet;

/// Maximum plaintext filename length accepted by the vault name encryption.
const MAX_NAME_BYTES: usize = 160;

/// Compact UTC timestamp `YYYYMMDD-HHMMSS` used in conflict filenames.
pub fn compact_timestamp() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// Sanitize a target label for use inside a conflict filename.
pub fn sanitize_label(label: &str) -> String {
    let mut out = String::new();
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
        if out.len() >= 24 {
            break;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "remote".to_string()
    } else {
        trimmed
    }
}

/// Split a filename into `(stem, extension)`; dotfiles keep the whole name.
fn split_name(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !name.starts_with('.') => (stem, ext),
        _ => (name, ""),
    }
}

/// Generate a unique conflict copy path next to `rel_path`.
///
/// `taken` is consulted and updated with the chosen path.
pub fn conflict_path(
    rel_path: &str,
    label: &str,
    timestamp: &str,
    taken: &mut BTreeSet<String>,
) -> String {
    let (dir, name) = match rel_path.rsplit_once('/') {
        Some((dir, name)) => (Some(dir), name),
        None => (None, rel_path),
    };
    let (stem, ext) = split_name(name);
    let safe_label = sanitize_label(label);
    let suffix = format!(".conflict-{safe_label}-{timestamp}");
    let ext_part = if ext.is_empty() {
        String::new()
    } else {
        format!(".{ext}")
    };

    let mut attempt = 0u32;
    loop {
        let counter = if attempt == 0 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let fixed_tail = format!("{counter}{ext_part}");
        let max_stem = MAX_NAME_BYTES
            .saturating_sub(suffix.len() + fixed_tail.len())
            .max(1);
        let mut truncated = String::new();
        for ch in stem.chars() {
            if truncated.len() + ch.len_utf8() > max_stem {
                break;
            }
            truncated.push(ch);
        }
        if truncated.is_empty() {
            truncated.push('f');
        }
        let file_name = format!("{truncated}{suffix}{fixed_tail}");
        let candidate = match dir {
            Some(dir) => format!("{dir}/{file_name}"),
            None => file_name,
        };
        if !taken.contains(&candidate) {
            taken.insert(candidate.clone());
            return candidate;
        }
        attempt += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_unique_conflict_names_with_extension() {
        let mut taken = BTreeSet::new();
        taken.insert("dir/a.txt".to_string());
        let first = conflict_path("dir/a.txt", "My NAS", "20261222-101112", &mut taken);
        assert_eq!(first, "dir/a.conflict-My_NAS-20261222-101112.txt");
        let second = conflict_path("dir/a.txt", "My NAS", "20261222-101112", &mut taken);
        assert_eq!(second, "dir/a.conflict-My_NAS-20261222-101112-1.txt");

        let dotfile = conflict_path(".filebox-dir", "nas", "20261222-101112", &mut taken);
        assert_eq!(dotfile, ".filebox-dir.conflict-nas-20261222-101112");
        let long_name = format!("{}.bin", "a".repeat(200));
        let long = conflict_path(&long_name, "label", "20261222-101112", &mut taken);
        let name = long.rsplit('/').next().unwrap();
        assert!(name.len() <= MAX_NAME_BYTES);
        assert!(name.ends_with(".bin"));
    }
}
