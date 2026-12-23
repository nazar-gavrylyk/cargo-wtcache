//! Most tests need clippy installed; `require_clippy` fails with how to install it.

mod harness;

use harness::*;
use std::path::Path;

const DENY_WARNINGS: [&str; 4] = ["clippy", "--", "-D", "warnings"];

fn mentions_needless_return(stderr: &str) -> bool {
    stderr.contains("needless_return") || stderr.contains("needless-return")
}

#[test]
fn clippy_lints_each_worktree_on_its_own() {
    let repo = FakeRepo::new("clippy-lints");
    let sb = &repo.sandbox;
    sb.require_clippy();
    write_member_lib(&repo.b, VALUE_B, LINT);

    // A's clippy is the first tool run: it alone must fill the shared build dir.
    sb.tool(&repo.a, DENY_WARNINGS).success();
    assert!(
        has_files(&entry_for(&sb.cache, &repo.a).shared_build_dir()),
        "clippy must check through the shared build dir"
    );

    repo.age_b();
    let b = sb
        .tool(&repo.b, ["clippy", "-v", "--", "-D", "warnings"])
        .failure();
    assert!(mentions_needless_return(&b.stderr), "{b}");
    assert!(
        fresh(&b.stderr, DEP) && !checked(&b.stderr, DEP),
        "the dependency's check result must come from the shared build dir\n{b}"
    );

    // Right after the linty worktree: A's clean result must not be mixed up with B's.
    let a_again = sb.tool(&repo.a, DENY_WARNINGS).success();
    assert!(!mentions_needless_return(&a_again.stderr), "{a_again}");
}

#[test]
fn clippy_missing_from_the_sysroot_of_rustc_env_var_is_a_clear_error() {
    let repo = FakeRepo::new("clippy-missing");
    let sb = &repo.sandbox;
    // Installed for the real toolchain, so a tool ignoring `$RUSTC` would find it.
    sb.require_clippy();
    // A toolchain without clippy: a fake rustc whose sysroot has no clippy-driver.
    let sysroot = sb.root.join("sysroot-without-clippy");
    std::fs::create_dir_all(sysroot.join("bin")).unwrap();
    let source = format!(
        "fn main() {{\n    println!(\"{{}}\", {});\n}}\n",
        rust_literal(&sysroot)
    );
    let fake_rustc = sb.compile_program(&sb.root.join("programs"), "fake-rustc", &source);

    let out = run(sb
        .tool_command(&repo.a, DENY_WARNINGS)
        .env("RUSTC", &fake_rustc))
    .failure();
    assert!(out.stderr.contains("rustup component add clippy"), "{out}");
    assert!(!repo.a.join("target").exists(), "cargo must not run\n{out}");
}

#[test]
fn toolchain_override_reaches_the_sysroot_query() {
    let repo = FakeRepo::new("clippy-toolchain-sysroot");
    let sb = &repo.sandbox;
    let path_cargo = sb.fake_cargo(&sb.root.join("path-bin"));
    // A sysroot with a clippy-driver, so the launcher goes on to run (the fake) cargo.
    let sysroot = sb.root.join("sysroot");
    write(&sysroot.join("bin").join(format!("clippy-driver{EXE}")), "");
    let source = format!(
        "{RECORD_ARGS}\nfn main() {{\n    record_args();\n    println!(\"{{}}\", {});\n}}\n",
        rust_literal(&sysroot)
    );
    let fake_rustc = sb.compile_program(&sb.root.join("programs"), "fake-rustc", &source);

    run(sb
        .tool_command(&repo.a, ["+sometc", "clippy"])
        .env("PATH", path_with_first(path_cargo.parent().unwrap()))
        .env("RUSTC", &fake_rustc))
    .success();

    assert_eq!(
        take_recorded_args(&fake_rustc),
        ["+sometc", "--print", "sysroot"]
    );
    let cargo_args = take_recorded_args(&path_cargo);
    assert_eq!(
        cargo_args.first().map(String::as_str),
        Some("+sometc"),
        "{cargo_args:#?}"
    );
}

#[test]
fn clippy_driver_is_resolved_in_the_dir_cargo_compiles_in_not_the_invocation_dir() {
    // `-C` makes cargo compile in A, so the sysroot query must run in A too, not in B.
    let repo = FakeRepo::new("clippy-driver-dir");
    let sb = &repo.sandbox;
    let driver = |worktree: &Path| worktree.join("sysroot/bin").join(format!("clippy-driver{EXE}"));
    for worktree in [&repo.a, &repo.b] {
        write(&driver(worktree), "");
    }
    let programs = sb.root.join("programs");
    let fake_rustc = sb.compile_program(&programs, "fake-rustc", SYSROOT_IN_CWD_RUSTC);
    let fake_cargo = sb.compile_program(&programs, "fake-cargo", DRIVER_RECORDING_CARGO);

    run(sb
        .tool_command(&repo.b, ["-C", repo.a.to_str().unwrap(), "clippy"])
        .env("RUSTC", &fake_rustc)
        .env("CARGO", &fake_cargo))
    .success();

    let used = std::fs::read_to_string(fake_cargo.with_extension("driver")).unwrap();
    assert!(
        same_path(Path::new(&used), &driver(&repo.a)),
        "the driver must come from A, where cargo compiles\n{used}"
    );
}

