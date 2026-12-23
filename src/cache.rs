use crate::layout::WorktreePaths;
use crate::{Error, Result, records};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const TEMP_ATTEMPTS: u32 = 100;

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
    create_temp(dest)
        .and_then(|temp| {
            fill(&temp)
                .and_then(|()| fs::rename(&temp, dest))
                .inspect_err(|_| {
                    let _ = fs::remove_file(&temp);
                })
        })
        .or_else(|e| {
            if fs::read(dest).is_ok_and(|bytes| bytes == expected) {
                Ok(())
            } else {
                Err(e)
            }
        })
}

/// Another container can share this cache with the same pid, so the name is never reused:
/// `create_new` claims it, and a clash just tries the next suffix.
fn create_temp(dest: &Path) -> io::Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let mut attempt = 0;
    loop {
        let mut temp_name = dest.file_name().unwrap_or_default().to_owned();
        temp_name.push(format!(".{}.{nanos}.{attempt}.tmp", std::process::id()));
        let temp = dest.with_file_name(temp_name);
        match fs::OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(_) => return Ok(temp),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < TEMP_ATTEMPTS => {
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

pub fn create_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)
        .map_err(|e| Error::new(format_args!("cannot create {}: {e}", dir.display())))
}

fn cannot_write(path: &Path, error: io::Error) -> Error {
    Error::new(format_args!("cannot write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::replace_file;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Another container with the same pid may own `<name>.<pid>.tmp`; it must survive.
    #[test]
    fn replace_file_does_not_touch_a_pid_named_temp_it_did_not_create() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "cargo-wtcache-replace-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("generation");
        let sentinel = dir.join(format!("generation.{}.tmp", std::process::id()));
        fs::write(&sentinel, b"sentinel").unwrap();

        replace_file(&dest, b"7", |temp| fs::write(temp, b"7")).unwrap();

        assert_eq!(fs::read(&sentinel).unwrap(), b"sentinel");
        assert_eq!(fs::read(&dest).unwrap(), b"7");
        fs::remove_dir_all(&dir).unwrap();
    }
}
