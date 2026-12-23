//! Argument lists are shaped after what cargo 1.99 really passes to a workspace wrapper
//! (`cargo build -v`), with the paths shortened.

mod common;

use cargo_wtcache::records::{
    UnitRecord, parse_generation, parse_units, redirect_incremental, unit_line,
};
use common::os;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

const LIB_ARGS: &[&str] = &[
    "--crate-name",
    "app",
    "--edition=2021",
    "app/src/lib.rs",
    "--crate-type",
    "lib",
    "--emit=dep-info,metadata,link",
    "-C",
    "embed-bitcode=no",
    "-C",
    "debuginfo=2",
    "-C",
    "metadata=31b38754b3d1c165",
    "-C",
    "extra-filename=-c82f41ec4708e271",
    "--out-dir",
    "/c/build/debug/deps",
    "-C",
    "incremental=/c/build/debug/incremental",
    "-L",
    "dependency=/c/build/debug/deps",
    "--extern",
    "shareddep=/c/build/debug/deps/libshareddep-5d056cf2525e9ac5.rmeta",
];

/// Cargo's target probe: it goes through the workspace wrapper but builds nothing.
const PROBE_ARGS: &[&str] = &[
    "-",
    "--crate-name",
    "___",
    "--print=file-names",
    "--crate-type",
    "bin",
    "--crate-type",
    "rlib",
    "--crate-type",
    "dylib",
    "--crate-type",
    "cdylib",
    "--crate-type",
    "staticlib",
    "--crate-type",
    "proc-macro",
    "--print=sysroot",
    "--print=split-debuginfo",
    "--print=crate-name",
    "--print=cfg",
    "-Wwarnings",
];

const OUT_DIR: &str = "/c/build/debug/build/app-51f39670bd46f502/out";

fn wt_incremental() -> PathBuf {
    Path::new("/c/wt/22a24b24dada38af").join("incremental")
}

fn joined(prefix: &str, dir: &Path) -> OsString {
    let mut arg = OsString::from(prefix);
    arg.push(dir);
    arg
}

fn replaced(args: &[&str], index: usize, with: OsString) -> Vec<OsString> {
    let mut args = os(args);
    args[index] = with;
    args
}

fn lib_args_with_out_dir(out_dir: impl Into<OsString>) -> Vec<OsString> {
    let value_at = LIB_ARGS.iter().position(|a| *a == "--out-dir").unwrap() + 1;
    replaced(LIB_ARGS, value_at, out_dir.into())
}

#[test]
fn incremental_dir_in_two_args_is_replaced() {
    let dir = wt_incremental();
    let incremental_at = LIB_ARGS
        .iter()
        .position(|a| a.starts_with("incremental="))
        .unwrap();
    assert_eq!(
        redirect_incremental(&os(LIB_ARGS), &dir),
        replaced(LIB_ARGS, incremental_at, joined("incremental=", &dir))
    );
}

#[test]
fn incremental_dir_in_one_attached_arg_is_replaced() {
    let dir = wt_incremental();
    let args = [
        "--crate-name",
        "app",
        "-Copt-level=3",
        "-Cincremental=/c/build/debug/incremental",
        "-Cextra-filename=-c82f41ec4708e271",
        "--out-dir",
        "/c/build/debug/deps",
    ];
    assert_eq!(
        redirect_incremental(&os(&args), &dir),
        replaced(&args, 3, joined("-Cincremental=", &dir))
    );
}

#[test]
fn args_without_incremental_are_unchanged() {
    let args = [
        "--crate-name",
        "app",
        "-C",
        "opt-level=3",
        "-C",
        "extra-filename=-c82f41ec4708e271",
        "-Cextra-filename=-c82f41ec4708e271",
        "--out-dir",
        "/c/build/release/deps",
    ];
    assert_eq!(
        redirect_incremental(&os(&args), &wt_incremental()),
        os(&args)
    );
}

#[test]
fn incremental_value_not_after_dash_c_is_unchanged() {
    let args = ["--cfg", "incremental=/c/x", "app/src/lib.rs"];
    assert_eq!(
        redirect_incremental(&os(&args), &wt_incremental()),
        os(&args)
    );
}

#[test]
fn trailing_dash_c_is_unchanged() {
    let args = ["--crate-name", "app", "-C"];
    assert_eq!(
        redirect_incremental(&os(&args), &wt_incremental()),
        os(&args)
    );
}

