//! `clean` and `prune` delete only what the wrapper recorded, never by guessing Cargo's build
//! dir layout, which is going to change.

use crate::layout::{
    BUILD_DIR, GENERATION_FILE, INCREMENTAL_DIR, ISOLATED_DIR, PATH_FILE, TMP_DIR, UNITS_FILE,
    WORKTREES_DIR, is_generation_dir, worktree_dir,
};
use crate::records::{UnitRecord, parse_units};
use crate::{Error, Result, cache, git, key};
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Records are plain text anyone can edit, so a path must lie strictly inside the build dir.
/// `..` is refused before making the path absolute, which on Windows would resolve it.
/// Lexical on purpose: Cargo puts no links in the build dir, so a link there is the user's own
/// (e.g. a folder moved to another disk) and deleting through it is intended.
pub fn may_delete(path: &Path, build_dir: &Path) -> bool {
    if path.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    match (std::path::absolute(path), std::path::absolute(build_dir)) {
        (Ok(path), Ok(build_dir)) => path != build_dir && path.starts_with(build_dir),
        _ => false,
    }
}

/// Without an extra filename, the name alone would also match other builds of the crate.
pub fn matches(record: &UnitRecord, file_name: &OsStr) -> bool {
    !record.extra_filename.is_empty()
        && file_name
            .to_string_lossy()
            .contains(&format!("{}{}", record.name, record.extra_filename))
}

/// Only a folder known to be gone counts: without a readable `path` file the entry may be
/// mid-creation or made by a version that didn't record it, and a folder that can't be checked
/// may still exist. U+FFFD replaced bytes git printed that weren't UTF-8, so checking that path
/// would check a different one.
pub fn is_dead(dir: &Path, keys: &[fn(&Path) -> String]) -> bool {
    gone_path(dir, keys).is_some()
}

/// The recorded path, if the folder is known to be gone. A relative path can't be checked
/// (MSYS git prints `/c/src/app`, which has no drive on Windows), and a missing parent means a
/// volume is unmounted, not deleted. The folder must be named for its path, so a `path` file
/// edited to point elsewhere can't take a sibling's folder with it. `keys` lists the namings
/// the folder may have: a repo folder is either a repo's or a standalone build's.
fn gone_path(dir: &Path, keys: &[fn(&Path) -> String]) -> Option<PathBuf> {
    let recorded = fs::read_to_string(dir.join(PATH_FILE)).ok()?;
    if recorded.is_empty() || recorded.contains('\u{FFFD}') {
        return None;
    }
    let path = PathBuf::from(recorded);
    let parent_exists = path
        .parent()
        .is_some_and(|parent| matches!(parent.try_exists(), Ok(true)));
    let named_for_path = keys
        .iter()
        .any(|key_of| dir.file_name() == Some(OsStr::new(&key_of(&path))));
    let gone = path.is_absolute()
        && parent_exists
        && named_for_path
        && matches!(path.try_exists(), Ok(false));
    gone.then_some(path)
}

/// `CARGO_WTCACHE_DIR` is used as-is, so a misconfigured root may hold the user's own folders.
pub fn is_repo_folder(dir: &Path) -> bool {
    dir.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(key::is_repo_key)
        && dir.join(BUILD_DIR).is_dir()
        && dir.join(WORKTREES_DIR).is_dir()
}

pub(crate) fn clean(root: &Path, repo_key: &str, worktree_id: &str) -> Result<String> {
    let worktree = worktree_dir(root, repo_key, worktree_id);
    if !worktree.is_dir() {
        return Ok("nothing to clean: this worktree has no cached data".to_owned());
    }
    // First: if anything below fails, the next build still rebuilds the own crates.
    let generation_file = worktree.join(GENERATION_FILE);
    let generation = cache::read_generation(&generation_file)? + 1;
    cache::write_generation(&generation_file, generation)?;

    let mut freed = delete_records(&worktree, &root.join(repo_key).join(BUILD_DIR));
    let units_file = worktree.join(UNITS_FILE);
    fs::write(&units_file, "").map_err(|e| {
        Error::new(format_args!(
            "cannot truncate {}: {e}",
            units_file.display()
        ))
    })?;
    // Only this worktree builds in `isolated/`, in a target dir this tool chose, so all of it goes.
    freed += [INCREMENTAL_DIR, TMP_DIR, ISOLATED_DIR]
        .into_iter()
        .map(|dir| remove(&worktree.join(dir)))
        .sum::<u64>();
    let current = format!("g{generation}");
    freed += entries(&worktree)
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| is_generation_dir(name) && name != current.as_str())
        })
        .map(|old| remove(&old))
        .sum::<u64>();
    Ok(format!(
        "cleaned this worktree's own crates, incremental data, temp files and separate build folder: \
         {freed} bytes freed"
    ))
}

