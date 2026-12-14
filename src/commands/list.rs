use std::io::Write;
use std::path::Path;

use anyhow::Result;

use crate::config::Config;

/// Print one registered path per line, exactly as stored in the config.
///
/// # Errors
/// Returns an error if the config cannot be loaded or writing to `out` fails.
pub fn run(config_path: &Path, out: &mut impl Write) -> Result<()> {
    for repo in Config::load_or_default(config_path)?.repos {
        writeln!(out, "{}", repo.path)?;
    }
    Ok(())
}
