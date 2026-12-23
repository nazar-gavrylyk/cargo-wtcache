//! `clean` and `prune` delete only what the wrapper recorded, never by guessing Cargo's build
//! dir layout, which is going to change.

use crate::layout::{
    BUILD_DIR, GENERATION_FILE, INCREMENTAL_DIR, ISOLATED_DIR, PATH_FILE, TMP_DIR, UNITS_FILE,
    WORKTREES_DIR, is_generation_dir, worktree_dir,
};
use crate::records::{UnitRecord, format_units, parse_units};
use crate::{Error, Result, cache, key};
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

/// Cargo's run folder of a build script, `<profile>/build/<package>-<hash>`. A record cut short
/// can name any folder, so this shape is checked before the folder is deleted.
fn is_build_script_run_dir(dir: &Path) -> bool {
    dir.parent().and_then(Path::file_name) == Some(OsStr::new("build"))
        && dir
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(is_package_hash)
}

/// Cargo names a package's build dirs `<package>-<16 hex digits>`.
fn is_package_hash(name: &str) -> bool {
    name.rsplit_once('-').is_some_and(|(package, hash)| {
        !package.is_empty() && hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

/// Only a folder known to be gone counts: without a readable `path` file the entry may be
/// mid-creation or made by a version that didn't record it, and a folder that can't be checked
/// may still exist. U+FFFD replaced bytes git printed that weren't UTF-8, so checking that path
/// would check a different one.
pub fn is_dead(dir: &Path) -> bool {
    match fs::read_to_string(dir.join(PATH_FILE)) {
        Ok(path) if !path.is_empty() && !path.contains('\u{FFFD}') => {
            matches!(Path::new(&path).try_exists(), Ok(false))
        }
        _ => false,
    }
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

    let deleted = delete_records(&worktree, &root.join(repo_key).join(BUILD_DIR));
    write_units(&worktree.join(UNITS_FILE), &deleted.kept)?;
    let mut freed = deleted.freed;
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
         {freed} bytes freed{}",
        kept_note(deleted.kept.len(), "clean")
    ))
}

pub(crate) fn prune(root: &Path) -> String {
    let (mut worktrees, mut repos, mut freed, mut kept) = (0, 0, 0, 0);
    for repo in entries(root).filter(|dir| is_repo_folder(dir)) {
        let all_worktrees = repo.join(WORKTREES_DIR);
        let build_dir = repo.join(BUILD_DIR);
        for worktree in entries(&all_worktrees).filter(|dir| is_dead(dir)) {
            let deleted = delete_records(&worktree, &build_dir);
            freed += deleted.freed;
            kept += deleted.kept.len();
            if deleted.kept.is_empty() {
                freed += remove_dead(&worktree, &[UNITS_FILE, PATH_FILE]);
            // The records that kept a file stay with `path`, so the next prune retries them.
            } else if write_units(&worktree.join(UNITS_FILE), &deleted.kept).is_ok() {
                freed += remove_except(&worktree, &[UNITS_FILE, PATH_FILE]);
            }
            if !worktree.exists() {
                worktrees += 1;
            }
        }
        // While the main clone exists more worktrees are coming, and they reuse `build/`.
        if is_dead(&repo) && entries(&all_worktrees).next().is_none() {
            // A half-deleted repo folder is retried only while `is_repo_folder` still sees it.
            freed += remove_dead(&repo, &[BUILD_DIR, WORKTREES_DIR, PATH_FILE]);
            if !repo.exists() {
                repos += 1;
            }
        }
    }
    if worktrees == 0 && repos == 0 && kept == 0 {
        return "nothing to prune: every cached worktree still exists".to_owned();
    }
    format!(
        "pruned {worktrees} worktree(s) and {repos} repo folder(s): {freed} bytes freed{}",
        kept_note(kept, "prune")
    )
}

/// Says so when a deletion failed, so a failure is not reported as success.
fn kept_note(kept: usize, command: &str) -> String {
    if kept == 0 {
        return String::new();
    }
    format!(
        "; {kept} unit(s) could not be fully deleted and will be retried by the next {command}"
    )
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

/// Deletes what `dir` holds except the entries named in `keep`.
fn remove_except(dir: &Path, keep: &[&str]) -> u64 {
    entries(dir)
        .filter(|entry| !keep.iter().any(|name| entry.ends_with(name)))
        .map(|entry| remove(&entry))
        .sum()
}

/// What `delete_records` left behind.
struct Deleted {
    freed: u64,
    /// The records that still have a file on disk. They stay in `units` for the next run.
    kept: Vec<UnitRecord>,
}

/// A missing `units` file means nothing was recorded.
fn delete_records(worktree: &Path, build_dir: &Path) -> Deleted {
    let units = fs::read_to_string(worktree.join(UNITS_FILE)).unwrap_or_default();
    let mut deleted = Deleted {
        freed: 0,
        kept: Vec::new(),
    };
    for record in parse_units(&units) {
        let (freed, left) = delete_record(&record, build_dir);
        deleted.freed += freed;
        if left {
            deleted.kept.push(record);
        }
    }
    deleted
}

/// The bytes freed, and whether a file the record names is still there afterwards.
fn delete_record(record: &UnitRecord, build_dir: &Path) -> (u64, bool) {
    let outputs = entries(&record.out_dir)
        .filter(|path| path.file_name().is_some_and(|name| matches(record, name)));
    // The build script's run folder: OUT_DIR is only its `out` subfolder.
    let run_dir = record
        .out_dir_env
        .as_deref()
        .and_then(Path::parent)
        .filter(|dir| is_build_script_run_dir(dir));
    let doomed: Vec<PathBuf> = outputs
        .chain(run_dir.map(Path::to_path_buf))
        .filter(|path| may_delete(path, build_dir))
        .collect();
    let freed = doomed.iter().map(|path| remove(path)).sum::<u64>();
    let left = doomed
        .iter()
        .any(|path| fs::symlink_metadata(path).is_ok());
    (freed, left)
}

/// Rewrites the worktree's `units` as `records`, so a record is only dropped once its files are.
fn write_units(units_file: &Path, records: &[UnitRecord]) -> Result<()> {
    fs::write(units_file, format_units(records)).map_err(|e| {
        Error::new(format_args!(
            "cannot write {}: {e}",
            units_file.display()
        ))
    })
}

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
}

/// Bytes of the files actually deleted. A failure is skipped (e.g. a wrapper copy still running
/// on Windows): the record of the file stays in `units`, so the next `clean` or `prune` retries.
fn remove(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    allow_removal(path, &metadata);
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

/// Windows won't delete a read-only file, so the attribute goes first. A link's attribute is its
/// target's, which must not change.
#[cfg(windows)]
fn allow_removal(path: &Path, metadata: &fs::Metadata) {
    use std::os::windows::fs::MetadataExt;
    const REPARSE_POINT: u32 = 0x400;
    if metadata.file_attributes() & REPARSE_POINT == 0 && metadata.permissions().readonly() {
        let mut permissions = metadata.permissions();
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
}

#[cfg(not(windows))]
fn allow_removal(_path: &Path, _metadata: &fs::Metadata) {}
