mod harness;

use harness::*;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// The spec leaves the wording open, so the count is read as the number right before `bytes`.
fn bytes_freed(out: &Outcome) -> u64 {
    let text = format!("{}\n{}", out.stdout, out.stderr);
    let words: Vec<&str> = text.split_whitespace().collect();
    words
        .windows(2)
        .find(|pair| pair[1].starts_with("bytes"))
        .and_then(|pair| pair[0].parse().ok())
        .unwrap_or_else(|| panic!("no `<n> bytes` in the output\n{out}"))
}

fn says(out: &Outcome, phrase: &str) -> bool {
    format!("{}\n{}", out.stdout, out.stderr)
        .to_lowercase()
        .contains(phrase)
}

fn dependency_files(entry: &Entry) -> BTreeSet<PathBuf> {
    let files: BTreeSet<PathBuf> = files_under(&entry.shared_build_dir())
        .into_iter()
        .filter(|path| path.to_string_lossy().contains(DEP))
        .collect();
    assert!(!files.is_empty(), "no {DEP} output in the shared build dir");
    files
}

fn assert_all_exist(paths: &BTreeSet<PathBuf>) {
    for path in paths {
        assert!(path.exists(), "{} was deleted", path.display());
    }
}

fn assert_none_exist(paths: &BTreeSet<PathBuf>) {
    for path in paths {
        assert!(!path.exists(), "{} was not deleted", path.display());
    }
}

fn assert_fresh(sb: &Sandbox, worktree: &Path) {
    let out = sb.tool(worktree, ["build", "-v"]).success();
    assert!(fresh(&out.stderr, MEMBER), "{out}");
    assert!(!compiled(&out.stderr, MEMBER), "{out}");
    assert!(fresh(&out.stderr, DEP), "{out}");
}

fn built_repo(test_name: &str) -> FakeRepo {
    let repo = FakeRepo::new(test_name);
    add_build_script(&repo.a);
    add_build_script(&repo.b);
    repo.sandbox.tool(&repo.a, ["build"]).success();
    repo.sandbox.tool(&repo.b, ["build"]).success();
    repo
}

fn remove_worktree(repo: &FakeRepo, worktree: &Path) {
    // `--force`: the worktree holds untracked build outputs in `./target`.
    repo.sandbox.git(
        &repo.a,
        &["worktree", "remove", "--force", worktree.to_str().unwrap()],
    );
}

#[test]
fn clean_and_prune_help_print_one_usage_line() {
    let sb = Sandbox::new("cleanup-help");
    for args in [["clean", "--help"], ["prune", "--help"]] {
        let out = sb.tool(&sb.root, args).success();
        assert_eq!(out.stdout.trim().lines().count(), 1, "{out}");
        assert!(out.stdout.contains(args[0]), "{out}");
    }
}

#[test]
fn clean_outside_git_is_an_error() {
    let sb = Sandbox::new("clean-outside-git");
    let dir = sb.root.join("plain");
    write_plain_package(&dir, "x");

    let out = sb.tool(&dir, ["clean"]).failure();
    assert!(out.stderr.contains("not in a git worktree"), "{out}");
}

#[test]
fn clean_rebuilds_only_this_worktrees_crates() {
    let repo = FakeRepo::new("clean");
    let sb = &repo.sandbox;
    add_build_script(&repo.a);

    let out = sb.tool(&repo.a, ["clean"]).success();
    assert!(says(&out, "nothing to clean"), "{out}");

    sb.tool(&repo.a, ["build"]).success();
    sb.tool(&repo.b, ["build"]).success();
    let a = entry_for(&sb.cache, &repo.a);
    let b = entry_for(&sb.cache, &repo.b);
    let a_files = recorded_files(&a);
    let b_files = recorded_files(&b);
    let dep_files = dependency_files(&a);
    write(&a.tmp_dir().join("scratch"), "");

    let cache = files_under(&sb.cache);
    let out = sb.tool(&repo.a, ["clean", "-p", MEMBER]).failure();
    assert!(out.stderr.contains("cargo-wtcache:"), "{out}");
    assert_eq!(
        files_under(&sb.cache),
        cache,
        "a usage error must delete nothing"
    );

    let out = sb.tool(&repo.a, ["clean"]).success();
    assert!(bytes_freed(&out) > 0, "{out}");

    assert_none_exist(&a_files);
    assert!(!has_files(&a.incremental_dir()));
    assert!(!a.tmp_dir().exists());
    assert!(!a.dir.join("g0").exists());
    assert_eq!(fs::read_to_string(a.generation_file()).unwrap().trim(), "1");
    assert_eq!(fs::read_to_string(a.units_file()).unwrap(), "");
    assert_all_exist(&b_files);
    assert_all_exist(&dep_files);
    assert!(repo.app(&repo.a).exists(), "./target must be untouched");

    let rebuild = sb.tool(&repo.a, ["build", "-v"]).success();
    assert!(compiled(&rebuild.stderr, MEMBER), "{rebuild}");
    assert!(fresh(&rebuild.stderr, DEP), "{rebuild}");
    assert!(repo.run_app(&repo.a).contains(&value_line(VALUE_A)));
    assert_fresh(sb, &repo.b);
}

