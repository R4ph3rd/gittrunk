//! A repository owned by another account is reported as `UntrustedRepo` and
//! opens once it is trusted through `safe.directory`.
//!
//! Reproducing the ownership mismatch needs `chown`, so the test only runs
//! as root on Unix (CI containers, this repo's dev containers) and is a no-op
//! elsewhere. It lives in its own test binary because it points libgit2's
//! global config search path at a temporary directory for the whole process.

#[cfg(unix)]
#[test]
fn foreign_owned_repo_opens_after_trust() {
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    use gittrunk_lib::git::libgit::LibGit;
    use gittrunk_lib::git::service::GitService;
    use gittrunk_lib::git::trust;
    use gittrunk_lib::ipc::error::ErrorKind;

    fn chown_tree(path: &Path, uid: u32) {
        std::os::unix::fs::lchown(path, Some(uid), Some(uid)).unwrap();
        if path.is_dir() && !path.is_symlink() {
            for entry in std::fs::read_dir(path).unwrap() {
                chown_tree(&entry.unwrap().path(), uid);
            }
        }
    }

    let home = tempfile::tempdir().unwrap();
    if std::fs::metadata(home.path()).unwrap().uid() != 0 {
        eprintln!("skipped: needs root to create a repository owned by another user");
        return;
    }
    // libgit2 reads `safe.directory` from the global config only.
    unsafe {
        git2::opts::set_search_path(git2::ConfigLevel::Global, home.path()).unwrap();
        git2::opts::set_search_path(git2::ConfigLevel::XDG, home.path()).unwrap();
        git2::opts::set_search_path(git2::ConfigLevel::System, home.path()).unwrap();
    }
    let config = home.path().join(".gitconfig");

    let dir = tempfile::tempdir().unwrap();
    let repo_path = dir.path().join("repo");
    git2::Repository::init(&repo_path).unwrap();
    std::fs::create_dir(repo_path.join("sub")).unwrap();
    chown_tree(&repo_path, 1234);

    let err = LibGit
        .open(&repo_path)
        .err()
        .expect("foreign-owned repo must be refused");
    assert_eq!(err.kind, ErrorKind::UntrustedRepo, "{err:?}");
    let err = LibGit
        .open(&repo_path.join("sub"))
        .err()
        .expect("subfolder too");
    assert_eq!(err.kind, ErrorKind::UntrustedRepo, "{err:?}");

    // Trusting from a subfolder trusts the repository root.
    let added = trust::trust(&config, &repo_path.join("sub")).unwrap();
    assert!(!added.is_empty());
    assert!(LibGit.open(&repo_path).is_ok(), "trusted repo opens");
    assert!(
        LibGit.open(&repo_path.join("sub")).is_ok(),
        "trusted subfolder opens"
    );

    // Trusting again adds nothing.
    assert!(trust::trust(&config, &repo_path).unwrap().is_empty());
}
