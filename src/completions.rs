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

/// Candidates for arguments that select repos: names of groups and repos
/// that are not ignored.
pub fn targets(current: &OsStr) -> Vec<CompletionCandidate> {
    let mut config = load_config();
    config.take_ignored();
    let groups = config.groups().into_iter().map(str::to_owned);
    candidates(groups.chain(labels(&config)), current)
}

/// Candidates for arguments that name a group.
pub fn groups(current: &OsStr) -> Vec<CompletionCandidate> {
    let config = load_config();
    candidates(config.groups().into_iter().map(str::to_owned), current)
}

/// Candidates for arguments that name one repo: names of repos and directories.
pub fn repos_and_dirs(current: &OsStr) -> Vec<CompletionCandidate> {
    let mut candidates = candidates(labels(&load_config()), current);
    candidates.extend(PathCompleter::dir().complete(current));
    candidates
}

fn candidates(
    names: impl IntoIterator<Item = String>,
    current: &OsStr,
) -> Vec<CompletionCandidate> {
    let current = current.to_string_lossy();
    names
        .into_iter()
        .filter(|name| name.starts_with(&*current))
        .map(CompletionCandidate::new)
        .collect()
}

// Errors are ignored because there is no good way to report them while the user types

fn load_config() -> Config {
    crate::config_path()
        .and_then(|path| Config::load_or_default(&path))
        .unwrap_or_default()
}

fn labels(config: &Config) -> Vec<String> {
    config.labels().unwrap_or_default()
}
