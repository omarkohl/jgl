use std::io::Write;
use std::path::Path;

use anyhow::Result;

use crate::config::Config;

/// Unregister a repo or, if there are `groups`, only remove it from them.
///
/// # Errors
/// Returns an error if the config cannot be loaded or saved, `target` does not
/// match one repo, or the repo is not in one of the groups.
pub fn run(
    config_path: &Path,
    target: &str,
    groups: &[String],
    out: &mut impl Write,
) -> Result<()> {
    let mut config = Config::load_or_default(config_path)?;
    let (changed, suffix) = if groups.is_empty() {
        (config.remove_repo(target)?, String::new())
    } else {
        let suffix = format!(" from group {}", groups.join(", "));
        (config.leave_groups(target, groups)?, suffix)
    };
    config.save(config_path)?;
    for repo in changed {
        writeln!(out, "Removed {}{suffix}", repo.path)?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn remove_from_group_keeps_repo() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        std::fs::write(
            &config_path,
            "[[repos]]\npath = \"/a/foo\" # mine\ngroups = [\"work\", \"oss\"]\n",
        )
        .unwrap();
        let remove = |groups: &[&str]| {
            let groups: Vec<String> = groups.iter().map(|g| (*g).to_owned()).collect();
            let mut out = Vec::new();
            run(&config_path, "foo", &groups, &mut out)?;
            anyhow::Ok(String::from_utf8(out)?)
        };
        let content = || std::fs::read_to_string(&config_path).unwrap();

        // A wrong group changes nothing
        let err = remove(&["work", "wrok"]).unwrap_err();
        assert_eq!(err.to_string(), "foo is not in group wrok");
        assert!(content().contains("work"));

        assert_eq!(
            remove(&["work"]).unwrap(),
            "Removed /a/foo from group work\n"
        );
        assert_eq!(
            content(),
            "[[repos]]\npath = \"/a/foo\" # mine\ngroups = [\"oss\"]\n"
        );
        remove(&["oss"]).unwrap();
        assert_eq!(content(), "[[repos]]\npath = \"/a/foo\" # mine\n");
        assert_eq!(remove(&[]).unwrap(), "Removed /a/foo\n");
        assert_eq!(content(), "");
    }
}
