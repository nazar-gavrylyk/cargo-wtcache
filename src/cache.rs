use crate::layout::{LOCK_FILE, WorktreePaths};
use crate::{Error, Result, records};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

/// Builds hold the worktree's lock shared, so they still run together; `clean` takes it
/// exclusively, so it never deletes a wrapper copy, output or record under a running build.
/// The lock is held as long as the returned file is open, which for a build is the whole run.
pub fn lock_worktree(worktree: &Path, exclusive: bool) -> Result<File> {
    create_dir(worktree)?;
    let path = worktree.join(LOCK_FILE);
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .open(&path)
        .map_err(|e| cannot_lock(&path, e))?;
    let attempt = if exclusive {
        file.try_lock()
    } else {
        file.try_lock_shared()
    };
    match attempt {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            eprintln!("cargo-wtcache: waiting for a build or clean in this worktree to finish");
            let waited = if exclusive {
                file.lock()
            } else {
                file.lock_shared()
            };
            waited.map_err(|e| cannot_lock(&path, e))?;
        }
        Err(TryLockError::Error(e)) => return Err(cannot_lock(&path, e)),
    }
    Ok(file)
}

fn cannot_lock(path: &Path, error: io::Error) -> Error {
    Error::new(format_args!("cannot lock {}: {error}", path.display()))
}

pub fn prepare(paths: &WorktreePaths, worktree_root: &Path, main_clone: &Path) -> Result<()> {
    create_dir(&paths.build_dir)?;
    create_dir(&paths.isolated_dir)?;
    record_path(&paths.repo_path_file, main_clone)?;
    record_path(&paths.path_file, worktree_root)?;
    install_wrappers(&[&paths.rustc_wrapper, &paths.clippy_wrapper])
}

/// A missing or empty file is generation 0.
pub fn read_generation(file: &Path) -> Result<u32> {
    let contents = match fs::read_to_string(file) {
        Ok(contents) => contents,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => {
            return Err(Error::new(format_args!(
                "cannot read {}: {e}",
                file.display()
            )));
        }
    };
    records::parse_generation(&contents).ok_or_else(|| {
        Error::new(format_args!(
            "invalid generation {:?} in {}; expected a whole number",
            contents.trim(),
            file.display()
        ))
    })
}

pub fn write_generation(file: &Path, generation: u32) -> Result<()> {
    let contents = generation.to_string();
    replace_file(file, contents.as_bytes(), |temp| fs::write(temp, &contents))
        .map_err(|e| cannot_write(file, e))
}

fn record_path(path_file: &Path, path: &Path) -> Result<()> {
    let path = path.to_string_lossy();
    if fs::read_to_string(path_file).is_ok_and(|recorded| recorded == path) {
        return Ok(());
    }
    replace_file(path_file, path.as_bytes(), |temp| {
        fs::write(temp, path.as_bytes())
    })
    .map_err(|e| cannot_write(path_file, e))
}

fn install_wrappers(wrappers: &[&Path]) -> Result<()> {
    let exe = std::env::current_exe()
        .map_err(|e| Error::new(format_args!("cannot find the running executable: {e}")))?;
    let exe_bytes = fs::read(&exe)
        .map_err(|e| Error::new(format_args!("cannot read {}: {e}", exe.display())))?;
    for wrapper in wrappers {
        if let Some(dir) = wrapper.parent() {
            create_dir(dir)?;
        }
        // By content only: file times say nothing about which version a copy is.
        if fs::read(wrapper).is_ok_and(|bytes| bytes == exe_bytes) {
            continue;
        }
        replace_file(wrapper, &exe_bytes, |temp| fs::copy(&exe, temp).map(drop))
            .map_err(|e| cannot_write(wrapper, e))?;
    }
    Ok(())
}

/// Temp file + rename, so no concurrent launcher or running copy sees a half-written file.
/// A failed rename is fine if `dest` already holds `expected` (a racing launcher won, or
/// Windows can't replace a running copy).
fn replace_file(
    dest: &Path,
    expected: &[u8],
    fill: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let mut temp_name = dest.file_name().unwrap_or_default().to_owned();
    temp_name.push(format!(".{}.tmp", std::process::id()));
    let temp = dest.with_file_name(temp_name);
    fill(&temp)
        .and_then(|()| fs::rename(&temp, dest))
        .or_else(|e| {
            let _ = fs::remove_file(&temp);
            if fs::read(dest).is_ok_and(|bytes| bytes == expected) {
                Ok(())
            } else {
                Err(e)
            }
        })
}

pub fn create_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)
        .map_err(|e| Error::new(format_args!("cannot create {}: {e}", dir.display())))
}

fn cannot_write(path: &Path, error: io::Error) -> Error {
    Error::new(format_args!("cannot write {}: {error}", path.display()))
}
