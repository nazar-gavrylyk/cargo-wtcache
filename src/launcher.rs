use crate::exec::exec;
use crate::layout::{self, Os, WorktreePaths};
use crate::route::{Class, Route, route};
use crate::wrapper::CLIPPY_DRIVER_VAR;
use crate::{Error, Never, Result, cache, cleanup, clippy, git, guard, key, toml};
use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn launch(args: &[OsString]) -> Never {
    let route = route(args);
    match route.class {
        Class::PassThrough => exec(plain_cargo(&route)?),
        Class::Shared | Class::Clippy | Class::Isolated => run_cargo(&route),
        Class::Clean
        | Class::Prune
        | Class::Usage
        | Class::UsageError
        | Class::Version
        | Class::Help => {
            println!("{}", own_command(&route)?);
            std::process::exit(0)
        }
    }
}

fn run_cargo(route: &Route) -> Never {
    let current_dir = current_dir()?;
    let start_dir = start_dir(route, &current_dir);
    let (repo_key, worktree_root, main_clone) = match git::worktree_of(&start_dir)? {
        Some(worktree) => (
            key::repo_key(&worktree.main_clone),
            worktree.root,
            worktree.main_clone,
        ),
        // Explicitly named, so built through the cache, under its own key.
        None if route.manifest_path.is_some() || route.dir.is_some() => (
            key::standalone_key(&start_dir),
            start_dir.clone(),
            start_dir.clone(),
        ),
        None => return exec(plain_cargo(route)?),
    };
    if route.class != Class::Isolated {
        refuse_existing_wrapper(route, &start_dir)?;
    }

    let os = Os::current();
    let root = cache_root(&current_dir)?;
    let worktree_id = key::worktree_id(&worktree_root);
    let generation =
        cache::read_generation(&layout::generation_file(&root, &repo_key, &worktree_id))?;
    let paths = layout::worktree_paths(&root, &repo_key, &worktree_id, generation, os);
    cache::prepare(&paths, &worktree_root, &main_clone)?;
    exec(cargo_command(route, &paths, &start_dir)?)
}

/// The message to print on success.
fn own_command(route: &Route) -> Result<String> {
    let name = route.subcommand.as_deref().unwrap_or_default();
    match route.class {
        Class::Clean => clean(route),
        Class::Prune => Ok(cleanup::prune(&cache_root(&current_dir()?)?)),
        Class::Usage => Ok(usage(name)),
        Class::Version => Ok(VERSION_LINE.to_owned()),
        Class::Help => Ok(HELP.to_owned()),
        _ => Err(Error::new(format_args!(
            "`{}` takes no arguments; {}",
            name.display(),
            usage(name)
        ))),
    }
}

const VERSION_LINE: &str = concat!("cargo-wtcache ", env!("CARGO_PKG_VERSION"));

const HELP: &str = concat!(
    "cargo-wtcache ",
    env!("CARGO_PKG_VERSION"),
    "
Share one Cargo build cache safely across all git worktrees of a repo.

Usage:
  cargo wtcache <cargo command> [args]   run cargo with the shared cache
  cargo wtcache clean                    delete this worktree's own build outputs from the cache
  cargo wtcache prune                    delete the cached data of worktrees that no longer exist

Cache location: $CARGO_WTCACHE_DIR, otherwise the OS cache folder."
);

fn usage(command: &OsStr) -> String {
    let purpose = if command == "clean" {
        "deletes this worktree's own build outputs from the cache"
    } else {
        "deletes the cached data of worktrees that no longer exist"
    };
    format!("usage: cargo wtcache {}  ({purpose})", command.display())
}

/// The current worktree, found as for a build; never a standalone key, as `clean` names no
/// manifest.
fn clean(route: &Route) -> Result<String> {
    let current_dir = current_dir()?;
    let worktree = git::worktree_of(&start_dir(route, &current_dir))?
        .ok_or_else(|| Error::new("not in a git worktree"))?;
    cleanup::clean(
        &cache_root(&current_dir)?,
        &key::repo_key(&worktree.main_clone),
        &key::worktree_id(&worktree.root),
    )
}

fn current_dir() -> Result<PathBuf> {
    env::current_dir().map_err(|e| Error::new(format_args!("cannot read the current dir: {e}")))
}

fn cache_root(current_dir: &Path) -> Result<PathBuf> {
    let root = layout::cache_root(Os::current(), |name| env::var_os(name)).ok_or_else(|| {
        Error::new("cannot find a cache folder for this OS; set CARGO_WTCACHE_DIR")
    })?;
    Ok(current_dir.join(root))
}

/// A relative manifest path is relative to the `-C` dir, as cargo changes to it first.
fn start_dir(route: &Route, current_dir: &Path) -> PathBuf {
    let base = match &route.dir {
        Some(dir) => current_dir.join(dir),
        None => current_dir.to_path_buf(),
    };
    match route.manifest_path.as_deref().and_then(Path::parent) {
        Some(manifest_dir) if !manifest_dir.as_os_str().is_empty() => base.join(manifest_dir),
        _ => base,
    }
}

