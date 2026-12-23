# Changelog

All notable changes to this project are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Fixed

- `cargo wtcache clean` waits for the builds running in its worktree instead of deleting their wrapper copies, outputs and records under them. A build holds the worktree's lock for its whole run, so a `clean` during it waits, and so does a build that starts during a `clean`.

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
