use std::io::Write;
use std::path::Path;

use anyhow::Result;

use crate::config::Config;

/// Print the paths of the repos that `targets` select, or of all repos if it is
/// empty. One per line, exactly as stored in the config.
///
/// # Errors
/// Returns an error if the config cannot be loaded, a target does not select a repo, or writing to `out` fails.
pub fn run(config_path: &Path, targets: &[String], out: &mut impl Write) -> Result<()> {
    let config = Config::load_or_default(config_path)?;
    for i in config.select(targets)? {
        writeln!(out, "{}", config.repos[i].path)?;
    }
    Ok(())
}
