//! Repository ownership trust (`safe.directory`).
//!
//! Git and libgit2 refuse to open a repository whose files are owned by a
//! different account than the current user (CVE-2022-24765). On Windows this
//! also hits folders the user considers their own: folders created by an
//! elevated process (owned by Administrators), copied from another machine,
//! on FAT/exFAT drives or network shares, or created from WSL. Opening them
//! needs a `safe.directory` entry in the global git config, which both libgit2
//! and the git CLI honour. The app only adds one after the user confirms.

use std::path::{Path, PathBuf};

use crate::ipc::error::{AppError, AppResult, ErrorKind};

/// The `safe.directory` value git expects for `path`: absolute, forward
/// slashes, no trailing slash, and the `%(prefix)/` marker for UNC paths.
pub fn safe_directory_value(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('\\', "/");
    // `\\?\C:\x` (verbatim) and `\\?\UNC\server\share` from canonicalize().
    if let Some(rest) = s.strip_prefix("//?/UNC/") {
        s = format!("//{rest}");
    } else if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_string();
    }
    while s.len() > 1 && s.ends_with('/') && !s.ends_with(":/") {
        s.pop();
    }
    if s.starts_with("//") {
        // Git treats a value starting with `//` as relative to its install
        // prefix unless it is spelled `%(prefix)//server/share`.
        s = format!("%(prefix)/{s}");
    }
    s
}

/// Adds `value` to `safe.directory` in the config file at `config_path`
/// (created if missing). Returns false when the value was already present.
pub fn add_safe_directory(config_path: &Path, value: &str) -> AppResult<bool> {
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if !config_path.exists() {
        std::fs::write(config_path, b"")?;
    }
    let mut cfg = git2::Config::open(config_path)?;
    if existing(&cfg)?.iter().any(|v| v == value) {
        return Ok(false);
    }
    // A regexp no existing value matches appends a new entry.
    cfg.set_multivar("safe.directory", "^$", value)?;
    Ok(true)
}

fn existing(cfg: &git2::Config) -> AppResult<Vec<String>> {
    let mut out = Vec::new();
    let mut entries = match cfg.multivar("safe.directory", None) {
        Ok(e) => e,
        Err(e) if e.code() == git2::ErrorCode::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    while let Some(entry) = entries.next() {
        if let Ok(v) = entry?.value() {
            out.push(v.to_string());
        }
    }
    Ok(out)
}

/// The global git config file the CLI and libgit2 both read (`~/.gitconfig`).
pub fn global_config_path() -> AppResult<PathBuf> {
    if let Ok(p) = git2::Config::find_global() {
        return Ok(p);
    }
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| AppError::new(ErrorKind::Io, "cannot locate the home directory"))?;
    Ok(PathBuf::from(home).join(".gitconfig"))
}

/// The folders to trust for a path the user picked: the repository's working
/// tree (or git dir when bare) found by walking up, plus the picked folder.
pub fn trust_targets(path: &Path) -> Vec<PathBuf> {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = Vec::new();
    // discover_path only locates `.git`; it does not check ownership.
    if let Ok(git_dir) = git2::Repository::discover_path(&abs, None::<&Path>) {
        let git_dir = git_dir.components().collect::<PathBuf>();
        let root = if git_dir.file_name().is_some_and(|n| n == ".git") {
            git_dir.parent().map(Path::to_path_buf).unwrap_or(git_dir)
        } else {
            git_dir
        };
        out.push(root);
    }
    if !out.iter().any(|p| p == &abs) {
        out.push(abs);
    }
    out
}

/// Marks the repository at `path` as trusted in `config_path`. Returns the
/// values that were added.
pub fn trust(config_path: &Path, path: &Path) -> AppResult<Vec<String>> {
    let mut added = Vec::new();
    for target in trust_targets(path) {
        let value = safe_directory_value(&target);
        if add_safe_directory(config_path, &value)? {
            added.push(value);
        }
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_use_forward_slashes_and_unc_prefix() {
        assert_eq!(
            safe_directory_value(Path::new(r"C:\Users\me\repo\")),
            "C:/Users/me/repo"
        );
        assert_eq!(
            safe_directory_value(Path::new(r"\\?\C:\Users\me\repo")),
            "C:/Users/me/repo"
        );
        assert_eq!(
            safe_directory_value(Path::new(r"\\server\share\repo")),
            "%(prefix)///server/share/repo"
        );
        assert_eq!(
            safe_directory_value(Path::new(r"\\?\UNC\server\share\repo")),
            "%(prefix)///server/share/repo"
        );
        assert_eq!(
            safe_directory_value(Path::new("/home/me/repo/")),
            "/home/me/repo"
        );
        assert_eq!(safe_directory_value(Path::new("/")), "/");
        assert_eq!(safe_directory_value(Path::new("D:/")), "D:/");
    }

    #[test]
    fn adds_once_and_keeps_other_entries() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("nested").join(".gitconfig");
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(&cfg, "[user]\n\tname = Me\n[safe]\n\tdirectory = /other\n").unwrap();

        assert!(add_safe_directory(&cfg, "/home/me/repo").unwrap());
        assert!(!add_safe_directory(&cfg, "/home/me/repo").unwrap());

        let text = std::fs::read_to_string(&cfg).unwrap();
        assert!(text.contains("name = Me"), "{text}");
        assert!(text.contains("directory = /other"), "{text}");
        assert_eq!(
            text.matches("directory = /home/me/repo").count(),
            1,
            "{text}"
        );
    }

    #[test]
    fn creates_a_missing_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("home").join(".gitconfig");
        assert!(add_safe_directory(&cfg, "/r").unwrap());
        assert!(std::fs::read_to_string(&cfg)
            .unwrap()
            .contains("directory = /r"));
    }

    #[test]
    fn targets_the_repository_root_for_a_subfolder() {
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        let sub = dir.path().join("src");
        std::fs::create_dir(&sub).unwrap();
        let targets = trust_targets(&sub);
        assert_eq!(targets.len(), 2, "{targets:?}");
        // libgit2 reports the long path; Windows temp dirs may use 8.3 names.
        assert!(targets[0].join(".git").is_dir(), "{targets:?}");
        assert_eq!(targets[0].file_name(), dir.path().file_name());
        assert_eq!(targets[1], std::path::absolute(&sub).unwrap());
    }
}
