use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config_edit;

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FetchConfig {
    /// Names or jj string patterns of the remotes to fetch from. When absent or
    /// empty, jj selects the remotes.
    pub remotes: Option<Vec<String>>,
    pub rebase: Option<bool>,
    /// Revset to rebase onto. When absent, `trunk()` is used.
    pub rebase_onto: Option<String>,
    pub with_conflicts: Option<bool>,
    /// Idle timeout in seconds for fetch operations. If `jj git fetch` produces
    /// no output for this many seconds, the process is killed. Set to 0 to disable.
    /// When absent, a built-in default is used.
    pub idle_timeout: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Config {
    #[serde(default)]
    pub repos: Vec<Repo>,
    #[serde(default)]
    pub fetch: FetchConfig,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq, Clone)]
pub struct Repo {
    pub path: String,
    /// Skip this repo in all commands. It stays registered, so that
    /// `jgl discover` does not offer it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore: bool,
    /// Names of the groups the repo belongs to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    /// Overrides `remotes` in `[fetch]` for this repo.
    pub remotes: Option<Vec<String>>,
    /// Overrides `rebase` in `[fetch]` for this repo.
    pub rebase: Option<bool>,
    /// Overrides `rebase_onto` in `[fetch]` for this repo.
    pub rebase_onto: Option<String>,
}

impl Config {
    /// # Errors
    /// Returns an error if the file cannot be read or is not valid TOML.
    pub fn load(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config at {}", path.display()))?;
        toml::from_str(&content)
            .with_context(|| format!("failed to parse config at {}", path.display()))
    }

