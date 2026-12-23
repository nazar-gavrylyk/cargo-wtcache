use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Worktree {
    pub root: PathBuf,
    /// Shared by all of the repo's worktrees.
    pub main_clone: PathBuf,
}

pub fn worktree_of(dir: &Path) -> Result<Option<Worktree>> {
    let Some(root) = rev_parse(dir, "--show-toplevel")? else {
        return Ok(None);
    };
    let Some(common_dir) = rev_parse(dir, "--git-common-dir")? else {
        return Ok(None);
    };
    Ok(Some(Worktree {
        root,
        main_clone: main_clone(&common_dir),
    }))
}

/// One query per call: a path may contain newlines, so output is never split into lines.
/// Only git's final newline goes.
fn rev_parse(dir: &Path, query: &str) -> Result<Option<PathBuf>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--path-format=absolute", query])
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
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let path = stdout.strip_suffix('\n').unwrap_or(&stdout);
    Ok(Some(PathBuf::from(path)))
}

/// A worktree as `git worktree list` reports it. Git keeps listing a locked worktree after its
/// folder is gone, and marks an unlocked one `prunable`.
pub struct Listed {
    pub path: PathBuf,
    pub locked: bool,
    pub prunable: bool,
}

/// `None` when git can't say. A dir that isn't a repo (a standalone build's) lists nothing.
/// `-z` keeps paths with newlines whole: fields end in NUL and entries are separated by an
/// empty field.
pub fn list_worktrees(main_clone: &Path) -> Option<Vec<Listed>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(main_clone)
        .args(["worktree", "list", "--porcelain", "-z"])
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return stderr
            .contains("not a git repository")
            .then(Vec::new);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut listed: Vec<Listed> = Vec::new();
    for field in stdout.split('\0') {
        if let Some(path) = field.strip_prefix("worktree ") {
            listed.push(Listed {
                path: PathBuf::from(path),
                locked: false,
                prunable: false,
            });
        } else if let Some(entry) = listed.last_mut() {
            if field == "locked" || field.starts_with("locked ") {
                entry.locked = true;
            } else if field == "prunable" || field.starts_with("prunable ") {
                entry.prunable = true;
            }
        }
    }
    Some(listed)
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