#[test]
fn prune_deletes_exactly_a_removed_worktrees_data() {
    let repo = built_repo("prune");
    let sb = &repo.sandbox;
    let a = entry_for(&sb.cache, &repo.a);
    let b = entry_for(&sb.cache, &repo.b);
    let a_files = recorded_files(&a);
    let b_files = recorded_files(&b);
    let dep_files = dependency_files(&a);
    let build_before = files_under(&a.shared_build_dir());

    remove_worktree(&repo, &repo.b);
    let out = sb.tool(&sb.root, ["prune"]).success();
    assert!(bytes_freed(&out) > 0, "{out}");

    let deleted: BTreeSet<PathBuf> = build_before
        .difference(&files_under(&a.shared_build_dir()))
        .cloned()
        .collect();
    assert_eq!(deleted, b_files);
    assert!(!b.dir.exists());
    assert_all_exist(&a_files);
    assert_all_exist(&dep_files);
    assert_fresh(sb, &repo.a);

    let out = sb.tool(&sb.root, ["prune"]).success();
    assert!(says(&out, "nothing to prune"), "{out}");
}

#[test]
fn prune_leaves_live_worktrees_and_unknown_entries_alone() {
    let repo = FakeRepo::new("prune-alive");
    let sb = &repo.sandbox;
    sb.tool(&repo.a, ["build"]).success();
    sb.tool(&repo.b, ["build"]).success();
    let a = entry_for(&sb.cache, &repo.a);
    write(
        &a.repo_dir()
            .join("wt")
            .join("0123456789abcdef")
            .join("units"),
        "",
    );
    write(&sb.cache.join("stray-file"), "");
    write(&sb.cache.join("stray-folder").join("file"), "");
    let before = files_under(&sb.cache);

    let out = sb.tool(&sb.root, ["prune"]).success();
    assert!(says(&out, "nothing to prune"), "{out}");
    assert_eq!(files_under(&sb.cache), before);
}

#[test]
fn prune_removes_a_repo_with_no_worktree_left() {
    let repo = FakeRepo::new("prune-repo");
    let sb = &repo.sandbox;
    sb.tool(&repo.a, ["build"]).success();
    sb.tool(&repo.b, ["build"]).success();
    let other = sb.root.join("other");
    write_plain_package(&other, "other");
    sb.git(&other, &["init", "-q"]);
    sb.git(&other, &["add", "-A"]);
    sb.git(&other, &["commit", "-q", "-m", "init"]);
    sb.tool(&other, ["build"]).success();
    let doomed = entry_for(&sb.cache, &repo.a).repo_dir().to_path_buf();
    let live = entry_for(&sb.cache, &other).repo_dir().to_path_buf();
    let live_before = files_under(&live);

    fs::remove_dir_all(&repo.b).unwrap();
    fs::remove_dir_all(&repo.a).unwrap();
    sb.tool(&sb.root, ["prune"]).success();

    assert!(!doomed.exists(), "{} is still there", doomed.display());
    assert_eq!(files_under(&live), live_before);
}

