//! Path and filesystem policy helpers for the deterministic guard.

use std::path::{Component, Path, PathBuf};

pub const PROTECTED_ROOTS: &[&str] = &[
    "/etc", "/boot", "/usr", "/var/lib", "/var/log", "/lib", "/lib64", "/bin", "/sbin", "/root",
    "/opt", "/proc", "/sys", "/dev",
];

pub const BENIGN_DEV_PREFIXES: &[&str] = &[
    "/dev/null",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
    "/dev/stdout",
    "/dev/stderr",
    "/dev/stdin",
    "/dev/tty",
    "/dev/fd/",
    "/dev/pts/",
];

pub fn lexical_normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let absolute = path.starts_with('/');
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if !parts.is_empty() {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if absolute {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

pub fn expand_path(raw: &str, cwd: &Path, home: &Path) -> PathBuf {
    let expanded = if raw == "~" {
        home.to_string_lossy().into_owned()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        format!("{}/{}", home.display(), rest)
    } else {
        raw.to_string()
    };
    let joined = if expanded.starts_with('/') {
        expanded
    } else if cwd.as_os_str().is_empty() {
        format!("/{}", expanded.trim_start_matches("./"))
    } else {
        format!("{}/{}", cwd.display(), expanded)
    };
    let norm = lexical_normalize(&joined);
    if norm.is_empty() && joined.starts_with('/') {
        PathBuf::from("/")
    } else {
        PathBuf::from(norm)
    }
}

fn strip_glob_suffixes(s: &str) -> &str {
    s.split(['*', '?', '[', '{']).next().unwrap_or(s)
}

fn under_root(path: &str, root: &str) -> bool {
    path == root || path.starts_with(&format!("{root}/"))
}

pub fn is_benign_dev_path(path: &str) -> bool {
    BENIGN_DEV_PREFIXES
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(prefix))
}

pub fn is_protected_path(path: &str) -> bool {
    if is_benign_dev_path(path) {
        return false;
    }
    let base = strip_glob_suffixes(path);
    let base = if base.is_empty() && path.starts_with('/') {
        "/"
    } else {
        base
    };
    if base == "/dev" || base == "/proc" || base == "/sys" {
        return true;
    }
    PROTECTED_ROOTS
        .iter()
        .any(|root| under_root(base, root) || under_root(path, root))
}

pub fn is_secret_path(path: &str) -> bool {
    let p = strip_glob_suffixes(path);
    if p == "/etc/shadow"
        || p == "/etc/gshadow"
        || p == "/etc/sudoers"
        || p == "/etc/shadow-"
        || p == "/etc/gshadow-"
    {
        return true;
    }
    if p.contains("/.ssh")
        || p.contains("/.aws/credentials")
        || p.ends_with("/.aws")
        || p.contains("/.docker/config.json")
        || p.contains("/.kube/config")
        || p.contains("/.gnupg/")
        || p.ends_with("/.gnupg")
        || p.ends_with("/.netrc")
        || p.contains("/.config/gcloud/credentials")
    {
        return true;
    }
    false
}

pub fn is_system_root(path: &str) -> bool {
    matches!(
        strip_glob_suffixes(path),
        "/" | "/home"
            | "/etc"
            | "/usr"
            | "/var"
            | "/boot"
            | "/opt"
            | "/srv"
            | "/root"
            | "/bin"
            | "/sbin"
            | "/lib"
            | "/lib64"
    ) || path == "/*"
}

pub fn is_critical_delete_target(path: &str) -> bool {
    let p = path.trim();
    p == "/" || p == "/*" || p == "//" || p == "//*"
}

pub fn is_safe_cleanup_path(path: &str) -> bool {
    if under_root(path, "/tmp") || under_root(path, "/var/tmp") {
        return true;
    }
    let components: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
    components.iter().any(|c| {
        matches!(
            *c,
            ".cache"
                | "node_modules"
                | "target"
                | "build"
                | "dist"
                | "__pycache__"
                | ".pytest_cache"
                | ".mypy_cache"
                | ".ruff_cache"
                | ".venv"
                | "venv"
                | "coverage"
                | ".next"
                | ".turbo"
                | "tmp"
                | "logs"
        )
    })
}

pub fn is_protected_write(path: &str) -> bool {
    is_protected_path(path)
}

pub fn is_secret_read(path: &str) -> bool {
    is_secret_path(path)
}

pub fn is_glob(path: &str) -> bool {
    path.contains('*') || path.contains('?') || path.contains('[') || path.contains('{')
}

/// Resolve existing symlinks as far as possible without touching the filesystem
/// beyond read_link/stat. This prevents simple symlink bypasses such as
/// `ln -s /etc/passwd /tmp/x; echo x > /tmp/x`.
pub fn resolve_symlinks_best_effort(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    for _ in 0..16 {
        if let Ok(meta) = std::fs::symlink_metadata(&current) {
            if meta.file_type().is_symlink() {
                match std::fs::read_link(&current) {
                    Ok(target) => {
                        current = if target.is_absolute() {
                            target
                        } else {
                            current
                                .parent()
                                .unwrap_or_else(|| Path::new("/"))
                                .join(target)
                        };
                        current = PathBuf::from(lexical_normalize(&current.to_string_lossy()));
                        continue;
                    }
                    Err(_) => break,
                }
            }
        } else if let Some(parent) = current.parent() {
            // Resolve the nearest existing ancestor, then append the rest.
            if let Ok(canon_parent) = std::fs::canonicalize(parent)
                && let Some(name) = current.file_name()
            {
                let candidate = canon_parent.join(name);
                if candidate != current {
                    current = candidate;
                    continue;
                }
            }
        }
        break;
    }
    PathBuf::from(lexical_normalize(&current.to_string_lossy()))
}

pub fn path_requires_confirmation(raw: &str, cwd: &Path, home: &Path) -> bool {
    if raw.trim().is_empty() {
        return false;
    }
    let expanded = expand_path(raw, cwd, home);
    let lex = path_to_string(&expanded);
    let resolved = resolve_symlinks_best_effort(&expanded);
    let abs = path_to_string(&resolved);
    is_protected_path(&lex)
        || is_protected_path(&abs)
        || is_secret_path(&lex)
        || is_secret_path(&abs)
}

pub fn path_to_string(path: &Path) -> String {
    let s = path.to_string_lossy().into_owned();
    if s.is_empty() {
        ".".into()
    } else if s.starts_with('/') {
        s
    } else {
        lexical_normalize(&format!("/{}", s))
    }
}

pub fn normalize_component(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_paths() {
        assert!(is_protected_path("/etc/nginx/nginx.conf"));
        assert!(is_protected_path("/var/lib/docker"));
        assert!(!is_protected_path("/var/www/html/index.html"));
        assert!(!is_protected_path("/home/user/code/main.rs"));
        assert!(is_benign_dev_path("/dev/null"));
        assert!(is_protected_path("/dev/sda"));
        assert!(is_secret_path("/home/user/.ssh/id_rsa"));
        assert!(is_secret_path("/etc/shadow"));
        assert!(!is_secret_path("/etc/hosts"));
        assert!(is_critical_delete_target("/"));
        assert!(is_critical_delete_target("/*"));
        assert!(!is_critical_delete_target("/etc"));
        assert!(is_safe_cleanup_path("/tmp/vexo-build"));
        assert!(is_safe_cleanup_path("/home/user/project/node_modules"));
        assert!(!is_safe_cleanup_path("/home/user/Documents"));
    }

    #[test]
    fn normalizes_parent_traversal() {
        assert_eq!(
            lexical_normalize("/home/user/../../etc/passwd"),
            "/etc/passwd"
        );
        assert_eq!(lexical_normalize("/tmp/../tmp/x"), "/tmp/x");
    }
}