pub(crate) fn prune(root: &Path) -> String {
    let (mut worktrees, mut repos, mut freed) = (0, 0, 0);
    for repo in entries(root).filter(|dir| is_repo_folder(dir)) {
        let all_worktrees = repo.join(WORKTREES_DIR);
        let build_dir = repo.join(BUILD_DIR);
        let main_clone = fs::read_to_string(repo.join(PATH_FILE))
            .ok()
            .map(PathBuf::from)
            .filter(|clone| clone.is_absolute() && clone.is_dir());
        for worktree in entries(&all_worktrees) {
            let Some(recorded) = gone_path(&worktree, &[key::worktree_id]) else {
                continue;
            };
            if !git_agrees_gone(&recorded, main_clone.as_deref()) {
                continue;
            }
            freed += delete_records(&worktree, &build_dir);
            freed += remove_dead(&worktree, &[PATH_FILE]);
            if !worktree.exists() {
                worktrees += 1;
            }
        }
        // While the main clone exists more worktrees are coming, and they reuse `build/`.
        let repo_gone = is_dead(&repo, &[key::repo_key, key::standalone_key]);
        if repo_gone && entries(&all_worktrees).next().is_none() {
            // A half-deleted repo folder is retried only while `is_repo_folder` still sees it.
            freed += remove_dead(&repo, &[BUILD_DIR, WORKTREES_DIR, PATH_FILE]);
            if !repo.exists() {
                repos += 1;
            }
        }
    }
    if worktrees == 0 && repos == 0 {
        return "nothing to prune: every cached worktree still exists".to_owned();
    }
    format!("pruned {worktrees} worktree(s) and {repos} repo folder(s): {freed} bytes freed")
}

/// Git has the last word on a worktree whose folder is gone: a locked one is kept, and so is one
/// git still lists as live. Without a main clone there is nothing to ask, and a main clone git
/// can't read keeps the worktree, as nothing is known about it.
fn git_agrees_gone(recorded: &Path, main_clone: Option<&Path>) -> bool {
    let Some(clone) = main_clone else {
        return true;
    };
    let Some(listed) = git::list_worktrees(clone) else {
        return false;
    };
    listed
        .iter()
        .find(|entry| entry.path.as_path() == recorded)
        .is_none_or(|entry| entry.prunable && !entry.locked)
}

/// `last` goes after everything else, in order, each only once everything before it is gone:
/// without `path` a half-deleted folder is never retried.
fn remove_dead(dir: &Path, last: &[&str]) -> u64 {
    let mut freed = 0;
    for i in 0..=last.len() {
        let doomed = |entry: &PathBuf| !last[i..].iter().any(|name| entry.ends_with(name));
        freed += entries(dir)
            .filter(doomed)
            .map(|entry| remove(&entry))
            .sum::<u64>();
        if entries(dir).any(|entry| doomed(&entry)) {
            return freed;
        }
    }
    freed + remove(dir)
}

/// A missing `units` file means nothing was recorded.
fn delete_records(worktree: &Path, build_dir: &Path) -> u64 {
    let units = fs::read_to_string(worktree.join(UNITS_FILE)).unwrap_or_default();
    parse_units(&units)
        .iter()
        .map(|record| delete_record(record, build_dir))
        .sum()
}

fn delete_record(record: &UnitRecord, build_dir: &Path) -> u64 {
    let outputs = entries(&record.out_dir)
        .filter(|path| path.file_name().is_some_and(|name| matches(record, name)));
    // The build script's run folder: OUT_DIR is only its `out` subfolder.
    let run_dir = record.out_dir_env.as_deref().and_then(Path::parent);
    outputs
        .chain(run_dir.map(Path::to_path_buf))
        .filter(|path| may_delete(path, build_dir))
        .map(|path| remove(&path))
        .sum()
}

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
}

/// Bytes of the files actually deleted. Failures are skipped (e.g. a wrapper copy still running
/// on Windows) and retried by the next `clean` or `prune`.
fn remove(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    if metadata.is_dir() {
        let freed = entries(path).map(|entry| remove(&entry)).sum();
        let _ = fs::remove_dir(path);
        freed
    // Windows sees a directory link or junction as a link but deletes it only with `remove_dir`,
    // which removes the link, never its target.
    } else if fs::remove_file(path)
        .or_else(|_| fs::remove_dir(path))
        .is_ok()
    {
        metadata.len()
    } else {
        0
    }
}
