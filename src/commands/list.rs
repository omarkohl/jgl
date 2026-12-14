use std::io::Write;
use std::path::Path;

use anyhow::Result;

use crate::config::Config;

/// Print the paths of the repos that `targets` select, or of all repos if it is
/// empty. Ignored repos are left out. One per line, exactly as stored in the config.
///
/// # Errors
/// Returns an error if the config cannot be loaded, a target does not select a repo, or writing to `out` fails.
pub fn run(config_path: &Path, targets: &[String], out: &mut impl Write) -> Result<()> {
    let (config, selected) = Config::load_or_default(config_path)?.select_active(targets)?;
    for i in selected {
        writeln!(out, "{}", config.repos[i].path)?;
    }
    Ok(())
}