#[test]
fn odd_records_delete_nothing_they_do_not_own() {
    let repo = built_repo("cleanup-safety");
    let sb = &repo.sandbox;
    let a = entry_for(&sb.cache, &repo.a);
    let b = entry_for(&sb.cache, &repo.b);
    let build = a.shared_build_dir();
    let extra = "-0123456789abcdef";
    let victim = format!("libvictim{extra}.rlib");
    let scratch = sb.root.join("scratch");
    // Reached from a record as `build/../outside`.
    let escaped = a.repo_dir().join("outside");
    let survivors = BTreeSet::from([scratch.join(&victim), escaped.join(&victim)]);
    for file in &survivors {
        write(file, "");
    }
    let dep_files = dependency_files(&a);
    let deps = build.join("debug").join("deps");
    let lines = [
        format!("victim\t{extra}\t{}\t", scratch.display()),
        format!(
            "victim\t{extra}\t{}\t",
            build.join("..").join("outside").display()
        ),
        // The folder containing this OUT_DIR is the build dir itself.
        format!(
            "victim\t{extra}\t{}\t{}",
            deps.display(),
            build.join("out").display()
        ),
        // Matching on the name alone would take the dependency's files.
        format!("{DEP}\t\t{}\t", deps.display()),
        // A wiped build dir must not make the command fail.
        format!(
            "victim\t{extra}\t{}\t{}",
            build.join("gone").display(),
            build.join("gone-run").join("out").display()
        ),
    ]
    .map(|line| line + "\n")
    .concat();
    for entry in [&a, &b] {
        let mut units = fs::read_to_string(entry.units_file()).unwrap();
        units.push_str(&lines);
        write(&entry.units_file(), &units);
    }

    remove_worktree(&repo, &repo.b);
    sb.tool(&sb.root, ["prune"]).success();
    assert!(!b.dir.exists());
    assert_all_exist(&survivors);
    assert_all_exist(&dep_files);

    sb.tool(&repo.a, ["clean"]).success();
    assert_all_exist(&survivors);
    assert_all_exist(&dep_files);
}

#[cfg(unix)]
#[test]
fn prune_deletes_links_in_a_dead_worktrees_folders_but_not_their_targets() {
    let repo = built_repo("prune-link");
    let sb = &repo.sandbox;
    let b = entry_for(&sb.cache, &repo.b);
    let out_dir = units(&b)
        .into_iter()
        .find(|unit| !unit.out_dir_env.is_empty())
        .expect("the build script's unit records its OUT_DIR")
        .out_dir_env;
    let link = Path::new(&out_dir).parent().unwrap().join("link");
    let target = sb.root.join("linked");
    let kept = target.join("kept");
    write(&kept, "");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    remove_worktree(&repo, &repo.b);
    sb.tool(&sb.root, ["prune"]).success();

    assert!(kept.exists(), "the link was followed");
    assert!(
        fs::symlink_metadata(&link).is_err(),
        "the link is still there"
    );
}

#[test]
fn prune_leaves_user_folders_in_a_misconfigured_root_alone() {
    let sb = Sandbox::new("prune-misconfigured");
    let user = sb.cache.join("projects");
    let lookalike = sb.cache.join("app-0123456789abcdef");
    for dir in [&user, &lookalike] {
        fs::create_dir_all(dir.join("wt")).unwrap();
        write(&dir.join("notes.txt"), "");
    }
    fs::create_dir_all(user.join("build")).unwrap();
    let before = files_under(&sb.cache);

    sb.tool(&sb.root, ["prune"]).success();

    assert_eq!(files_under(&sb.cache), before);
    for dir in [user.join("wt"), user.join("build"), lookalike.join("wt")] {
        assert!(dir.is_dir(), "{} was deleted", dir.display());
    }
}

#[cfg(unix)]
#[test]
fn prune_keeps_the_path_file_of_a_worktree_it_could_not_empty() {
    use std::os::unix::fs::PermissionsExt;

    let sb = Sandbox::new("prune-stranded");
    let repo_dir = sb.cache.join("app-0123456789abcdef");
    fs::create_dir_all(repo_dir.join("build")).unwrap();
    let wt = repo_dir.join("wt").join("fedcba9876543210");
    write(&wt.join("path"), sb.root.join("removed").to_str().unwrap());
    write(&wt.join("units"), "");
    let stuck = wt.join("stuck");
    write(&stuck.join("file"), "");
    let set_mode = |mode| fs::set_permissions(&stuck, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o555);
    // Root ignores permissions, so the failing deletion can't be forced.
    if fs::write(stuck.join("probe"), "").is_ok() {
        set_mode(0o755);
        return;
    }

    // The outcome is not checked: the spec doesn't say how a failed deletion is reported.
    sb.tool(&sb.root, ["prune"]);
    let path_kept = wt.join("path").exists();
    // Restored before asserting so a failure doesn't leave a folder the next run can't wipe.
    set_mode(0o755);
    // Without `path` the leftover would look mid-creation and never be pruned.
    assert!(path_kept, "the stranded worktree lost its path file");

    sb.tool(&sb.root, ["prune"]).success();
    assert!(!wt.exists(), "{} is still there", wt.display());
}

