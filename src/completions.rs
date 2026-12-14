//! Shell completion. The scripts call `jgl` to get the candidates, because
//! repo names are only known at run time.

use std::ffi::OsStr;
use std::io::Write;

use anyhow::{Context, Result};
use clap_complete::engine::{CompletionCandidate, PathCompleter, ValueCompleter};
use clap_complete::env::Shells;
use clap_complete::Shell;

use crate::config::Config;

/// Variable that makes `jgl` print candidates instead of running normally.
pub const ENV_VAR: &str = "COMPLETE";

/// Write the script that registers the completions in `shell`.
///
/// # Errors
/// Returns an error if the shell is not supported or writing to `out` fails.
pub fn write_script(shell: Shell, out: &mut impl Write) -> Result<()> {
    Shells::builtins()
        .completer(&shell.to_string())
        .with_context(|| format!("unsupported shell: {shell}"))?
        .write_registration(ENV_VAR, "jgl", "jgl", "jgl", out)?;
    Ok(())
}

/// Candidates for arguments that select registered repos.
pub fn targets(current: &OsStr) -> Vec<CompletionCandidate> {
    // There is no good way to report errors while the user types
    let names = load_config().and_then(|config| config.labels());
    let current = current.to_string_lossy();
    names
        .unwrap_or_default()
        .into_iter()
        .filter(|name| name.starts_with(&*current))
        .map(CompletionCandidate::new)
        .collect()
}

/// Like [`targets`], but also offers directories.
pub fn targets_and_dirs(current: &OsStr) -> Vec<CompletionCandidate> {
    let mut candidates = targets(current);
    candidates.extend(PathCompleter::dir().complete(current));
    candidates
}

fn load_config() -> Result<Config> {
    Config::load_or_default(&crate::config_path()?)
}
