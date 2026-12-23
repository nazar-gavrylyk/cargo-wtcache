mod common;

use cargo_wtcache::cleanup::{is_dead, is_repo_folder, matches, may_delete};
use cargo_wtcache::records::UnitRecord;
use common::scratch_dir;
use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;

fn build_dir() -> PathBuf {
    std::env::temp_dir()
        .join("cache")
        .join("repo")
        .join("build")
}

#[test]
fn paths_inside_the_build_dir_may_be_deleted() {
    let build = build_dir();
    assert!(may_delete(&build.join("debug").join("deps"), &build));
    assert!(may_delete(
        &build
            .join("debug")
            .join("build")
            .join("app-0123456789abcdef"),
        &build
    ));
}

#[test]
fn the_build_dir_itself_and_paths_outside_it_may_not_be_deleted() {
    let build = build_dir();
    let repo = build.parent().unwrap();
    for path in [
        build.clone(),
        repo.to_path_buf(),
        repo.join("wt").join("0123456789abcdef"),
        // Shares the build dir's name as a text prefix only.
        repo.join("build2").join("debug"),
        std::env::temp_dir().join("elsewhere"),
    ] {
        assert!(!may_delete(&path, &build), "{}", path.display());
    }
}

#[test]
fn a_path_with_a_parent_component_may_not_be_deleted() {
    let build = build_dir();
    for path in [
        build.join("..").join("wt"),
        build.join("debug").join("..").join("deps"),
    ] {
        assert!(!may_delete(&path, &build), "{}", path.display());
    }
}

fn record(name: &str, extra_filename: &str) -> UnitRecord {
    UnitRecord {
        name: name.to_owned(),
        extra_filename: extra_filename.to_owned(),
        out_dir: build_dir().join("debug").join("deps"),
        out_dir_env: None,
    }
}

#[test]
fn files_containing_the_name_and_extra_filename_belong_to_the_record() {
    let app = record("app", "-c82f41ec4708e271");
    for name in [
        "libapp-c82f41ec4708e271.rlib",
        "libapp-c82f41ec4708e271.rmeta",
        "app-c82f41ec4708e271.d",
        "app-c82f41ec4708e271",
        "app-c82f41ec4708e271.exe",
        "app-c82f41ec4708e271.pdb",
    ] {
        assert!(matches(&app, OsStr::new(name)), "{name}");
    }
}

#[test]
fn files_of_another_build_do_not_belong_to_the_record() {
    let app = record("app", "-c82f41ec4708e271");
    for name in [
        "libapp-0000000000000000.rlib",
        "app.d",
        "libother-c82f41ec4708e271.rlib",
    ] {
        assert!(!matches(&app, OsStr::new(name)), "{name}");
    }
}

#[test]
fn a_record_without_extra_filename_owns_no_file() {
    let app = record("app", "");
    for name in [
        "app",
        "app.d",
        "libapp.rlib",
        "libapp-c82f41ec4708e271.rlib",
    ] {
        assert!(!matches(&app, OsStr::new(name)), "{name}");
    }
}

#[test]
fn a_worktree_whose_folder_is_gone_is_dead() {
    let dir = scratch_dir("cleanup-dead");
    let wt = dir.join("wt");
    fs::create_dir(&wt).unwrap();
    fs::write(wt.join("path"), dir.join("gone").to_str().unwrap()).unwrap();
    assert!(is_dead(&wt));
}

#[test]
fn a_worktree_whose_folder_exists_is_alive() {
    let dir = scratch_dir("cleanup-alive");
    let wt = dir.join("wt");
    fs::create_dir(&wt).unwrap();
    fs::write(wt.join("path"), dir.to_str().unwrap()).unwrap();
    assert!(!is_dead(&wt));
}

#[test]
fn a_worktree_without_a_path_file_is_left_alone() {
    // It may be mid-creation by a launcher that hasn't written the file yet.
    let wt = scratch_dir("cleanup-no-path");
    assert!(!is_dead(&wt));
}

#[test]
fn a_worktree_with_an_empty_path_file_is_left_alone() {
    let wt = scratch_dir("cleanup-empty-path");
    fs::write(wt.join("path"), "").unwrap();
    assert!(!is_dead(&wt));
}

fn folder_with(scratch: &str, name: &str, subfolders: &[&str]) -> PathBuf {
    let dir = scratch_dir(scratch).join(name);
    for sub in subfolders {
        fs::create_dir_all(dir.join(sub)).unwrap();
    }
    dir
}

#[test]
fn a_key_named_folder_with_build_and_wt_is_a_repo_folder() {
    for name in ["app-0123456789abcdef", "0123456789abcdef"] {
        assert!(
            is_repo_folder(&folder_with("cleanup-repo-folder", name, &["build", "wt"])),
            "{name}"
        );
    }
}

#[test]
fn user_folders_in_a_misconfigured_root_are_not_repo_folders() {
    // A cache root set to e.g. `~/code` may hold the user's own folders.
    for (name, subfolders) in [
        ("projects", &["build", "wt"][..]),
        ("app-0123456789abcdef", &["wt"][..]),
        ("app-0123456789abcdef", &["build"][..]),
        ("app-0123456789ABCDEF", &["build", "wt"][..]),
    ] {
        assert!(
            !is_repo_folder(&folder_with("cleanup-user-folder", name, subfolders)),
            "{name} with {subfolders:?}"
        );
    }
}

#[test]
fn a_worktree_whose_path_was_read_lossily_is_left_alone() {
    // U+FFFD stands in for bytes that weren't UTF-8, so the real folder may still exist.
    let dir = scratch_dir("cleanup-lossy-path");
    let wt = dir.join("wt");
    fs::create_dir(&wt).unwrap();
    fs::write(wt.join("path"), dir.join("gone\u{FFFD}").to_str().unwrap()).unwrap();
    assert!(!is_dead(&wt));
}

#[cfg(unix)]
#[test]
fn a_live_worktree_at_a_non_utf8_path_is_alive() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = scratch_dir("cleanup-live-non-utf8");
    let live = dir.join(OsStr::from_bytes(b"live-\xff"));
    fs::create_dir(&live).unwrap();
    let wt = dir.join("wt");
    fs::create_dir(&wt).unwrap();
    fs::write(wt.join("path"), live.as_os_str().as_encoded_bytes()).unwrap();
    assert!(!is_dead(&wt));
}

#[cfg(unix)]
#[test]
fn a_path_file_that_is_not_utf8_is_left_alone() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = scratch_dir("cleanup-non-utf8-path-file");
    let wt = dir.join("wt");
    fs::create_dir(&wt).unwrap();
    let gone = dir.join(OsStr::from_bytes(b"gone-\xff"));
    fs::write(wt.join("path"), gone.as_os_str().as_encoded_bytes()).unwrap();
    assert!(!is_dead(&wt));
}
