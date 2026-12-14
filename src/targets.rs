//! Select registered repos by the targets a user gives on the command line.

use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};

use anyhow::Result;

use crate::config::Config;

impl Config {
    /// Indices of the repos that `targets` select, in config order and without
    /// duplicates. No targets select all repos.
    ///
    /// # Errors
    /// Returns an error if a target is ambiguous or matches nothing.
    pub fn select(&self, targets: &[String]) -> Result<Vec<usize>> {
        if targets.is_empty() {
            return Ok((0..self.repos.len()).collect());
        }
        let mut selected = BTreeSet::new();
        for target in targets {
            selected.extend(self.find(target)?);
        }
        Ok(selected.into_iter().collect())
    }

    /// Find the repos of a group, or one repo by path, name or unambiguous
    /// prefix of its name. The first kind that matches wins. Groups are first
    /// because, unlike repos, they have no second name to avoid a conflict.
    fn find(&self, target: &str) -> Result<Vec<usize>> {
        let mut found = self.find_by_group(target);
        if found.is_empty() {
            found = self.find_by_path(target)?;
        }
        if found.is_empty() {
            found = self.find_by_name(target, |name, wanted| name == wanted)?;
        }
        if found.is_empty() {
            found = self.find_by_name(target, |name, wanted| name.starts_with(wanted))?;
        }
        anyhow::ensure!(
            !found.is_empty(),
            "no registered repository or group matches: {target}"
        );
        Ok(found)
    }

    fn find_by_group(&self, group: &str) -> Vec<usize> {
        self.repos
            .iter()
            .enumerate()
            .filter(|(_, repo)| repo.groups.iter().any(|g| g == group))
            .map(|(i, _)| i)
            .collect()
    }

    /// Names of all groups, sorted and without duplicates.
    pub fn groups(&self) -> BTreeSet<&str> {
        self.repos
            .iter()
            .flat_map(|repo| &repo.groups)
            .map(String::as_str)
            .collect()
    }

    /// Find a repo by path or full name. The result is empty if nothing matches.
    ///
    /// # Errors
    /// Returns an error if the name is ambiguous.
    pub fn find_exact(&self, target: &str) -> Result<Vec<usize>> {
        let found = self.find_by_path(target)?;
        if found.is_empty() {
            return self.find_by_name(target, |name, wanted| name == wanted);
        }
        Ok(found)
    }

    /// Compare the last components of each path with those of `target`.
    /// `matches` compares the directory names; the parents must be equal.
    fn find_by_name(
        &self,
        target: &str,
        matches: impl Fn(&str, &str) -> bool,
    ) -> Result<Vec<usize>> {
        if target.is_empty() {
            return Ok(vec![]);
        }
        let (wanted_parents, wanted_name) = match target.rsplit_once('/') {
            Some((parents, name)) => (parents.split('/').collect(), name),
            None => (vec![], target),
        };

        let paths = self.repo_paths()?;
        let found: Vec<usize> = paths
            .iter()
            .enumerate()
            .filter(|(_, path)| {
                let components = normal_components(path);
                components.split_last().is_some_and(|(name, parents)| {
                    matches(name, wanted_name) && ends_with(parents, &wanted_parents)
                })
            })
            .map(|(i, _)| i)
            .collect();

        // Entries with the same path have the same label and are not ambiguous
        let labels = compute_labels(&paths);
        let distinct: BTreeSet<&str> = found.iter().map(|&i| labels[i].as_str()).collect();
        if distinct.len() > 1 {
            let matches: Vec<&str> = distinct.into_iter().collect();
            anyhow::bail!(
                "repository name is ambiguous: {target}\nmatches:\n  {}",
                matches.join("\n  ")
            );
        }
        Ok(found)
    }

    /// Shortest unique name of each repo, in config order.
    ///
    /// # Errors
    /// Returns an error if a registered path cannot be resolved.
    pub fn labels(&self) -> Result<Vec<String>> {
        Ok(compute_labels(&self.repo_paths()?))
    }

    fn repo_paths(&self) -> Result<Vec<PathBuf>> {
        self.repos
            .iter()
            .map(|r| Self::resolve_path(&r.path))
            .collect()
    }
}

fn ends_with(components: &[String], suffix: &[&str]) -> bool {
    components.len() >= suffix.len()
        && components[components.len() - suffix.len()..]
            .iter()
            .zip(suffix)
            .all(|(a, b)| a == b)
}