#[test]
fn probes_are_unchanged() {
    for args in [&["-vV"][..], PROBE_ARGS, &[]] {
        assert_eq!(redirect_incremental(&os(args), &wt_incremental()), os(args));
    }
}

#[test]
fn unit_line_from_cargos_args() {
    assert_eq!(
        unit_line(&os(LIB_ARGS), None).unwrap().as_deref(),
        Some("app\t-c82f41ec4708e271\t/c/build/debug/deps\t\n")
    );
}

#[test]
fn unit_line_with_out_dir_env() {
    assert_eq!(
        unit_line(&os(LIB_ARGS), Some(OsStr::new(OUT_DIR)))
            .unwrap()
            .as_deref(),
        Some(
            "app\t-c82f41ec4708e271\t/c/build/debug/deps\t/c/build/debug/build/app-51f39670bd46f502/out\n"
        )
    );
}

#[test]
fn unit_line_with_empty_out_dir_env() {
    assert_eq!(
        unit_line(&os(LIB_ARGS), Some(OsStr::new("")))
            .unwrap()
            .as_deref(),
        Some("app\t-c82f41ec4708e271\t/c/build/debug/deps\t\n")
    );
}

#[test]
fn unit_line_from_attached_forms() {
    let args = [
        "--crate-name=build_script_build",
        "--edition=2021",
        "app/build.rs",
        "-Cmetadata=edec1ff6a429d17b",
        "-Cextra-filename=-d8fab0523563343c",
        "--out-dir=/c/build/debug/build/app-d8fab0523563343c",
    ];
    assert_eq!(
        unit_line(&os(&args), None).unwrap().as_deref(),
        Some(
            "build_script_build\t-d8fab0523563343c\t/c/build/debug/build/app-d8fab0523563343c\t\n"
        )
    );
}

#[test]
fn unit_line_without_extra_filename() {
    let args = [
        "--crate-name",
        "app",
        "--crate-type",
        "lib",
        "-C",
        "metadata=31b38754b3d1c165",
        "--out-dir",
        "/c/build/debug/deps",
    ];
    assert_eq!(
        unit_line(&os(&args), Some(OsStr::new(OUT_DIR)))
            .unwrap()
            .as_deref(),
        Some("app\t\t/c/build/debug/deps\t/c/build/debug/build/app-51f39670bd46f502/out\n")
    );
}

#[test]
fn no_unit_line_without_out_dir() {
    let args = [
        "--crate-name",
        "app",
        "app/src/lib.rs",
        "-C",
        "extra-filename=-c82f41ec4708e271",
        "-o",
        "/c/elsewhere/libapp.rlib",
    ];
    assert_eq!(unit_line(&os(&args), None).unwrap(), None);
}

#[test]
fn no_unit_line_for_cargos_target_probe() {
    assert_eq!(
        unit_line(&os(PROBE_ARGS), Some(OsStr::new(OUT_DIR))).unwrap(),
        None
    );
}

#[test]
fn a_field_with_a_tab_or_newline_is_an_error() {
    for out_dir in ["/c/build\tdir/deps", "/c/build\ndir/deps"] {
        assert!(unit_line(&lib_args_with_out_dir(out_dir), None).is_err());
    }
    for out_dir_env in ["/c/out\tdir", "/c/out\ndir"] {
        assert!(unit_line(&os(LIB_ARGS), Some(OsStr::new(out_dir_env))).is_err());
    }
}

#[test]
fn no_unit_line_without_crate_name() {
    assert_eq!(
        unit_line(&os(&["-vV"]), Some(OsStr::new(OUT_DIR))).unwrap(),
        None
    );
    let without_name: Vec<&str> = LIB_ARGS[2..].to_vec();
    assert_eq!(unit_line(&os(&without_name), None).unwrap(), None);
    assert_eq!(
        unit_line(&os(&["app/src/lib.rs", "--crate-name"]), None).unwrap(),
        None
    );
}

#[cfg(unix)]
#[test]
fn unit_line_writes_non_utf8_paths_lossily() {
    use std::os::unix::ffi::OsStrExt;

    let args = lib_args_with_out_dir(OsStr::from_bytes(b"/c/build/\xffdeps"));
    let out_dir_env = OsStr::from_bytes(b"/c/\xfeout");
    assert_eq!(
        unit_line(&args, Some(out_dir_env)).unwrap().as_deref(),
        Some("app\t-c82f41ec4708e271\t/c/build/\u{FFFD}deps\t/c/\u{FFFD}out\n")
    );
}

