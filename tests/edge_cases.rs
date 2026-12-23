mod harness;

use harness::*;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[test]
fn outside_git_behaves_like_plain_cargo_and_creates_nothing_in_the_cache() {
    let sb = Sandbox::new("outside-git");
    let plain = sb.root.join("plain");
    write_plain_package(&plain, "outside");

    let out = sb.tool(&plain, ["run"]).success();
    assert!(out.stdout.contains("plain=outside"), "{out}");
    assert!(
        plain
            .join("target/debug")
            .join(format!("plain{EXE}"))
            .exists()
    );
    assert!(!sb.cache.exists(), "nothing may be created in the cache");
}

#[test]
fn manifest_path_outside_git_is_built_through_the_cache_and_never_stale() {
    // Two non-git copies of the same package; the second one's sources are older than the
    // first one's outputs, like worktree B in the isolation tests.
    let sb = Sandbox::new("standalone-manifest");
    let first = sb.root.join("first");
    let second = sb.root.join("second");
    write_plain_package(&first, "first");
    write_plain_package(&second, "second");
    let run_manifest = |dir: &Path| {
        let manifest = dir.join("Cargo.toml");
        let args = [
            OsStr::new("run"),
            OsStr::new("--manifest-path"),
            manifest.as_os_str(),
        ];
        sb.tool(&sb.root, args).success()
    };

    let out = run_manifest(&first);
    assert!(out.stdout.contains("plain=first"), "{out}");
    assert!(
        has_files(&sb.cache),
        "a --manifest-path build uses the cache"
    );

    make_old(&second);
    let out = run_manifest(&second);
    assert!(out.stdout.contains("plain=second"), "{out}");
}

#[test]
fn missing_git_is_a_clear_error() {
    let repo = FakeRepo::new("missing-git");
    let sb = &repo.sandbox;
    let empty_bin = sb.root.join("empty-bin");
    std::fs::create_dir_all(&empty_bin).unwrap();

    let out = run(sb.tool_command(&repo.a, ["build"]).env("PATH", &empty_bin)).failure();
    // Sandbox paths are left out: the checkout itself may live under e.g. `~/git/`.
    let message = out.stderr.replace(&*sb.root.to_string_lossy(), "");
    assert!(message.to_lowercase().contains("git"), "{out}");
    assert!(!repo.a.join("target").exists(), "cargo must not run\n{out}");
}

/// A `git` that fails with something other than "not a git repository".
const FAILING_GIT: &str = r#"fn main() {
    eprintln!("fatal: unable to read index file");
    std::process::exit(128);
}
"#;

#[test]
fn git_failing_for_another_reason_is_a_clear_error() {
    let sb = Sandbox::new("git-fails");
    let plain = sb.root.join("plain");
    write_plain_package(&plain, "plain");
    let bin = sb.root.join("bin");
    sb.compile_program(&bin, "git", FAILING_GIT);
    let fake_cargo = sb.fake_cargo(&bin);

    let out = run(sb
        .tool_command(&plain, ["build"])
        .env("PATH", path_with_first(&bin))
        .env("CARGO", &fake_cargo))
    .failure();
    let message = out.stderr.replace(&*sb.root.to_string_lossy(), "");
    assert!(message.to_lowercase().contains("git"), "{out}");
    assert!(
        !was_run(&fake_cargo),
        "must not pass through to cargo\n{out}"
    );
}

#[test]
fn cargo_from_the_cargo_env_var_that_cannot_start_is_a_clear_error() {
    let repo = FakeRepo::new("cargo-missing");
    let sb = &repo.sandbox;
    let no_cargo = sb.root.join("no-such-cargo");

    let out = run(sb.tool_command(&repo.a, ["build"]).env("CARGO", &no_cargo)).failure();
    assert!(out.stderr.contains("no-such-cargo"), "{out}");
    assert!(!repo.a.join("target").exists(), "cargo must not run\n{out}");
}

