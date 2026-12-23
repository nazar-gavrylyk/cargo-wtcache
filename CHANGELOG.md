# Changelog

All notable changes to this project are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Fixed

- A `--config` argument that sets `rustc-workspace-wrapper` is refused even when its value is empty or it comes from a config file given as `--config <path>`. Before, these overrode the worktree's own wrapper, so worktrees could share their build.
- The wrapper check reads config from the current dir (or `-C`), as cargo does, not from the `--manifest-path` dir. A wrapper set only in the manifest's tree no longer refuses, and one in the current dir is found for a manifest elsewhere.
- The wrapper check reads TOML-escaped keys such as `"rustc-workspace-wrapper"`.

## [0.1.3] - 2026-12-23

### Changed

- `cargo wtcache clean` also deletes the worktree's separate build folder; the next `nextest`, `fix` or `clippy --fix` run there rebuilds its dependencies.

### Fixed

- `cargo wtcache prune` no longer deletes the shared build dir while the repo's main clone exists. Repo folders created by 0.1.x are kept until the next build in that repo; folders of repos deleted before then must be deleted by hand.

## [0.1.2] - 2026-12-23

### Changed

- `cargo wtcache --version` / `-V` prints the tool's own version and `cargo wtcache --help` / `-h` its own help, instead of cargo's. With a subcommand or other args they still go to cargo.

## [0.1.1] - 2026-12-23

### Changed

- Rewrote the README: quick start, commands table, how it works, where the data lives.

## [0.1.0] - 2026-12-23

### Added

- `cargo wtcache <cargo args>`: runs cargo with one build cache shared by all git worktrees of a repo. Dependencies build once; each worktree's own crates stay separate.
- Clippy runs through the shared cache; `clippy --fix` and unknown subcommands use a per-worktree build dir.
- `cargo wtcache clean`: deletes this worktree's own crates, incremental data and temp files.
- `cargo wtcache prune`: deletes data of worktrees that no longer exist.