    /// Write the config. Comments and formatting of an existing file are kept.
    ///
    /// # Errors
    /// Returns an error if the config directory cannot be created, or the existing
    /// file is invalid or cannot be written.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create config dir {}", parent.display()))?;
        }
        let existing = if path.exists() {
            std::fs::read_to_string(path)
                .with_context(|| format!("failed to read config at {}", path.display()))?
        } else {
            String::new()
        };
        let content = config_edit::update(&existing, self)
            .with_context(|| format!("failed to update config at {}", path.display()))?;
        std::fs::write(path, content)
            .with_context(|| format!("failed to write config to {}", path.display()))
    }

    /// # Errors
    /// Returns an error if the file exists but cannot be read or parsed.
    pub fn load_or_default(path: &Path) -> Result<Self> {
        if path.exists() {
            Self::load(path)
        } else {
            Ok(Self::default())
        }
    }

    /// Expand `~` to the home directory.
    ///
    /// # Errors
    /// Returns an error if a `~`-prefixed path is given and `HOME` is not set.
    pub fn resolve_path(path: &str) -> Result<PathBuf> {
        if let Some(rest) = path.strip_prefix("~/") {
            let home = home_dir().context("could not determine home directory")?;
            Ok(home.join(rest))
        } else if path == "~" {
            home_dir().context("could not determine home directory")
        } else {
            Ok(PathBuf::from(path))
        }
    }

    /// Expand `~` and make the path absolute.
    ///
    /// # Errors
    /// Returns an error if the home or current directory cannot be determined.
    pub fn absolute(path: &str) -> Result<PathBuf> {
        absolute_path(&Self::resolve_path(path)?)
    }

    /// Return those of `paths` that are not registered yet. Paths that are not
    /// valid UTF-8 are skipped with a warning because the config cannot store them.
    ///
    /// # Errors
    /// Returns an error if a registered path cannot be resolved.
    pub fn unregistered(&self, paths: Vec<PathBuf>) -> Result<Vec<String>> {
        let registered: HashSet<PathBuf> = self
            .repos
            .iter()
            .map(|r| Ok(identity(&Self::absolute(&r.path)?)))
            .collect::<Result<_>>()?;

        Ok(paths
            .into_iter()
            .filter(|p| !registered.contains(&identity(p)))
            .filter_map(|p| match p.into_os_string().into_string() {
                Ok(path) => Some(path),
                Err(raw) => {
                    eprintln!(
                        "warning: skipped, path is not valid UTF-8: {}",
                        raw.to_string_lossy()
                    );
                    None
                }
            })
            .collect())
    }

    /// Remove the ignored repos from this config and return them. The result is only
    /// for reading: saving it would unregister them.
    pub fn take_ignored(&mut self) -> Vec<Repo> {
        let (ignored, active) = std::mem::take(&mut self.repos)
            .into_iter()
            .partition(|r| r.ignore);
        self.repos = active;
        ignored
    }

    /// Return those of `paths` that do not belong to an ignored repo.
    ///
    /// # Errors
    /// Returns an error if a registered path cannot be resolved.
    pub fn without_ignored(&self, mut paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
        let ignored: HashSet<PathBuf> = self
            .repos
            .iter()
            .filter(|r| r.ignore)
            .map(|r| Ok(identity(&Self::absolute(&r.path)?)))
            .collect::<Result<_>>()?;
        paths.retain(|p| !ignored.contains(&identity(p)));
        Ok(paths)
    }

    /// Add a repo path. Validates existence, `.jj` presence, and no duplicates.
    ///
    /// Relative paths are stored as absolute paths, because the config must not
    /// depend on the directory `jgl` is run from. Returns the stored path.
    ///
    /// # Errors
    /// Returns an error if the path does not exist, is not a jj repository, or is already registered.
    pub fn add_repo(&mut self, path: &str) -> Result<String> {
        let resolved = Self::absolute(path)?;

        if !resolved.exists() {
            anyhow::bail!("path does not exist: {}", resolved.display());
        }

        if !resolved.join(".jj").exists() {
            anyhow::bail!(
                "path is not a jj repository (no .jj directory): {}",
                resolved.display()
            );
        }

        // Duplicate check: compare resolved forms
        if !self.find_by_path(path)?.is_empty() {
            anyhow::bail!("repository already registered: {path}");
        }

        // Keep `~` and absolute paths exactly as the user wrote them
        let stored = if Self::resolve_path(path)?.is_absolute() {
            path.to_owned()
        } else {
            resolved
                .to_str()
                .with_context(|| format!("path is not valid UTF-8: {}", resolved.display()))?
                .to_owned()
        };

        self.repos.push(Repo {
            path: stored.clone(),
            ..Default::default()
        });
        Ok(stored)
    }

    /// Add the repo at index `i` to `groups`. Returns `false` if it was already
    /// in all of them.
    pub fn join_groups(&mut self, i: usize, groups: &[String]) -> bool {
        let joined = &mut self.repos[i].groups;
        let before = joined.len();
        for group in groups {
            if !joined.contains(group) {
                joined.push(group.clone());
            }
        }
        joined.len() > before
    }

    /// Remove a repo from `groups` and return its entries. The repo stays registered.
    ///
    /// # Errors
    /// Returns an error if no repo matches, the name is ambiguous, or the repo is
    /// not in one of the groups.
    pub fn leave_groups(&mut self, target: &str, groups: &[String]) -> Result<Vec<Repo>> {
        let found = self.find_exact(target)?;
        anyhow::ensure!(!found.is_empty(), "repository not registered: {target}");
        for group in groups {
            let is_member = found.iter().any(|&i| self.repos[i].groups.contains(group));
            anyhow::ensure!(is_member, "{target} is not in group {group}");
        }
        for &i in &found {
            self.repos[i].groups.retain(|g| !groups.contains(g));
        }
        Ok(found.into_iter().map(|i| self.repos[i].clone()).collect())
    }

    /// Indices of the repos that are registered for one of `paths`.
    ///
    /// # Errors
    /// Returns an error if a registered path cannot be resolved.
    pub fn registered(&self, paths: &[PathBuf]) -> Result<Vec<usize>> {
        let wanted: HashSet<PathBuf> = paths.iter().map(|p| identity(p)).collect();
        let mut found = Vec::new();
        for (i, repo) in self.repos.iter().enumerate() {
            if wanted.contains(&identity(&Self::absolute(&repo.path)?)) {
                found.push(i);
            }
        }
        Ok(found)
    }

    /// Indices of all entries that point to `path`, which does not have to exist.
    ///
    /// # Errors
    /// Returns an error if a path cannot be resolved.
    pub fn find_by_path(&self, path: &str) -> Result<Vec<usize>> {
        // An empty path is an error in `std::path::absolute`
        if path.is_empty() {
            return Ok(vec![]);
        }
        let target = identity(&Self::absolute(path)?);
        let mut found = Vec::new();
        for (i, repo) in self.repos.iter().enumerate() {
            if identity(&Self::absolute(&repo.path)?) == target {
                found.push(i);
            }
        }
        Ok(found)
    }

    /// Remove a repo by path or name and return its entries. The path does not
    /// have to exist, so that deleted repos can be removed. A prefix of the name
    /// is not enough, because a typo must not remove a different repo.
    ///
    /// # Errors
    /// Returns an error if no repo matches or the name is ambiguous.
    pub fn remove_repo(&mut self, target: &str) -> Result<Vec<Repo>> {
        let found = self.find_exact(target)?;
        if found.is_empty() {
            anyhow::bail!("repository not registered: {target}");
        }

        let mut kept = Vec::new();
        let mut removed = Vec::new();
        for (i, repo) in std::mem::take(&mut self.repos).into_iter().enumerate() {
            if found.contains(&i) {
                removed.push(repo);
            } else {
                kept.push(repo);
            }
        }
        self.repos = kept;
        Ok(removed)
    }
}