#[test]
fn toolchain_override_runs_cargo_from_path_not_the_cargo_env_var() {
    let repo = FakeRepo::new("toolchain-override");
    let sb = &repo.sandbox;
    let path_cargo = sb.fake_cargo(&sb.root.join("path-bin"));
    let env_cargo = sb.fake_cargo(&sb.root.join("env-bin"));
    let toolchain = "+nonexistent-tc";

    for args in [[toolchain, "--version"], [toolchain, "build"]] {
        run(sb
            .tool_command(&repo.a, args)
            .env("PATH", path_with_first(path_cargo.parent().unwrap()))
            .env("CARGO", &env_cargo))
        .success();

        assert!(!was_run(&env_cargo), "$CARGO must not run with {toolchain}");
        let recorded = take_recorded_args(&path_cargo);
        assert_eq!(
            recorded.first().map(String::as_str),
            Some(toolchain),
            "{recorded:#?}"
        );
        assert_eq!(
            recorded.last().map(String::as_str),
            Some(args[1]),
            "{recorded:#?}"
        );
    }
}

fn repo_dir_of(sb: &Sandbox, fake_cargo: &Path, worktree: &Path) -> PathBuf {
    run(sb
        .tool_command(worktree, ["build"])
        .env("CARGO", fake_cargo))
    .success();
    take_recorded_args(fake_cargo);
    entry_for(&sb.cache, worktree).repo_dir().to_path_buf()
}

fn assert_named_after(repo_dir: &Path, main_clone: &Path) {
    let name = repo_dir.file_name().unwrap().to_str().unwrap();
    let prefix = format!("{}-", main_clone.file_name().unwrap().to_str().unwrap());
    let hash = name
        .strip_prefix(&prefix)
        .unwrap_or_else(|| panic!("{name} is not named after {}", main_clone.display()));
    assert!(
        hash.len() == 16 && hash.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')),
        "{name}"
    );
}

#[test]
fn repo_folder_is_named_after_the_main_clone_from_every_worktree() {
    // The common dir is `<main clone>/.git`: the main clone is its parent.
    let repo = FakeRepo::new("main-clone-name");
    let sb = &repo.sandbox;
    let fake_cargo = sb.fake_cargo(&sb.root.join("bin"));

    let from_a = repo_dir_of(sb, &fake_cargo, &repo.a);
    let from_b = repo_dir_of(sb, &fake_cargo, &repo.b);
    assert_eq!(from_a, from_b);
    assert_named_after(&from_a, &repo.a);
}

#[test]
fn repo_folder_of_a_bare_repo_is_named_after_the_bare_repo() {
    // The common dir is the bare repo itself (not named `.git`): it is the main clone.
    let repo = FakeRepo::new("main-clone-bare");
    let sb = &repo.sandbox;
    let bare = sb.root.join("bare.git");
    let worktree = sb.root.join("wt-c");
    sb.git(&sb.root, &["clone", "-q", "--bare", "repo", "bare.git"]);
    sb.git(
        &bare,
        &["worktree", "add", "-q", worktree.to_str().unwrap()],
    );
    let fake_cargo = sb.fake_cargo(&sb.root.join("bin"));

    assert_named_after(&repo_dir_of(sb, &fake_cargo, &worktree), &bare);
}

const WRAPPER_IN_CONFIG: &str = "[build]\nrustc-workspace-wrapper = \"/nonexistent/wrapper\"\n";

fn assert_refused(out: &Outcome, source: &str, worktree: &Path) {
    assert!(!out.status.success(), "expected a refusal\n{out}");
    assert!(
        out.stderr.contains(source),
        "message must name {source}\n{out}"
    );
    assert!(!compiled(&out.stderr, MEMBER), "cargo must not run\n{out}");
    assert!(
        !worktree.join("target").exists(),
        "cargo must not run\n{out}"
    );
}

#[test]
fn workspace_wrapper_in_env_is_refused_for_shared_and_clippy_runs() {
    let repo = FakeRepo::new("refuse-env");
    let sb = &repo.sandbox;

    for args in [&["build"][..], &["clippy"]] {
        let out = run(sb
            .tool_command(&repo.a, args)
            .env("RUSTC_WORKSPACE_WRAPPER", "/nonexistent/wrapper"));
        assert_refused(&out, "RUSTC_WORKSPACE_WRAPPER", &repo.a);
    }
}

#[test]
fn workspace_wrapper_in_a_config_file_is_refused() {
    let repo = FakeRepo::new("refuse-config");
    let sb = &repo.sandbox;
    let config = repo.a.join(".cargo").join("config.toml");
    write(&config, WRAPPER_IN_CONFIG);

    for args in [&["build"][..], &["clippy"]] {
        let out = sb.tool(&repo.a, args);
        assert_refused(&out, &config.display().to_string(), &repo.a);
    }
}

