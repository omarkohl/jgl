# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.5.0] - 2026-12-16

### Added

- Ignore repos with `jgl add --ignore <path>` or `ignore = true` in the config. All commands skip them and `jgl discover` does not offer them again

### Fixed

- `jgl fetch` shows repos without a remote as `no remote` instead of failing

## [1.4.0] - 2026-12-14

### Added

- `jgl discover [dir]` finds all jj repositories in a directory recursively (3 levels deep, see `--depth`) and adds the new ones after confirmation (`--yes` skips the question)
- `jgl list` prints all registered repositories
- Put repos into groups with `-g` in `jgl add` and `jgl discover`, or with `groups` in the config, and use them with e.g. `jgl fetch work` or `jgl list work`. `jgl remove -g` removes a repo only from a group (#3)
- `jgl fetch` accepts paths, names or unambiguous name prefixes of the repos to fetch. `jgl remove` accepts names too (#4)
- Shell completions offer the names of registered repos (#4)
- Set `rebase` per repo in the config to override the global setting (#8)
- Choose the branch to rebase onto with `--rebase-onto` or `rebase_onto` in the config, globally or per repo (#6)
- Fetch from several remotes with `--remote` or `remotes` in the config, globally or per repo (#7)
- `jgl remove <path>` unregisters a repository, even if it no longer exists on disk

### Changed

- `jgl fetch` shows how bookmarks moved in each repo (#5)
- `jgl fetch` exits with an error if a rebase fails. Conflicts (kept or undone) are not errors
- `jgl fetch` starts the next repo as soon as one finishes, so a slow repo no longer delays the others

### Fixed

- `jgl add` keeps comments and formatting in the config, and so do `jgl discover` and `jgl remove`
- `jgl add` with a relative path (e.g. `jgl add .`) stores the absolute path — previously the entry only worked from the directory where it was added. Remove old relative entries from the config and add them again
- `jgl add` detects duplicates that are registered through a symlink
- `jgl fetch` no longer panics in debug builds because of an invalid flag definition
- `jgl fetch` reports changes in non-colocated repos instead of always `unchanged`
- Align the `jgl fetch` table when repo names contain non-ASCII characters
- `jgl fetch --verbose` shows jj output and rebase errors again
- `jgl fetch --rebase` shows `no-op` instead of `rebased` when the working copy is an ancestor of `trunk()`

## [1.3.0] - 2026-04-30

Version jump from v0.5.x to v1.3.0 to signal production readiness. v1.0.0 was skipped as it can paradoxically look unfinished.

### Fixed

- Prevent terminal corruption when a fetch times out — `GIT_TERMINAL_PROMPT=0` stops git from opening `/dev/tty` for credential prompts, which previously left the console in a broken state after SIGKILL

## [0.5.1] - 2026-04-17

### Fixed

- Use `map_or` instead of `map().unwrap_or()` to satisfy new clippy lint in Rust 1.95

## [0.5.0] - 2026-04-16

### Added

- Rebase runs even when fetch fails or times out — partial successes are still rebased

### Changed

- `jgl fetch` output is now an aligned table instead of a flat list
- Rebase shows `no-op` instead of `rebased` when nothing changed

## [0.4.0] - 2026-04-15

### Added

- Live progress display during `jgl fetch` — shows per-repo status in real time instead of waiting for all fetches to complete
- Idle timeout for `jj git fetch` — avoids hanging indefinitely if a fetch stalls

## [0.3.1] - 2026-04-08

### Fixed

- Updated `fastrand` dependency from yanked `2.4.0` to `2.4.1`

## [0.3.0] - 2026-04-08

### Added

- Config file defaults for `rebase` and `with_conflicts` via a `[fetch]` section in `~/.config/jgl/config.toml` — CLI flags still override
- Shell completions for bash, zsh, and fish via `jgl completions <shell>`

### Fixed

- Rebase failure no longer dumps the full jj error to output unless `--verbose` is set — failures surface as a short `(rebase failed)` suffix

### Changed

- Renamed project from `jungle` to `jgl` — the binary was already `jgl`, so keeping the project name `jungle` was confusing. `jungle` is also taken on crates.io, making `jgl` the natural choice for `cargo install jgl`.
- Config directory moved from `~/.config/jungle/` to `~/.config/jgl/`

## [0.2.0] - 2026-04-07

### Added

- `--rebase` flag on `jgl fetch` — automatically rebase local changes after a successful fetch
- `--with-conflicts` flag on `jgl fetch` — keep a conflicted rebase instead of undoing it

## [0.1.0] - 2026-04-05

### Added

- `jgl add <path>` — register a jj repository in the config
- `jgl fetch` — run `jj git fetch` across all registered repositories in parallel (up to 4 at a time)
- Per-repo `changed` / `unchanged` status output after fetch
- Automatic short labels for each repo (disambiguated by path suffix when names collide)
- `--verbose` / `-v` flag on `jgl fetch` to show full jj output per repository

[Unreleased]: https://github.com/omarkohl/jgl/compare/v1.5.0...HEAD
[1.5.0]: https://github.com/omarkohl/jgl/compare/v1.4.0...v1.5.0
[1.4.0]: https://github.com/omarkohl/jgl/compare/v1.3.0...v1.4.0
[1.3.0]: https://github.com/omarkohl/jgl/compare/v0.5.1...v1.3.0
[0.5.1]: https://github.com/omarkohl/jgl/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/omarkohl/jgl/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/omarkohl/jgl/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/omarkohl/jgl/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/omarkohl/jgl/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/omarkohl/jgl/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/omarkohl/jgl/releases/tag/v0.1.0
