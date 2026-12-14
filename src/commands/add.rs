use std::io::Write;
use std::path::Path;

use anyhow::Result;

use crate::config::Config;

/// Register the repo at `path` and add it to `groups`. With groups, the repo may
/// already be registered.
///
/// # Errors
/// Returns an error if the config cannot be loaded or saved, the path is invalid,
/// or the repo is already registered and there are no groups to add it to.
pub fn run(config_path: &Path, path: &str, groups: &[String], out: &mut impl Write) -> Result<()> {
    let mut config = Config::load_or_default(config_path)?;
    let mut entries = config.find_by_path(path)?;
    if entries.is_empty() || groups.is_empty() {
        let added = config.add_repo(path)?;
        writeln!(out, "Added {added}")?;
        entries = vec![config.repos.len() - 1];
    }
    for i in entries {
        let joined = config.join_groups(i, groups);
        let repo = &config.repos[i].path;
        let groups = groups.join(", ");
        if joined {
            writeln!(out, "Added {repo} to group {groups}")?;
        } else if !groups.is_empty() {
            writeln!(out, "{repo} is already in group {groups}")?;
        }
    }
    config.save(config_path)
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
    fn add_updates_config() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo = tmp.path().join("repo");
        make_jj_repo(&repo);

        let mut out = Vec::new();
        run(&config_path, repo.to_str().unwrap(), &[], &mut out).unwrap();

        let config = Config::load(&config_path).unwrap();
        assert_eq!(config.repos.len(), 1);
        assert_eq!(config.repos[0].path, repo.to_str().unwrap());
        assert!(String::from_utf8(out).unwrap().contains("Added"));
    }

    #[test]
    fn add_to_groups() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo = tmp.path().join("repo");
        make_jj_repo(&repo);
        let add = |groups: &[&str]| {
            let groups: Vec<String> = groups.iter().map(|g| (*g).to_owned()).collect();
            let mut out = Vec::new();
            run(&config_path, repo.to_str().unwrap(), &groups, &mut out)?;
            let config = Config::load(&config_path)?;
            assert_eq!(config.repos.len(), 1);
            anyhow::Ok((config.repos[0].groups.clone(), String::from_utf8(out)?))
        };

        assert_eq!(add(&["work"]).unwrap().0, ["work"]);
        // Already registered: only the new group is added
        assert_eq!(add(&["work", "oss", "oss"]).unwrap().0, ["work", "oss"]);
        let (groups, out) = add(&["oss"]).unwrap();
        assert_eq!(groups, ["work", "oss"]);
        assert!(out.contains("already in group oss"), "{out}");
        // Without a group it is still an error
        assert!(add(&[]).is_err());
    }

    #[test]
    fn add_nonexistent_fails() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let err = run(&config_path, "/nonexistent/path/xyz", &[], &mut Vec::new()).unwrap_err();
        assert!(err.to_string().contains("does not exist"));
    }
}