#[test]
fn config_in_the_manifest_dir_is_not_read() {
    // Cargo reads config from the current dir (A), not from the manifest's dir (B).
    let repo = FakeRepo::new("ignore-config-manifest-dir");
    let sb = &repo.sandbox;
    write(&repo.b.join(".cargo").join("config.toml"), WRAPPER_IN_CONFIG);
    let manifest = repo.b.join(MEMBER).join("Cargo.toml");
    let args = [
        OsStr::new("build"),
        OsStr::new("--manifest-path"),
        manifest.as_os_str(),
    ];

    sb.tool(&repo.a, args).success();
}

#[test]
fn config_in_the_cwd_is_refused_for_a_manifest_elsewhere() {
    let repo = FakeRepo::new("refuse-config-cwd");
    let sb = &repo.sandbox;
    let config = repo.a.join(".cargo").join("config.toml");
    write(&config, WRAPPER_IN_CONFIG);
    let manifest = repo.b.join(MEMBER).join("Cargo.toml");
    let args = [
        OsStr::new("build"),
        OsStr::new("--manifest-path"),
        manifest.as_os_str(),
    ];

    let out = sb.tool(&repo.a, args);
    assert_refused(&out, &config.display().to_string(), &repo.b);
}

#[test]
fn escaped_key_in_a_config_file_is_refused() {
    let repo = FakeRepo::new("refuse-config-escaped-key");
    let sb = &repo.sandbox;
    let config = repo.a.join(".cargo").join("config.toml");
    write(
        &config,
        "[build]\n\"rustc-workspace-\\u0077rapper\" = \"/nonexistent/wrapper\"\n",
    );

    let out = sb.tool(&repo.a, ["build"]);
    assert_refused(&out, &config.display().to_string(), &repo.a);
}

#[test]
fn user_config_file_with_the_wrapper_is_refused() {
    let repo = FakeRepo::new("refuse-config-arg-file");
    let sb = &repo.sandbox;
    let file = repo.a.join("wrap.toml");
    write(&file, WRAPPER_IN_CONFIG);

    let out = sb.tool(&repo.a, ["--config", "wrap.toml", "build"]);
    assert_refused(&out, &file.display().to_string(), &repo.a);
}

#[test]
fn user_config_with_an_empty_wrapper_is_refused() {
    // Cargo takes the empty value as unset, which would drop the tool's wrapper.
    let repo = FakeRepo::new("refuse-config-arg-empty");
    let sb = &repo.sandbox;
    let value = "build.rustc-workspace-wrapper=\"\"";

    let out = sb.tool(&repo.a, ["--config", value, "build"]);
    assert_refused(&out, value, &repo.a);
}

#[test]
fn guard_searches_config_above_the_repo() {
    let repo = FakeRepo::new("refuse-config-above-repo");
    let sb = &repo.sandbox;
    let config = sb.root.join(".cargo").join("config.toml");
    write(&config, WRAPPER_IN_CONFIG);

    let out = sb.tool(&repo.a, ["build"]);
    assert_refused(&out, &config.display().to_string(), &repo.a);
}

#[test]
fn isolated_subcommand_with_a_workspace_wrapper_is_not_refused() {
    // A user alias is an isolated subcommand; this one needs no compiler.
    let repo = FakeRepo::new("isolated-not-refused");
    let sb = &repo.sandbox;
    let config = repo.a.join(".cargo").join("config.toml");
    let alias = "[alias]\nwhereami = \"locate-project\"\n";

    write(&config, &format!("{alias}{WRAPPER_IN_CONFIG}"));
    let out = sb.tool(&repo.a, ["whereami"]).success();
    assert!(out.stdout.contains("Cargo.toml"), "{out}");

    write(&config, alias);
    let out = run(sb
        .tool_command(&repo.a, ["whereami"])
        .env("RUSTC_WORKSPACE_WRAPPER", "/nonexistent/wrapper"))
    .success();
    assert!(out.stdout.contains("Cargo.toml"), "{out}");
}