fn repo_path_file(entry: &Entry) -> PathBuf {
    entry.repo_dir().join("path")
}

fn assert_records(file: &Path, dir: &Path) {
    let contents = fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    assert!(
        same_path(Path::new(&contents), dir),
        "{} holds {contents:?}, not {}",
        file.display(),
        dir.display()
    );
}

fn repo_folder(sb: &Sandbox, name: &str, clone: Option<&str>) -> PathBuf {
    let repo_dir = sb.cache.join(name);
    write(
        &repo_dir
            .join("build")
            .join("debug")
            .join("deps")
            .join("dep.rlib"),
        "",
    );
    if let Some(clone) = clone {
        write(&repo_dir.join("path"), clone);
    }
    let wt = repo_dir.join("wt").join("fedcba9876543210");
    write(
        &wt.join("path"),
        sb.root.join("removed-worktree").to_str().unwrap(),
    );
    write(&wt.join("units"), "");
    repo_dir
}

#[test]
fn clean_deletes_this_worktrees_isolated_build() {
    let repo = FakeRepo::new("clean-isolated");
    let sb = &repo.sandbox;
    write(
        &repo.b.join(".cargo").join("config.toml"),
        "[alias]\nib = \"build\"\n",
    );
    sb.tool(&repo.a, ["build"]).success();
    sb.tool(&repo.b, ["build"]).success();
    sb.tool(&repo.b, ["ib"]).success();
    let a = entry_for(&sb.cache, &repo.a);
    let b = entry_for(&sb.cache, &repo.b);
    assert!(
        has_files(&b.isolated_dir()),
        "the alias didn't build in isolated/"
    );
    let a_files = recorded_files(&a);
    let dep_files = dependency_files(&a);
    assert!(repo.app(&repo.b).exists());

    sb.tool(&repo.b, ["clean"]).success();

    assert!(!has_files(&b.isolated_dir()), "isolated/ still holds files");
    assert_all_exist(&a_files);
    assert_all_exist(&dep_files);
    assert!(repo.app(&repo.b).exists(), "./target must be untouched");
}

#[test]
fn every_build_records_the_main_clone_in_the_repo_folder() {
    let repo = FakeRepo::new("repo-path");
    let sb = &repo.sandbox;

    sb.tool(&repo.b, ["build"]).success();
    let file = repo_path_file(&entry_for(&sb.cache, &repo.b));
    assert_records(&file, &repo.a);

    fs::remove_file(&file).unwrap();
    sb.tool(&repo.a, ["build"]).success();
    assert_records(&file, &repo.a);
}

#[test]
fn a_build_outside_git_records_its_package_dir_in_the_repo_folder() {
    let sb = Sandbox::new("repo-path-standalone");
    let by_manifest = sb.root.join("by-manifest");
    let by_dash_c = sb.root.join("by-dash-c");
    write_plain_package(&by_manifest, "manifest");
    write_plain_package(&by_dash_c, "dash-c");
    let manifest = by_manifest.join("Cargo.toml");
    let args = [
        OsStr::new("build"),
        OsStr::new("--manifest-path"),
        manifest.as_os_str(),
    ];
    sb.tool(&sb.root, args).success();
    // `-C` is unstable in cargo: a fake cargo stands in.
    let fake = sb.fake_cargo(&sb.root.join("fake-bin"));
    run(sb
        .tool_command(&sb.root, ["-C", by_dash_c.to_str().unwrap(), "build"])
        .env("CARGO", &fake))
    .success();

    for dir in [&by_manifest, &by_dash_c] {
        let entry = entry_for(&sb.cache, dir);
        assert_records(&repo_path_file(&entry), &entry.worktree);
        assert_records(&repo_path_file(&entry), dir);
    }
}