/// Normal components only (skip root, prefix, etc.)
fn normal_components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// Compute the minimum unique path suffix for each entry (using `/` as separator).
///
/// Each label uses just the last directory component unless two or more paths share
/// the same suffix, in which case more leading components are added until all labels
/// are distinct.
fn compute_labels(paths: &[PathBuf]) -> Vec<String> {
    if paths.is_empty() {
        return vec![];
    }

    let components: Vec<Vec<String>> = paths.iter().map(|p| normal_components(p)).collect();

    let mut depths = vec![1usize; paths.len()];

    loop {
        let labels: Vec<String> = components
            .iter()
            .zip(depths.iter())
            .map(|(comps, &d)| {
                let start = comps.len().saturating_sub(d);
                comps[start..].join("/")
            })
            .collect();

        // Find indices that share a label with another index
        let mut label_to_indices: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, label) in labels.iter().enumerate() {
            label_to_indices.entry(label.as_str()).or_default().push(i);
        }

        let mut changed = false;
        for indices in label_to_indices.values() {
            if indices.len() > 1 {
                for &i in indices {
                    let max_depth = components[i].len();
                    if depths[i] < max_depth {
                        depths[i] += 1;
                        changed = true;
                    }
                }
            }
        }

        if !changed {
            return labels;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::config::Repo;

    fn config(paths: &[&str]) -> Config {
        Config {
            repos: paths
                .iter()
                .map(|p| Repo {
                    path: (*p).to_owned(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn select(config: &Config, targets: &[&str]) -> Result<Vec<usize>> {
        let targets: Vec<String> = targets.iter().map(|t| (*t).to_owned()).collect();
        config.select(&targets)
    }

    #[test]
    fn select_by_path_name_and_prefix() {
        let config = config(&["/p1/my-repo", "/p2/my-repo", "/p2/other", "/p2/other-two"]);
        for (targets, expected) in [
            (vec![], vec![0, 1, 2, 3]),
            (vec!["/p2/my-repo"], vec![1]),
            (vec!["p1/my-repo"], vec![0]),
            (vec!["p1/my"], vec![0]),
            // A full name wins over a prefix of another name
            (vec!["other"], vec![2]),
            (vec!["other-"], vec![3]),
            // Config order, no duplicates
            (vec!["other", "p1/my", "p1/my-repo"], vec![0, 2]),
        ] {
            assert_eq!(select(&config, &targets).unwrap(), expected, "{targets:?}");
        }
    }

    #[test]
    fn select_rejects_ambiguous_and_unknown_targets() {
        let config = config(&["/p1/my-repo", "/p2/my-repo", "/p2/other"]);
        let error = |target| select(&config, &[target]).unwrap_err().to_string();

        for ambiguous in ["my-repo", "my"] {
            assert_eq!(
                error(ambiguous),
                format!(
                    "repository name is ambiguous: {ambiguous}\nmatches:\n  p1/my-repo\n  p2/my-repo"
                )
            );
        }
        // Parents must match in full
        for unknown in ["repo", "p/my-repo", "", "p3/other"] {
            assert!(error(unknown).contains("no registered repository or group matches"));
        }
    }

    #[test]
    fn select_by_group() {
        let mut config = config(&["/p/foo", "/p/work", "/p/bar", "/p/working"]);
        config.repos[0].groups = vec!["work".into(), "oss".into()];
        config.repos[2].groups = vec!["work".into()];

        assert_eq!(select(&config, &["work"]).unwrap(), [0, 2]);
        assert_eq!(select(&config, &["oss", "working"]).unwrap(), [0, 3]);
        // The repo with the same name as a group is still available
        assert_eq!(select(&config, &["p/work"]).unwrap(), [1]);
        // Only full group names match
        assert!(select(&config, &["os"]).is_err());
        assert_eq!(
            config.groups().into_iter().collect::<Vec<_>>(),
            ["oss", "work"]
        );
    }

    #[test]
    fn repo_that_is_registered_twice_is_not_ambiguous() {
        let config = config(&["/p1/repo", "/p1/repo"]);
        assert_eq!(select(&config, &["repo"]).unwrap(), [0, 1]);
    }

    // --- label tests ---

    #[test]
    fn compute_labels_uses_dirname() {
        let paths = vec![
            PathBuf::from("/home/user/projects/foo"),
            PathBuf::from("/home/user/work/bar"),
        ];
        let labels = compute_labels(&paths);
        assert_eq!(labels, vec!["foo".to_owned(), "bar".to_owned()]);
    }

    #[test]
    fn compute_labels_disambiguates_same_dirname() {
        let paths = vec![
            PathBuf::from("/home/user/projects/myrepo"),
            PathBuf::from("/home/user/work/myrepo"),
        ];
        let labels = compute_labels(&paths);
        assert_eq!(
            labels,
            vec!["projects/myrepo".to_owned(), "work/myrepo".to_owned()]
        );
    }

    #[test]
    fn compute_labels_three_level_disambiguation() {
        let paths = vec![
            PathBuf::from("/a/shared/parent/myrepo"),
            PathBuf::from("/b/shared/parent/myrepo"),
        ];
        let labels = compute_labels(&paths);
        // depth must reach 4 before the labels become unique
        assert_eq!(
            labels,
            vec![
                "a/shared/parent/myrepo".to_owned(),
                "b/shared/parent/myrepo".to_owned()
            ]
        );
    }

    #[test]
    fn compute_labels_single_repo() {
        let paths = vec![PathBuf::from("/home/user/projects/jgl")];
        let labels = compute_labels(&paths);
        assert_eq!(labels, vec!["jgl".to_owned()]);
    }

    #[test]
    fn compute_labels_empty() {
        let paths: Vec<PathBuf> = vec![];
        let labels = compute_labels(&paths);
        assert_eq!(labels, Vec::<String>::new());
    }
}
