//! Refuses to run when the user already has a rustc workspace wrapper: the
//! tool's own wrapper would silently replace it.

use crate::route::strip_prefix;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::str::Chars;

const ENV_VARS: &[&str] = &[
    "RUSTC_WORKSPACE_WRAPPER",
    "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
];
const WRAPPER_KEY: &str = "rustc-workspace-wrapper";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WrapperSource {
    Env(String),
    ConfigArg(String),
    ConfigFile(PathBuf),
}

impl fmt::Display for WrapperSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "cargo-wtcache: a rustc workspace wrapper is already set by "
        )?;
        match self {
            WrapperSource::Env(name) => write!(f, "the environment variable {name}")?,
            WrapperSource::ConfigArg(value) => write!(f, "the argument --config {value}")?,
            WrapperSource::ConfigFile(file) => write!(f, "{}", file.display())?,
        }
        write!(
            f,
            "; cargo-wtcache needs its own workspace wrapper and would replace it. \
             Remove that setting to use cargo-wtcache."
        )
    }
}

/// `cwd` is where cargo runs: it reads config files from there, and a relative `--config` file
/// resolves there. The parent walk stops at `ceiling` (inclusive), or at the filesystem root.
pub fn find_wrapper(
    args: &[OsString],
    env: impl Fn(&str) -> Option<OsString>,
    cwd: &Path,
    cargo_home: &Path,
    ceiling: Option<&Path>,
) -> Option<WrapperSource> {
    env_wrapper(env)
        .or_else(|| config_arg_wrapper(args, cwd))
        .or_else(|| config_file_wrapper(cwd, cargo_home, ceiling))
}

fn env_wrapper(env: impl Fn(&str) -> Option<OsString>) -> Option<WrapperSource> {
    ENV_VARS
        .iter()
        .find(|name| env(name).is_some_and(|v| !v.is_empty()))
        .map(|name| WrapperSource::Env(name.to_string()))
}

/// A user `--config` comes after the tool's own, so it wins even when its value is empty.
fn config_arg_wrapper(args: &[OsString], cwd: &Path) -> Option<WrapperSource> {
    let mut args = args.iter().take_while(|a| *a != "--");
    while let Some(arg) = args.next() {
        let value = if arg == "--config" {
            args.next().map(|v| v.as_os_str())
        } else {
            strip_prefix(arg, "--config=")
        };
        let Some(value) = value else { continue };
        let text = value.to_string_lossy();
        if config_mentions_wrapper(&text) {
            return Some(WrapperSource::ConfigArg(text.into_owned()));
        }
        // Cargo also takes a `--config` value that is a file path.
        let file = cwd.join(value);
        if fs::read_to_string(&file).is_ok_and(|c| config_mentions_wrapper(&c)) {
            return Some(WrapperSource::ConfigFile(file));
        }
    }
    None
}

fn config_file_wrapper(
    cwd: &Path,
    cargo_home: &Path,
    ceiling: Option<&Path>,
) -> Option<WrapperSource> {
    let mut files = Vec::new();
    for dir in cwd.ancestors() {
        let cargo_dir = dir.join(".cargo");
        files.push(cargo_dir.join("config.toml"));
        files.push(cargo_dir.join("config"));
        if Some(dir) == ceiling {
            break;
        }
    }
    files.push(cargo_home.join("config.toml"));
    files.push(cargo_home.join("config"));

    files
        .into_iter()
        .find(|file| fs::read_to_string(file).is_ok_and(|c| config_sets_wrapper(&c)))
        .map(WrapperSource::ConfigFile)
}

/// Whether `contents` sets the key to a non-empty value, which is what cargo uses: an empty
/// value means unset.
pub fn config_sets_wrapper(contents: &str) -> bool {
    wrapper_values(contents).contains(&true)
}

/// Whether `contents` names the key at all, whatever its value.
pub fn config_mentions_wrapper(contents: &str) -> bool {
    !wrapper_values(contents).is_empty()
}

/// One entry per `rustc-workspace-wrapper` key in `contents`: whether its value is non-empty.
///
/// A deliberate line scan, not a TOML parser. It covers `[build]` tables, dotted keys, quoted
/// keys and inline tables alike. The key under an unrelated table is a false positive, accepted
/// because the refusal names where it was found and such configs are not realistic.
fn wrapper_values(contents: &str) -> Vec<bool> {
    let contents = contents.strip_prefix('\u{feff}').unwrap_or(contents);
    let mut values = Vec::new();
    for line in contents.lines() {
        let tokens = tokens(line);
        for (i, token) in tokens.iter().enumerate() {
            let is_key = matches!(token, Token::Text(text) if text == WRAPPER_KEY)
                && matches!(tokens.get(i + 1), Some(Token::Eq));
            if is_key {
                values.push(match tokens.get(i + 2) {
                    Some(Token::Text(text)) => !text.is_empty(),
                    Some(Token::Sep(c)) => matches!(*c, '[' | '{'),
                    _ => false,
                });
            }
        }
    }
    values
}

/// One TOML line's tokens: a key or value, decoded if quoted, with the structure around them.
#[derive(Debug)]
enum Token {
    /// A bare word, or a quoted string's decoded content.
    Text(String),
    Eq,
    /// `.`, `,`, `[`, `]`, `{` or `}`.
    Sep(char),
}

/// The tokens of `line` up to a comment. Quoted strings are decoded, so a key spelled with
/// escapes (`"rustc-workspace-\u0077rapper"`) matches the same as its plain spelling.
fn tokens(line: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {}
            '#' => break,
            '=' => out.push(Token::Eq),
            '"' => out.push(Token::Text(basic_string(&mut chars))),
            '\'' => {
                let literal: String = chars.by_ref().take_while(|&c| c != '\'').collect();
                out.push(Token::Text(literal));
            }
            '.' | ',' | '[' | ']' | '{' | '}' => out.push(Token::Sep(c)),
            c => {
                let mut text = String::from(c);
                while let Some(&next) = chars.peek() {
                    if next.is_whitespace() || "=#\"'.,[]{}".contains(next) {
                        break;
                    }
                    text.push(next);
                    chars.next();
                }
                out.push(Token::Text(text));
            }
        }
    }
    out
}

/// The content of a basic string whose opening quote was just read; the closing one is consumed.
fn basic_string(chars: &mut Peekable<Chars<'_>>) -> String {
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('b') => out.push('\u{8}'),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('f') => out.push('\u{c}'),
                Some('r') => out.push('\r'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('u') => unicode_escape(chars, 4, &mut out),
                Some('U') => unicode_escape(chars, 8, &mut out),
                // Cargo rejects other escapes, so the file is not read as a config anyway.
                _ => {}
            },
            c => out.push(c),
        }
    }
    out
}

fn unicode_escape(chars: &mut Peekable<Chars<'_>>, digits: usize, out: &mut String) {
    let hex: String = chars.by_ref().take(digits).collect();
    if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
        out.push(c);
    }
}
