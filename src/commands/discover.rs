use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::config::Config;

/// Default for how many directory levels below the root are searched.
pub const DEFAULT_DEPTH: usize = 3;

/// Find unregistered jj repos below `root` and register them after confirmation.
/// With `groups`, add all repos found to them, also those already registered.
///
/// # Errors
/// Returns an error if `root` cannot be read, the config cannot be loaded or
/// saved, or reading the answer fails.
pub fn run(
    config_path: &Path,
    root: &str,
    max_depth: usize,
    assume_yes: bool,
    groups: &[String],
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<()> {
    let mut config = Config::load_or_default(config_path)?;
    let root = Config::absolute(root)?;
    // Large directories can take a while
    writeln!(out, "Searching {} (depth {max_depth}) ...", root.display())?;
    let found = find_repos(&root, max_depth)?;
    let all = found.len();
    let found = config.without_ignored(found)?;
    let total = found.len();
    if total < all {
        writeln!(out, "Skipped {} ignored.", all - total)?;
    }
    let mut joining = config.registered(&found)?;
    joining.retain(|&i| groups.iter().any(|g| !config.repos[i].groups.contains(g)));
    let new = config.unregistered(found)?;
    let group_names = groups.join(", ");

    if new.is_empty() && joining.is_empty() {
        if total == 0 {
            let other = if all > 0 { "other " } else { "" };
            writeln!(out, "No {other}jj repositories found.")?;
        } else {
            let in_groups = if groups.is_empty() {
                String::new()
            } else {
                format!(" and in group {group_names}")
            };
            writeln!(
                out,
                "All {total} repositories found are already registered{in_groups}."
            )?;
        }
        return Ok(());
    }

    writeln!(out, "Found {} new of {total} repositories:", new.len())?;
    for path in &new {
        writeln!(out, "  {path}")?;
    }
    if !joining.is_empty() {
        writeln!(out, "Already registered, but not in group {group_names}:")?;
        for &i in &joining {
            writeln!(out, "  {}", config.repos[i].path)?;
        }
    }

    if !assume_yes && !groups.is_empty() {
        writeln!(out, "All of them will be in group {group_names}.")?;
    }
    if !assume_yes && !confirm(input, out)? {
        writeln!(out, "Nothing added.")?;
        if !new.is_empty() {
            writeln!(
                out,
                "Use `jgl add --ignore <path>` to not be asked about a repository again."
            )?;
        }
        return Ok(());
    }

    for path in &new {
        config.add_repo(path)?;
        config.join_groups(config.repos.len() - 1, groups);
    }
    for &i in &joining {
        config.join_groups(i, groups);
    }
    config.save(config_path)?;
    if groups.is_empty() {
        writeln!(out, "Added {}.", new.len())?;
    } else {
        let total = new.len() + joining.len();
        writeln!(out, "Added {total} to group {group_names}.")?;
    }
    Ok(())
}

/// Ask for confirmation. Everything except an explicit yes means no, also end of input.
fn confirm(input: &mut impl BufRead, out: &mut impl Write) -> Result<bool> {
    write!(out, "Add them? [y/N] ")?;
    out.flush()?;
    let mut answer = String::new();
    if input.read_line(&mut answer)? == 0 {
        writeln!(out)?;
    }
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

/// Find all jj repos in `root` and up to `max_depth` levels below, sorted by path. Repos nested in other
/// repos are included. Symlinks are not followed, which also prevents loops.
fn find_repos(root: &Path, max_depth: usize) -> Result<Vec<PathBuf>> {
    let mut repos = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0)];

    while let Some((dir, depth)) = pending.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if dir == root => {
                return Err(e).with_context(|| format!("failed to read {}", dir.display()));
            }
            Err(e) => {
                eprintln!("warning: skipped {}: {e}", dir.display());
                continue;
            }
        };
        if is_repo(&dir) {
            repos.push(dir);
        }
        if depth == max_depth {
            continue;
        }
        for entry in entries.flatten() {
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            let name = entry.file_name();
            if is_dir && name != ".jj" && name != ".git" {
                pending.push((entry.path(), depth + 1));
            }
        }
    }

    repos.sort();
    Ok(repos)
}