#[test]
fn prune_keeps_the_shared_build_while_the_main_clone_exists() {
    // The space reaches every path the tool writes and reads back.
    let repo = FakeRepo::new("prune keeps build");
    let sb = &repo.sandbox;
    sb.tool(&repo.b, ["build"]).success();
    let b = entry_for(&sb.cache, &repo.b);
    let dep_files = dependency_files(&b);

    sb.tool(&repo.b, ["clean"]).success();
    remove_worktree(&repo, &repo.b);
    sb.tool(&sb.root, ["prune"]).success();

    assert!(!b.dir.exists(), "{} is still there", b.dir.display());
    assert_all_exist(&dep_files);
    assert!(repo_path_file(&b).exists(), "<repo>/path was deleted");
    let out = sb.tool(&repo.a, ["build", "-v"]).success();
    assert!(fresh(&out.stderr, DEP), "{out}");
}

#[test]
fn prune_keeps_a_repo_folder_that_does_not_record_its_main_clone() {
    // Made by a version that didn't write `<repo>/path`: whether its clone is gone is unknown.
    let sb = Sandbox::new("prune-unrecorded");
    let unrecorded = repo_folder(&sb, "app-0123456789abcdef", None);
    let empty = repo_folder(&sb, "app-1123456789abcdef", Some(""));
    let builds: BTreeSet<PathBuf> = [&unrecorded, &empty]
        .into_iter()
        .flat_map(|repo_dir| files_under(&repo_dir.join("build")))
        .collect();

    sb.tool(&sb.root, ["prune"]).success();

    for repo_dir in [&unrecorded, &empty] {
        let wt = repo_dir.join("wt").join("fedcba9876543210");
        assert!(!wt.exists(), "{} is still there", wt.display());
    }
    assert_all_exist(&builds);
}

#[test]
fn prune_never_treats_a_lossily_read_path_as_gone() {
    // U+FFFD means the path was not valid UTF-8, so checking it would test another path.
    let sb = Sandbox::new("prune-lossy");
    let lossy = sb.root.join("gone\u{FFFD}");
    let lossy = lossy.to_str().unwrap();
    let removed = sb.root.join("removed-clone");
    let lossy_worktree = repo_folder(&sb, "app-0123456789abcdef", Some(removed.to_str().unwrap()));
    write(
        &lossy_worktree
            .join("wt")
            .join("fedcba9876543210")
            .join("path"),
        lossy,
    );
    let lossy_clone = repo_folder(&sb, "app-1123456789abcdef", Some(lossy));
    fs::remove_dir_all(lossy_clone.join("wt").join("fedcba9876543210")).unwrap();
    let before = files_under(&sb.cache);

    sb.tool(&sb.root, ["prune"]).success();

    assert_eq!(files_under(&sb.cache), before);
}

#[cfg(unix)]
#[test]
fn prune_keeps_the_path_file_of_a_repo_folder_it_could_not_empty() {
    use std::os::unix::fs::PermissionsExt;

    let sb = Sandbox::new("prune-stranded-repo");
    let removed = sb.root.join("removed-clone");
    let repo_dir = repo_folder(&sb, "app-0123456789abcdef", Some(removed.to_str().unwrap()));
    let stuck = repo_dir.join("build").join("stuck");
    write(&stuck.join("file"), "");
    let set_mode = |mode| fs::set_permissions(&stuck, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o555);
    // Root ignores permissions, so the failing deletion can't be forced.
    if fs::write(stuck.join("probe"), "").is_ok() {
        set_mode(0o755);
        return;
    }

    // The outcome is not checked: the spec doesn't say how a failed deletion is reported.
    sb.tool(&sb.root, ["prune"]);
    let path_kept = repo_dir.join("path").exists();
    // Restored before asserting so a failure doesn't leave a folder the next run can't wipe.
    set_mode(0o755);
    // Without `path` the leftover would look made by an older version and never be pruned.
    assert!(path_kept, "the stranded repo folder lost its path file");

    sb.tool(&sb.root, ["prune"]).success();
    assert!(!repo_dir.exists(), "{} is still there", repo_dir.display());
}

const VICTIM_EXTRA: &str = "-0123456789abcdef";

/// Records a unit `victim` whose output is `libvictim<VICTIM_EXTRA>.rlib` in `out_dir`.
fn record_victim(entry: &Entry, out_dir: &Path) {
    let mut units = fs::read_to_string(entry.units_file()).unwrap();
    units.push_str(&format!("victim\t{VICTIM_EXTRA}\t{}\t\n", out_dir.display()));
    write(&entry.units_file(), &units);
}

