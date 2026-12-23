use crate::{Error, Result};
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Worktree {
    pub root: PathBuf,
    /// Shared by all of the repo's worktrees.
    pub main_clone: PathBuf,
}

pub fn worktree_of(dir: &Path) -> Result<Option<Worktree>> {
    // Outside any repo, a missing or old git must not stop a plain cargo run.
    if !may_be_in_repo(dir) {
        return Ok(None);
    }
    // `--path-format` needs git 2.31 (see README).
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--path-format=absolute"])
        .args(["--show-toplevel", "--git-common-dir"])
        // English messages, to recognize "not a git repository".
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| Error::new(format_args!("cannot run git: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("not a git repository") {
            return Ok(None);
        }
        return Err(Error::new(format_args!(
            "git failed to find the repo of {}: {}",
            dir.display(),
            stderr.trim()
        )));
    }
    // The paths name cache entries, so a lossy reading is enough; `cleanup::is_dead` never
    // checks a path that lost bytes.
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    match (lines.next(), lines.next()) {
        (Some(root), Some(common_dir)) => Ok(Some(Worktree {
            root: PathBuf::from(root),
            main_clone: main_clone(Path::new(common_dir)),
        })),
        _ => Err(Error::new(format_args!(
            "unexpected output from git rev-parse: {stdout}"
        ))),
    }
}

/// Whether git could find a repo for `dir`. Walks up as git does, stopping before
/// `GIT_CEILING_DIRECTORIES`. Any doubt says yes, so git still gets asked.
fn may_be_in_repo(dir: &Path) -> bool {
    if env::var_os("GIT_DIR").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    let ceilings: Vec<PathBuf> = env::var_os("GIT_CEILING_DIRECTORIES")
        .map(|v| env::split_paths(&v).collect())
        .unwrap_or_default();
    let mut current = dir;
    loop {
        match current.join(".git").try_exists() {
            Ok(false) => {}
            Ok(true) | Err(_) => return true,
        }
        match current.parent() {
            Some(parent) if !ceilings.iter().any(|c| c == parent) => current = parent,
            _ => return false,
        }
    }
}

/// The parent of a `.git` common dir; a bare repo's common dir itself.
fn main_clone(common_dir: &Path) -> PathBuf {
    match common_dir.parent() {
        Some(parent) if common_dir.file_name().is_some_and(|name| name == ".git") => {
            parent.to_path_buf()
        }
        _ => common_dir.to_path_buf(),
    }
}