#[test]
fn toolchain_with_a_rustc_that_is_not_a_rustup_proxy_is_a_clear_error() {
    let repo = FakeRepo::new("clippy-toolchain-non-proxy");
    let sb = &repo.sandbox;
    let fake_rustc = sb.compile_program(
        &sb.root.join("programs"),
        "fake-rustc",
        REJECTS_TOOLCHAIN_RUSTC,
    );

    let out = run(sb
        .tool_command(&repo.a, ["+sometc", "clippy"])
        .env("RUSTC", &fake_rustc))
    .failure();
    assert!(out.stderr.contains("rustup's rustc proxy"), "{out}");
    assert!(!repo.a.join("target").exists(), "cargo must not run\n{out}");
}

/// Answers the sysroot query with `sysroot` under the dir it runs in, as a rustup proxy does
/// for the dir's toolchain.
const SYSROOT_IN_CWD_RUSTC: &str = r#"fn main() {
    println!("{}", std::env::current_dir().unwrap().join("sysroot").display());
}
"#;

/// Writes the `CARGO_WTCACHE_CLIPPY_DRIVER` it was given where `take_recorded_args` reads args.
const DRIVER_RECORDING_CARGO: &str = r#"fn main() {
    let driver = std::env::var_os("CARGO_WTCACHE_CLIPPY_DRIVER").unwrap_or_default();
    let record = std::env::current_exe().unwrap().with_extension("driver");
    std::fs::write(record, driver.to_string_lossy().as_bytes()).unwrap();
}
"#;

/// A real rustc rejects the `+toolchain` it is given first.
const REJECTS_TOOLCHAIN_RUSTC: &str = r#"fn main() {
    eprintln!("error: unexpected argument '+sometc'");
    std::process::exit(1);
}
"#;

/// Records args where `take_recorded_args` reads them.
const RECORD_ARGS: &str = r#"fn record_args() {
    use std::io::Write;
    let record = std::env::current_exe().unwrap().with_extension("args");
    let mut file = std::fs::File::create(record).unwrap();
    for arg in std::env::args_os().skip(1) {
        writeln!(file, "{}", arg.to_string_lossy()).unwrap();
    }
}
"#;

#[test]
fn clippy_version_prints_clippys_version() {
    let repo = FakeRepo::new("clippy-version");
    let sb = &repo.sandbox;
    sb.require_clippy();

    let expected = sb.cargo(&repo.a, ["clippy", "--version"]).success();
    let got = sb.tool(&repo.a, ["clippy", "--version"]).success();
    assert!(got.stdout.starts_with("clippy "), "{got}");
    assert_eq!(got.stdout, expected.stdout);
    assert!(!sb.cache.exists(), "a pass-through run creates no cache");
}

#[test]
fn clippy_explain_prints_the_lints_docs() {
    let repo = FakeRepo::new("clippy-explain");
    let sb = &repo.sandbox;
    sb.require_clippy();
    let args = ["clippy", "--explain", "needless_return"];

    let expected = sb.cargo(&repo.a, args).success();
    let got = sb.tool(&repo.a, args).success();
    assert!(!expected.stdout.trim().is_empty());
    assert_eq!(got.stdout, expected.stdout);
    assert!(!sb.cache.exists(), "a pass-through run creates no cache");
}

#[test]
fn clippy_fix_runs_in_the_worktrees_isolated_dir() {
    let repo = FakeRepo::new("clippy-fix");
    let sb = &repo.sandbox;
    sb.require_clippy();
    write_member_lib(&repo.b, VALUE_B, LINT);

    sb.tool(&repo.b, ["clippy", "--fix", "--allow-dirty"])
        .success();

    let lib = std::fs::read_to_string(repo.lib_rs(&repo.b)).unwrap();
    assert!(
        !lib.contains("return 1;"),
        "expected the real clippy --fix to remove the needless return:\n{lib}"
    );
    let b_entry = entry_for(&sb.cache, &repo.b);
    assert!(has_files(&b_entry.isolated_dir()));
    assert!(
        !has_files(&b_entry.shared_build_dir()),
        "clippy --fix must not use the shared build dir"
    );
}