#[test]
fn torn_unit_lines_never_delete_the_dev_profile() {
    let repo = built_repo("torn-unit");
    let sb = &repo.sandbox;
    let a = entry_for(&sb.cache, &repo.a);
    let b = entry_for(&sb.cache, &repo.b);
    let profile = a.shared_build_dir().join("debug");
    let deps = profile.join("deps");
    let dep_files = dependency_files(&a);
    // The disk filled while the line was written: its OUT_DIR is cut inside the profile.
    let cut = format!(
        "victim\t{VICTIM_EXTRA}\t{}\t{}",
        deps.display(),
        profile.join("b").display()
    );
    // Unterminated in one worktree; terminated, as a later append would leave it, in the other.
    let mut units = fs::read_to_string(b.units_file()).unwrap();
    units.push_str(&cut);
    write(&b.units_file(), &units);
    let mut units = fs::read_to_string(a.units_file()).unwrap();
    units.push_str(&format!("{cut}\n"));
    write(&a.units_file(), &units);

    remove_worktree(&repo, &repo.b);
    sb.tool(&sb.root, ["prune"]).success();
    sb.tool(&repo.a, ["clean"]).success();

    assert!(profile.is_dir(), "{} was deleted", profile.display());
    assert!(deps.is_dir(), "{} was deleted", deps.display());
    assert_all_exist(&dep_files);
}

#[test]
fn a_torn_unit_line_does_not_merge_with_the_next_record() {
    let repo = built_repo("torn-merge");
    let sb = &repo.sandbox;
    let a = entry_for(&sb.cache, &repo.a);
    let unit = units(&a).into_iter().next().unwrap();
    let line = format!(
        "{}\t{}\t{}\t{}",
        unit.name, unit.extra_filename, unit.out_dir, unit.out_dir_env
    );

    sb.tool(&repo.a, ["clean"]).success();
    // The write failed before its newline.
    write(&a.units_file(), &line);
    let out = sb.tool(&repo.a, ["build"]).success();
    assert!(compiled(&out.stderr, MEMBER), "{out}");

    let contents = fs::read_to_string(a.units_file()).unwrap();
    assert!(contents.lines().any(|l| l == line), "{contents:?}");
}

#[cfg(unix)]
#[test]
fn clean_keeps_the_record_of_a_file_it_could_not_delete() {
    use std::os::unix::fs::PermissionsExt;

    let repo = built_repo("clean-stuck");
    let sb = &repo.sandbox;
    let a = entry_for(&sb.cache, &repo.a);
    let deps = a.shared_build_dir().join("debug").join("deps");
    // A folder named like the output, whose file can't be removed.
    let stuck = deps.join(format!("libvictim{VICTIM_EXTRA}.rlib"));
    write(&stuck.join("file"), "");
    record_victim(&a, &deps);
    let set_mode = |mode| fs::set_permissions(&stuck, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o555);
    // Root ignores permissions, so the failing deletion can't be forced.
    if fs::write(stuck.join("probe"), "").is_ok() {
        set_mode(0o755);
        return;
    }

    let out = sb.tool(&repo.a, ["clean"]).success();
    // Restored before asserting so a failure doesn't leave a folder the next run can't wipe.
    let kept_record = fs::read_to_string(a.units_file()).unwrap().contains("victim\t");
    let still_there = stuck.exists();
    set_mode(0o755);
    assert!(still_there, "{} was deleted", stuck.display());
    assert!(kept_record, "the record of the stuck file was dropped");
    assert!(says(&out, "could not be fully deleted"), "{out}");

    sb.tool(&repo.a, ["clean"]).success();
    assert!(!stuck.exists(), "{} is still there", stuck.display());
    assert_eq!(fs::read_to_string(a.units_file()).unwrap(), "");
}

#[test]
fn clean_deletes_a_read_only_output() {
    let repo = built_repo("clean-read-only");
    let sb = &repo.sandbox;
    let a = entry_for(&sb.cache, &repo.a);
    let deps = a.shared_build_dir().join("debug").join("deps");
    let victim = deps.join(format!("libvictim{VICTIM_EXTRA}.rlib"));
    write(&victim, "");
    let mut permissions = fs::metadata(&victim).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&victim, permissions).unwrap();
    record_victim(&a, &deps);

    let out = sb.tool(&repo.a, ["clean"]).success();

    assert!(!victim.exists(), "{} was not deleted\n{out}", victim.display());
    assert!(!says(&out, "could not be fully deleted"), "{out}");
}