/// Make `path` absolute. Symlinks are kept unless the path contains `..`, which
/// cannot be removed correctly without resolving them.
fn absolute_path(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)
        .with_context(|| format!("failed to make path absolute: {}", path.display()))?;
    if absolute.components().any(|c| c == Component::ParentDir) {
        return Ok(absolute
            .canonicalize()
            .unwrap_or_else(|_| remove_parent_dirs(&absolute)));
    }
    Ok(absolute)
}

/// Remove `..` textually. Only for missing paths, which cannot be resolved.
fn remove_parent_dirs(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        if component == Component::ParentDir {
            result.pop();
        } else {
            result.push(component);
        }
    }
    result
}

/// Path to compare repos by. Sees through symlinks if the path exists.
fn identity(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_jj_repo(dir: &Path) {
        std::fs::create_dir_all(dir.join(".jj")).unwrap();
    }

    #[test]
    fn deserialize_config() {
        let toml = r#"
[[repos]]
path = "~/projects/foo"

[[repos]]
path = "/home/user/bar"
"#;
        let config: Config = toml::from_str(toml).unwrap();
        assert_eq!(config.repos.len(), 2);
        assert_eq!(config.repos[0].path, "~/projects/foo");
        assert_eq!(config.repos[1].path, "/home/user/bar");
    }

    #[test]
    fn serialize_config() {
        let config = Config {
            repos: vec![Repo {
                path: "~/projects/foo".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let output = toml::to_string_pretty(&config).unwrap();
        assert!(output.contains("~/projects/foo"));
    }

    #[test]
    fn round_trip_load_save() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        let config = Config {
            repos: vec![Repo {
                path: "~/projects/foo".into(),
                ignore: true,
                groups: vec!["work".into()],
                remotes: Some(vec!["origin".into(), "upstream".into()]),
                rebase: Some(false),
                rebase_onto: Some("develop".into()),
            }],
            ..Default::default()
        };
        config.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(config, loaded);
    }

    #[test]
    fn resolve_path_expands_tilde() {
        let home = std::env::var("HOME").unwrap();
        let resolved = Config::resolve_path("~/projects/foo").unwrap();
        assert_eq!(resolved, PathBuf::from(format!("{home}/projects/foo")));
    }

    #[test]
    fn resolve_path_bare_tilde() {
        let home = std::env::var("HOME").unwrap();
        let resolved = Config::resolve_path("~").unwrap();
        assert_eq!(resolved, PathBuf::from(&home));
    }

    #[test]
    fn resolve_path_absolute() {
        let resolved = Config::resolve_path("/abs/path").unwrap();
        assert_eq!(resolved, PathBuf::from("/abs/path"));
    }

    #[test]
    fn add_repo_duplicate_rejected() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        make_jj_repo(&repo);

        let mut config = Config::default();
        config.add_repo(repo.to_str().unwrap()).unwrap();

        let err = config.add_repo(repo.to_str().unwrap()).unwrap_err();
        assert!(err.to_string().contains("already registered"));
    }

    #[test]
    fn add_repo_nonexistent_rejected() {
        let mut config = Config::default();
        let err = config.add_repo("/nonexistent/path/abc123").unwrap_err();
        assert!(err.to_string().contains("does not exist"));
    }

    #[test]
    fn add_repo_no_jj_rejected() {
        let tmp = TempDir::new().unwrap();
        let mut config = Config::default();
        let err = config.add_repo(tmp.path().to_str().unwrap()).unwrap_err();
        assert!(err.to_string().contains("not a jj repository"));
    }

    #[test]
    fn add_repo_success() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        make_jj_repo(&repo);

        let mut config = Config::default();
        config.add_repo(repo.to_str().unwrap()).unwrap();
        assert_eq!(config.repos.len(), 1);
    }

    #[test]
    fn add_repo_keeps_absolute_path_verbatim() {
        let tmp = TempDir::new().unwrap();
        make_jj_repo(tmp.path());
        let path = tmp.path().to_str().unwrap();

        let mut config = Config::default();
        assert_eq!(config.add_repo(path).unwrap(), path);
    }

    #[cfg(unix)]
    #[test]
    fn add_repo_duplicate_via_symlink_rejected() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        let link = tmp.path().join("link");
        make_jj_repo(&repo);
        std::os::unix::fs::symlink(&repo, &link).unwrap();

        let mut config = Config::default();
        config.add_repo(repo.to_str().unwrap()).unwrap();
        let err = config.add_repo(link.to_str().unwrap()).unwrap_err();
        assert!(err.to_string().contains("already registered"));
    }

    #[test]
    fn remove_repo_that_no_longer_exists() {
        let mut config = Config {
            repos: ["/gone/a", "/gone/b"]
                .map(|p| Repo {
                    path: p.into(),
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        };
        let removed = config.remove_repo("/gone/b/../a/").unwrap();
        assert_eq!(removed[0].path, "/gone/a");
        assert_eq!(config.repos.len(), 1);
        assert_eq!(config.repos[0].path, "/gone/b");
    }

    #[test]
    fn remove_repo_matches_tilde_entry() {
        let home = std::env::var("HOME").unwrap();
        let mut config = Config {
            repos: vec![Repo {
                path: "~/jgl-missing".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        config.remove_repo(&format!("{home}/jgl-missing")).unwrap();
        assert_eq!(config.repos, vec![]);
    }

    #[test]
    fn remove_repo_by_name_needs_the_full_name() {
        let mut config = Config {
            repos: ["/gone/foo-bar", "/gone/baz"]
                .map(|p| Repo {
                    path: p.into(),
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        };
        let err = config.remove_repo("foo").unwrap_err();
        assert!(err.to_string().contains("not registered"));
        config.remove_repo("foo-bar").unwrap();
        assert_eq!(config.repos.len(), 1);
        assert_eq!(config.repos[0].path, "/gone/baz");
    }

    #[test]
    fn remove_repo_not_registered_fails() {
        let err = Config::default().remove_repo("/nope").unwrap_err();
        assert!(err.to_string().contains("not registered"));
    }
}
