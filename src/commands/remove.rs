use std::io::Write;
use std::path::Path;

use anyhow::Result;

use crate::config::Config;

/// # Errors
/// Returns an error if the config cannot be loaded or saved, or the path is not registered.
pub fn run(config_path: &Path, path: &str, out: &mut impl Write) -> Result<()> {
    let mut config = Config::load_or_default(config_path)?;
    let removed = config.remove_repo(path)?;
    config.save(config_path)?;
    for repo in removed {
        writeln!(out, "Removed {}", repo.path)?;
    }
    Ok(())
}