fn refuse_existing_wrapper(route: &Route, start_dir: &Path) -> Result<()> {
    let cargo_home = env::var_os("CARGO_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join(".cargo")))
        .ok_or_else(|| Error::new("cannot find the Cargo home folder; set CARGO_HOME"))?;
    let env = |name: &str| env::var_os(name);
    match guard::find_wrapper(&route.args, env, start_dir, &cargo_home, None) {
        Some(source) => Err(source.into()),
        None => Ok(()),
    }
}

fn cargo_command(route: &Route, paths: &WorktreePaths, start_dir: &Path) -> Result<Command> {
    Ok(match route.class {
        Class::Shared => cargo_with_cache(route, &route.args, paths, &paths.rustc_wrapper)?,
        Class::Clippy => {
            let split = clippy::split(&route.args);
            let mut cmd = cargo_with_cache(route, &split.cargo_args, paths, &paths.clippy_wrapper)?;
            cmd.env("CLIPPY_ARGS", split.clippy_args)
                .env(CLIPPY_DRIVER_VAR, real_clippy_driver(route, start_dir)?);
            cmd
        }
        Class::Isolated => {
            // External subcommands don't get cargo's `--config`, but do get its env.
            let mut cmd = plain_cargo(route)?;
            cmd.env("CARGO_BUILD_BUILD_DIR", &paths.isolated_dir);
            cmd
        }
        _ => plain_cargo(route)?,
    })
}

/// The cargo to run: with `+toolchain`, the rustup proxy on `PATH` resolves it, and `$CARGO`
/// (the real cargo) would ignore the toolchain; otherwise `$CARGO`, which cargo sets for
/// subcommands.
fn cargo(route: &Route) -> Result<Command> {
    match &route.toolchain {
        Some(toolchain) => {
            if !on_path("cargo") {
                return Err(Error::new(format_args!(
                    "`{}` runs rustup's cargo proxy from PATH, but no `cargo` is on PATH; \
                     put the proxy first on PATH or drop `+toolchain`",
                    toolchain.to_string_lossy()
                )));
            }
            Ok(Command::new("cargo"))
        }
        None => {
            let program = env::var_os("CARGO").filter(|v| !v.is_empty());
            Ok(Command::new(program.unwrap_or_else(|| "cargo".into())))
        }
    }
}

/// Whether `PATH` has a file called `name`, found as `Command` would find it.
fn on_path(name: &str) -> bool {
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    env::var_os("PATH").is_some_and(|path| {
        env::split_paths(&path).any(|dir| dir.join(&file).is_file())
    })
}

fn plain_cargo(route: &Route) -> Result<Command> {
    let mut cmd = cargo(route)?;
    cmd.args(&route.args);
    Ok(cmd)
}

/// Passed as `--config`, not env vars, so programs run by `run` and `test`
/// don't inherit them.
fn cargo_with_cache(
    route: &Route,
    args: &[OsString],
    paths: &WorktreePaths,
    wrapper: &Path,
) -> Result<Command> {
    let mut cmd = cargo(route)?;
    let args = match &route.toolchain {
        Some(toolchain) => {
            cmd.arg(toolchain);
            &args[1..]
        }
        None => args,
    };
    cmd.arg("--config")
        .arg(config("build.build-dir", &paths.build_dir)?)
        .arg("--config")
        .arg(config("build.rustc-workspace-wrapper", wrapper)?)
        .args(args);
    Ok(cmd)
}

fn config(key: &str, path: &Path) -> Result<String> {
    let path = path.to_str().ok_or_else(|| {
        Error::new(format_args!(
            "the cache path {} is not valid UTF-8; set CARGO_WTCACHE_DIR to another folder",
            path.display()
        ))
    })?;
    Ok(format!("{key}={}", toml::basic_string(path)))
}

/// The driver of the toolchain cargo compiles with: the sysroot is asked in `dir`, the dir cargo
/// compiles in, because rustup picks the toolchain from there.
fn real_clippy_driver(route: &Route, dir: &Path) -> Result<PathBuf> {
    let rustc = env::var_os("RUSTC")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "rustc".into());
    let mut cmd = Command::new(&rustc);
    cmd.current_dir(dir).args(&route.toolchain).args(["--print", "sysroot"]);
    let failed = |reason: String| {
        // With `+toolchain` the query only works through rustup's rustc proxy.
        let proxy = match route.toolchain {
            Some(_) => "; with +toolchain, RUSTC must be rustup's rustc proxy",
            None => "",
        };
        Error::new(format_args!(
            "cannot find the toolchain's sysroot with `{} --print sysroot` in {}{proxy}: {reason}",
            rustc.display(),
            dir.display()
        ))
    };
    let output = cmd.output().map_err(|e| failed(e.to_string()))?;
    if !output.status.success() {
        return Err(failed(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    let sysroot = String::from_utf8_lossy(&output.stdout);
    let driver = Path::new(sysroot.trim())
        .join("bin")
        .join(format!("clippy-driver{}", env::consts::EXE_SUFFIX));
    if !driver.is_file() {
        return Err(Error::new(format_args!(
            "clippy is not installed for this toolchain ({} not found); \
             install it with `rustup component add clippy`",
            driver.display()
        )));
    }
    Ok(driver)
}
