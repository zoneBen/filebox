//! Built-in and user-configured exclusion rules for local/remote scans.

/// Exclusion rules applied to both local and remote trees.
#[derive(Debug, Clone, Default)]
pub struct ExcludeRules {
    patterns: Vec<String>,
}

impl ExcludeRules {
    /// Default rules plus user patterns (e.g. `**/Thumbs.db`).
    pub fn new(user_patterns: Vec<String>) -> Self {
        Self {
            patterns: user_patterns
                .into_iter()
                .map(|pattern| pattern.trim().replace('\\', "/"))
                .filter(|pattern| !pattern.is_empty())
                .collect(),
        }
    }

    /// Whether `rel_path` (relative, `/` separated) should be skipped.
    pub fn is_excluded(&self, rel_path: &str, is_dir: bool) -> bool {
        let path = rel_path.trim_matches('/');
        if path.is_empty() {
            return false;
        }
        let components: Vec<&str> = path.split('/').collect();
        // Vault configuration directory and the reserved remote sync index
        // are never synced.
        if components.contains(&".filebox") || path == ".filebox-index.json" {
            return true;
        }
        // Temporary transfer artifacts are never synced.
        if !is_dir && (path.ends_with(".filebox-part") || path.ends_with(".filebox-tmp")) {
            return true;
        }
        let name = components.last().copied().unwrap_or(path);
        if matches!(name, "Thumbs.db" | ".DS_Store" | "desktop.ini") || name.starts_with("~$") {
            return true;
        }
        if components.iter().any(|component| {
            matches!(*component, "Thumbs.db" | ".DS_Store" | "desktop.ini")
                || component.starts_with("~$")
        }) {
            return true;
        }
        self.patterns
            .iter()
            .any(|pattern| pattern_matches(pattern, path))
    }
}

/// Simple glob matcher supporting `*`, `?` and leading `**/`.
fn pattern_matches(pattern: &str, path: &str) -> bool {
    if let Some(rest) = pattern.strip_prefix("**/") {
        if wildcard(rest, path) {
            return true;
        }
        let mut suffix = path;
        while let Some(index) = suffix.find('/') {
            suffix = &suffix[index + 1..];
            if wildcard(rest, suffix) {
                return true;
            }
        }
        return false;
    }
    wildcard(pattern, path)
}

fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (usize::MAX, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = pi;
            star_ti = ti;
            pi += 1;
        } else if star_pi != usize::MAX {
            pi = star_pi + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_internal_and_temporary_paths() {
        let rules = ExcludeRules::new(vec!["*.bak".into(), "**/cache/**".into()]);
        assert!(rules.is_excluded(".filebox/vault.json", false));
        assert!(rules.is_excluded("a/.filebox/x", false));
        assert!(!rules.is_excluded(".filebox-dir", false));
        assert!(rules.is_excluded("dir/a.filebox-part", false));
        assert!(rules.is_excluded("dir/a.filebox-tmp", false));
        assert!(rules.is_excluded("Thumbs.db", false));
        assert!(rules.is_excluded("dir/.DS_Store", false));
        assert!(rules.is_excluded("~$doc.docx", false));
        assert!(rules.is_excluded("dir/file.bak", false));
        assert!(rules.is_excluded("a/cache/b/c", false));
        assert!(!rules.is_excluded("dir/normal.dat", false));
        assert!(!rules.is_excluded("dir/.filebox-dir", false));
        assert!(rules.is_excluded(".filebox-index.json", false));
    }

    #[test]
    fn glob_patterns_match_suffixes() {
        assert!(pattern_matches("**/Thumbs.db", "a/b/Thumbs.db"));
        assert!(pattern_matches("**/Thumbs.db", "Thumbs.db"));
        assert!(pattern_matches("a/?/c", "a/b/c"));
        assert!(!pattern_matches("a/*/c", "a/b/d"));
    }
}