fn record(name: &str, extra: &str, out_dir: &str, out_dir_env: Option<&str>) -> UnitRecord {
    UnitRecord {
        name: name.to_owned(),
        extra_filename: extra.to_owned(),
        out_dir: PathBuf::from(out_dir),
        out_dir_env: out_dir_env.map(PathBuf::from),
    }
}

/// The spec fixes no order, only that each record appears once.
fn assert_same_records(actual: Vec<UnitRecord>, expected: &[UnitRecord]) {
    assert_eq!(actual.len(), expected.len(), "{actual:#?}");
    for want in expected {
        assert!(actual.contains(want), "missing {want:#?} in {actual:#?}");
    }
}

#[test]
fn units_are_parsed_and_deduplicated() {
    let contents = "\
app\t-c82f41ec4708e271\t/c/build/debug/deps\t/c/build/debug/build/app-51f39670bd46f502/out
build_script_build\t-d8fab0523563343c\t/c/build/debug/build/app-d8fab0523563343c\t
app\t-c82f41ec4708e271\t/c/build/debug/deps\t/c/build/debug/build/app-51f39670bd46f502/out
app\t-540c0444b427afa7\t/c/build/debug/deps\t/c/build/debug/build/app-51f39670bd46f502/out
build_script_build\t-d8fab0523563343c\t/c/build/debug/build/app-d8fab0523563343c\t
";
    assert_same_records(
        parse_units(contents),
        &[
            record(
                "app",
                "-c82f41ec4708e271",
                "/c/build/debug/deps",
                Some(OUT_DIR),
            ),
            record(
                "app",
                "-540c0444b427afa7",
                "/c/build/debug/deps",
                Some(OUT_DIR),
            ),
            record(
                "build_script_build",
                "-d8fab0523563343c",
                "/c/build/debug/build/app-d8fab0523563343c",
                None,
            ),
        ],
    );
}

#[test]
fn empty_fields_are_kept_empty_and_empty_out_dir_env_is_none() {
    assert_same_records(parse_units("app\t\t\t\n"), &[record("app", "", "", None)]);
}

#[test]
fn malformed_unit_lines_are_skipped() {
    let contents = "\
\n\
garbage\n\
app\t-c82f41ec4708e271\t/c/build/debug/deps\n\
app\t-c82f41ec4708e271\t/c/build/debug/deps\t\textra\n\
shareddep\t-5d056cf2525e9ac5\t/c/build/debug/deps\t\n\
";
    assert_same_records(
        parse_units(contents),
        &[record(
            "shareddep",
            "-5d056cf2525e9ac5",
            "/c/build/debug/deps",
            None,
        )],
    );
}

#[test]
fn last_unit_line_without_newline_is_ignored() {
    // A write that failed part-way: its folders may be cut short, so it must not delete anything.
    assert_same_records(
        parse_units("app\t-c82f41ec4708e271\t/c/build/debug/deps\t"),
        &[],
    );
    assert_same_records(
        parse_units(
            "app\t-c82f41ec4708e271\t/c/build/debug/deps\t\n\
             app\t-540c0444b427afa7\t/c/build/debug/deps\t/c/build/debug/b",
        ),
        &[record(
            "app",
            "-c82f41ec4708e271",
            "/c/build/debug/deps",
            None,
        )],
    );
}

#[test]
fn no_units_in_empty_contents() {
    assert_same_records(parse_units(""), &[]);
}

#[test]
fn empty_generation_is_zero() {
    for contents in ["", " ", "\n", " \r\n\t"] {
        assert_eq!(parse_generation(contents), Some(0), "{contents:?}");
    }
}

#[test]
fn generation_is_a_decimal_u32_with_whitespace_around() {
    let cases = [
        ("0", 0),
        ("7", 7),
        ("1\n", 1),
        ("  12\r\n", 12),
        ("\t3 ", 3),
        ("4294967295", u32::MAX),
    ];
    for (contents, expected) in cases {
        assert_eq!(parse_generation(contents), Some(expected), "{contents:?}");
    }
}

#[test]
fn invalid_generation_is_rejected() {
    for contents in [
        "abc",
        "-1",
        "1.5",
        "4294967296",
        "1 2",
        "0x1",
        "g1",
        "1\n2\n",
        // `str::parse::<u32>` accepts a leading `+`; the spec allows digits only.
        "+1",
        " +0\n",
    ] {
        assert_eq!(parse_generation(contents), None, "{contents:?}");
    }
}
