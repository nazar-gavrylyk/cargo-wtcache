# cargo-wtcache

[![crates.io](https://img.shields.io/crates/v/cargo-wtcache.svg)](https://crates.io/crates/cargo-wtcache)
[![CI](https://github.com/nazar-gavrylyk/cargo-wtcache/actions/workflows/ci.yml/badge.svg)](https://github.com/nazar-gavrylyk/cargo-wtcache/actions/workflows/ci.yml)
[![license](https://img.shields.io/crates/l/cargo-wtcache.svg)](#license)

> **Retired:** use [mbx (mr-boxington)](https://github.com/jdx/mr-boxington) instead. It also shares the repo's own crates across worktrees and was 2–4× faster than cargo-wtcache on warm builds in our tests. This repo is archived and no longer maintained.

Share one Cargo build cache safely across all git worktrees of a repo. Dependencies build once; each worktree's own crates stay separate, so a build is never stale.

## Quick start

```sh
cargo install cargo-wtcache
cargo wtcache build          # instead of `cargo build`; any cargo arguments work
```

Use it the same way in every worktree: the first one builds the dependencies, the others reuse them.

Tip: `alias cw='cargo wtcache'`, then `cw test`, `cw clippy`, `cw run`.

## Why

Each worktree's own `target/` rebuilds every dependency. Pointing all worktrees at one shared build dir is unsafe: Cargo tracks the repo's own crates by relative path and file time, so a worktree can silently reuse another worktree's stale build. sccache doesn't close the gap: it can't cache build scripts or proc-macros.

On a 721-crate workspace (one machine, dev profile):

| | Time | Crates compiled |
|---|---|---|
| First worktree, cold | 957s | 721 |
| Second worktree | 154s | 31 (its own crates only) |

## Commands

| Command | What it does |
|---|---|
| `cargo wtcache <cargo command> [args]` | Runs cargo with the shared cache |
| `cargo wtcache clean` | Deletes this worktree's own builds, incremental data, temp files and its separate build folder (used by `nextest`, `fix`, etc.); shared dependencies stay |
| `cargo wtcache prune` | Deletes the data of worktrees that no longer exist, and a repo's whole folder, shared builds included, once its main clone is gone |

Which commands share the cache:

- **Shared:** `build`, `check`, `test`, `run`, `bench`, `doc`, `clippy` (and `b`, `c`, `t`, `r`, `d`).
- **Separate folder per worktree:** everything else (`nextest`, `fix`, `miri`, `clippy --fix`, other subcommands). Slower, never stale.
- **Straight to cargo:** `--version`, `--help`, and any run outside a git repo.

Final outputs stay in each worktree's normal `./target`; your own target-dir settings are kept. Works in any checkout, the main clone included.

## How it works

One build dir per repo is passed to cargo with `--config build.build-dir=...`. Each worktree also gets its own `build.rustc-workspace-wrapper` (a copy of this tool at a per-worktree path). Cargo hashes the wrapper path into the build of workspace crates only, so dependencies are shared and the repo's own crates get a separate build per worktree.

## Where the data lives

`$CARGO_WTCACHE_DIR` if set, otherwise `cargo-wtcache` inside the OS cache folder: `$XDG_CACHE_HOME` or `~/.cache` on Linux, `~/Library/Caches` on macOS, `%LOCALAPPDATA%` on Windows. One folder per repo:

- `<repo>/build/`: the shared build dir.
- `<repo>/path`: the main clone's path.
- `<repo>/wt/<id>/`: one worktree's incremental data, temp files and wrapper copy.
- `<repo>/wt/<id>/isolated/`: the worktree's separate build folder.

`prune` keeps `build/` while the repo's main clone exists, so the next worktree reuses its dependencies. Otherwise shared dependency builds are never deleted automatically: every toolchain update or `Cargo.lock` change adds a new set. Deleting `<repo>/build` (or the whole cache folder) is always safe and costs one dependency rebuild.

## Known limits

- Needs Cargo 1.91 or newer (`build.build-dir`). Tested on Linux, macOS and Windows.
- **One lock per profile:** while one worktree compiles, the others wait. A dependency rebuild after a `Cargo.lock` change blocks every worktree for its whole duration. Tests release the lock while they run.
- Path dependencies inside a worktree but excluded from the workspace are shared and can go stale.
- Relies on how Cargo hashes the workspace wrapper path, which isn't documented and could change in a future Cargo.
- Keep the cache and the worktrees on the same filesystem: Cargo hardlinks outputs into `./target` and copies them otherwise.
- Refuses to run if you already set a workspace wrapper (`RUSTC_WORKSPACE_WRAPPER` or `build.rustc-workspace-wrapper`).
- When a rustc command line is too long, Cargo passes the arguments in an `@file`. Crates built that way aren't recorded, so `clean` and `prune` can't delete their data (deleting the cache folder still works). Builds stay correct.

## Compared with other tools

| Tool | Approach | Difference |
|---|---|---|
| [cargo-berth](https://crates.io/crates/cargo-berth) | Pool of build-dir slots, seeded copy-on-write | Active worktrees don't share dependency builds |
| [cargo-worktree](https://crates.io/crates/cargo-worktree) | Separate `target/` per worktree | The opposite trade-off: nothing shared |
| sccache | Caches compiler calls | Misses build scripts, proc-macros and crates whose inputs differ per worktree |
| Cargo's planned shared cache | Built into Cargo | Experimental; first version leaves out build scripts and proc-macros |

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