/// In additional workspaces (`jj workspace add`) `.jj/repo` is a file that points
/// to the main repo. They are left out because they would fetch the same repo again.
fn is_repo(dir: &Path) -> bool {
    let jj = dir.join(".jj");
    jj.is_dir() && !jj.join("repo").is_file()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    struct Fixture {
        tmp: TempDir,
    }

    impl Fixture {
        fn new(repos: &[&str]) -> Self {
            let tmp = TempDir::new().unwrap();
            for repo in repos {
                std::fs::create_dir_all(tmp.path().join("root").join(repo).join(".jj/repo"))
                    .unwrap();
            }
            Self { tmp }
        }

        fn root(&self) -> PathBuf {
            self.tmp.path().join("root")
        }

        fn config_path(&self) -> PathBuf {
            self.tmp.path().join("config.toml")
        }

        fn discover(&self, assume_yes: bool, answer: &str) -> String {
            self.discover_depth(DEFAULT_DEPTH, assume_yes, answer)
        }

        fn discover_depth(&self, max_depth: usize, assume_yes: bool, answer: &str) -> String {
            let mut out = Vec::new();
            run(
                &self.config_path(),
                self.root().to_str().unwrap(),
                max_depth,
                assume_yes,
                &[],
                &mut answer.as_bytes(),
                &mut out,
            )
            .unwrap();
            String::from_utf8(out).unwrap()
        }

        /// Registered paths relative to the root
        fn registered(&self) -> Vec<String> {
            let config = Config::load_or_default(&self.config_path()).unwrap();
            config
                .repos
                .iter()
                .map(|r| {
                    let path = Path::new(&r.path).strip_prefix(self.root()).unwrap();
                    path.to_str().unwrap().to_owned()
                })
                .collect()
        }
    }

    #[test]
    fn adds_nested_repos_after_yes() {
        let f = Fixture::new(&["b", "a", "a/vendor/nested", "deep/er/c"]);
        std::fs::create_dir_all(f.root().join("no-repo")).unwrap();
        let out = f.discover(false, "y\n");
        assert!(out.contains("Found 4 new of 4"), "{out}");
        assert_eq!(f.registered(), ["a", "a/vendor/nested", "b", "deep/er/c"]);
    }

    #[test]
    fn adds_nothing_without_explicit_yes() {
        let f = Fixture::new(&["a"]);
        for answer in ["", "\n", "n\n", "what\n"] {
            let out = f.discover(false, answer);
            assert!(out.contains("Nothing added"), "{out}");
        }
        assert!(!f.config_path().exists());
    }

    #[test]
    fn skips_registered_repos() {
        let f = Fixture::new(&["a", "b"]);
        let mut config = Config::default();
        config
            .add_repo(f.root().join("a").to_str().unwrap())
            .unwrap();
        config.save(&f.config_path()).unwrap();

        let out = f.discover(true, "");
        assert!(out.contains("Found 1 new of 2"), "{out}");
        assert_eq!(f.registered(), ["a", "b"]);

        let out = f.discover(true, "");
        assert!(out.contains("All 2 repositories"), "{out}");
    }

    #[test]
    fn groups_apply_to_new_and_registered_repos() {
        let f = Fixture::new(&["a", "b"]);
        let mut config = Config::default();
        config
            .add_repo(f.root().join("a").to_str().unwrap())
            .unwrap();
        config.save(&f.config_path()).unwrap();
        let discover = |answer: &str| {
            let mut out = Vec::new();
            run(
                &f.config_path(),
                f.root().to_str().unwrap(),
                DEFAULT_DEPTH,
                false,
                &["work".to_owned()],
                &mut answer.as_bytes(),
                &mut out,
            )
            .unwrap();
            String::from_utf8(out).unwrap()
        };
        let members = || {
            let repos = Config::load(&f.config_path()).unwrap().repos;
            repos.iter().filter(|r| r.groups == ["work"]).count()
        };

        discover("n\n");
        assert_eq!(members(), 0);
        let out = discover("y\n");
        assert!(out.contains("Added 2 to group work."), "{out}");
        assert_eq!(members(), 2);
        assert_eq!(f.registered(), ["a", "b"]);
        let out = discover("");
        assert!(out.contains("registered and in group work."), "{out}");
    }

    #[test]
    fn does_not_offer_ignored_repos() {
        let f = Fixture::new(&["a", "a/nested"]);
        let ignore = |repo: &str| {
            let path = f.root().join(repo);
            let path = path.to_str().unwrap();
            crate::commands::add::ignore(&f.config_path(), path, &mut Vec::new()).unwrap();
        };
        ignore("a");
        // Repos below an ignored one are separate
        let out = f.discover(false, "n\n");
        assert!(out.contains("Skipped 1 ignored"), "{out}");
        assert!(out.contains("Found 1 new of 1"), "{out}");
        ignore("a/nested");
        let out = f.discover(false, "");
        assert!(out.contains("No other jj repositories"), "{out}");
    }

    #[test]
    fn skips_additional_workspaces() {
        let f = Fixture::new(&["main"]);
        let workspace = f.root().join("workspace/.jj");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("repo"), "../../main/.jj/repo").unwrap();
        f.discover(true, "");
        assert_eq!(f.registered(), ["main"]);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlinks() {
        let f = Fixture::new(&["a"]);
        std::os::unix::fs::symlink(f.root(), f.root().join("a/loop")).unwrap();
        f.discover(true, "");
        assert_eq!(f.registered(), ["a"]);
    }

    #[test]
    fn missing_root_fails() {
        let f = Fixture::new(&[]);
        let root = f.root();
        let err = run(
            &f.config_path(),
            root.to_str().unwrap(),
            DEFAULT_DEPTH,
            true,
            &[],
            &mut std::io::empty(),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("failed to read"));
    }

    #[test]
    fn depth_limits_search() {
        let f = Fixture::new(&["", "1", "1/2", "1/2/3"]);
        for (depth, expected) in [(0, 1), (1, 2), (2, 3), (3, 4), (usize::MAX, 4)] {
            let out = f.discover_depth(depth, false, "n\n");
            assert!(out.contains(&format!("of {expected} repo")), "{out}");
        }
    }
}