#[test]
fn cache_path_with_a_space_and_a_single_quote_works_end_to_end() {
    // Needs clippy installed (`rustup component add clippy`) for the clippy step.
    let repo = FakeRepo::in_sandbox(Sandbox::with_cache_name("cache-quote", "cache dir's"));
    let sb = &repo.sandbox;
    sb.require_clippy();

    // Clippy first, so the shared build dir can only have been filled by it.
    sb.tool(&repo.a, ["clippy", "--", "-D", "warnings"])
        .success();
    assert!(has_files(&entry_for(&sb.cache, &repo.a).shared_build_dir()));

    let a_run = sb.tool(&repo.a, ["run"]).success();
    assert!(a_run.stdout.contains(&value_line(VALUE_A)), "{a_run}");

    repo.age_b();
    let b_run = sb.tool(&repo.b, ["run"]).success();
    assert!(b_run.stdout.contains(&value_line(VALUE_B)), "{b_run}");

    let b_entry = entry_for(&sb.cache, &repo.b);
    assert!(b_entry.dir.starts_with(&sb.cache));
    assert!(b_entry.clippy_wrapper().exists());
    assert!(has_files(&b_entry.shared_build_dir()));
}

#[cfg(unix)]
#[test]
fn cache_path_with_a_backslash_and_a_double_quote_reaches_cargo_as_valid_toml() {
    // Both are legal in Unix file names (Windows paths can't hold `"`).
    let repo = FakeRepo::in_sandbox(Sandbox::with_cache_name("cache-toml", r#"cache\dir "q""#));
    let sb = &repo.sandbox;
    sb.require_clippy();
    let fake_cargo = sb.fake_cargo(&sb.root.join("bin"));

    for subcommand in ["build", "clippy"] {
        run(sb
            .tool_command(&repo.a, [subcommand])
            .env("CARGO", &fake_cargo))
        .success();
        let recorded = take_recorded_args(&fake_cargo);
        let entry = entry_for(&sb.cache, &repo.a);
        let wrapper = match subcommand {
            "build" => entry.rustc_wrapper(),
            _ => entry.clippy_wrapper(),
        };
        for (key, path) in [
            ("build.build-dir", entry.shared_build_dir()),
            ("build.rustc-workspace-wrapper", wrapper),
        ] {
            let value = config_value(&recorded, key);
            assert_eq!(
                decode_basic_string(&value).as_deref(),
                Some(path.to_str().unwrap()),
                "{key}={value} must be a TOML basic string holding the path"
            );
        }
    }

    let out = sb.tool(&repo.a, ["run"]).success();
    assert!(out.stdout.contains(&value_line(VALUE_A)), "{out}");
    assert!(has_files(&entry_for(&sb.cache, &repo.a).shared_build_dir()));
}

#[cfg(unix)]
fn config_value(args: &[String], key: &str) -> String {
    let prefix = format!("{key}=");
    let values: Vec<&str> = args
        .windows(2)
        .filter(|pair| pair[0] == "--config")
        .filter_map(|pair| pair[1].strip_prefix(&prefix))
        .collect();
    assert_eq!(
        values.len(),
        1,
        "expected one --config {key}=...: {args:#?}"
    );
    values[0].to_owned()
}

#[cfg(unix)]
fn decode_basic_string(literal: &str) -> Option<String> {
    let body = literal.strip_prefix('"')?.strip_suffix('"')?;
    let mut decoded = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        decoded.push(match c {
            '\\' => match chars.next()? {
                'b' => '\u{8}',
                't' => '\t',
                'n' => '\n',
                'f' => '\u{c}',
                'r' => '\r',
                '"' => '"',
                '\\' => '\\',
                'u' => unicode_escape(&mut chars, 4)?,
                'U' => unicode_escape(&mut chars, 8)?,
                _ => return None,
            },
            // An unescaped quote ends the string early; control characters other than tab must
            // be escaped.
            '"' | '\0'..='\u{8}' | '\u{a}'..='\u{1f}' | '\u{7f}' => return None,
            c => c,
        });
    }
    Some(decoded)
}

#[cfg(unix)]
fn unicode_escape(chars: &mut std::str::Chars, digits: usize) -> Option<char> {
    let hex: String = chars.by_ref().take(digits).collect();
    if hex.len() != digits || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    char::from_u32(u32::from_str_radix(&hex, 16).ok()?)
}
