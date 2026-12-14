use clap::{Parser, Subcommand};
use clap_complete::Shell;

use crate::commands::discover::DEFAULT_DEPTH;

#[derive(Parser)]
#[command(name = "jgl", version, about = "Multi-repo manager for jujutsu (jj)")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Add a repository to the config
    Add {
        /// Path to the jj repository
        path: String,
    },
    /// Find jj repositories in a directory and add them after confirmation
    Discover {
        /// Directory to search recursively
        #[arg(default_value = ".")]
        path: String,
        /// How many directory levels below PATH to search; 0 checks only PATH itself
        #[arg(short, long, default_value_t = DEFAULT_DEPTH)]
        depth: usize,
        /// Add the repositories without confirmation
        #[arg(short, long)]
        yes: bool,
    },
    /// Generate shell completions
    Completions { shell: Shell },
    /// Run `jj git fetch` in all registered repositories
    Fetch {
        /// Show full jj output for each repository
        #[arg(short, long)]
        verbose: bool,
        /// Rebase working-copy branch after each fetch (overrides config)
        #[arg(long, overrides_with = "no_rebase")]
        rebase: bool,
        /// Do not rebase after fetch (overrides config)
        #[arg(long, overrides_with = "rebase")]
        no_rebase: bool,
        /// Branch or other revset to rebase onto, `trunk()` by default.
        /// Implies --rebase (overrides config)
        #[arg(long, value_name = "REVSET", conflicts_with = "no_rebase")]
        rebase_onto: Option<String>,
        /// Keep rebase even if it introduces conflicts (overrides config)
        #[arg(long, overrides_with = "without_conflicts")]
        with_conflicts: bool,
        /// Undo rebase if it introduces conflicts (overrides config)
        #[arg(long, overrides_with = "with_conflicts")]
        without_conflicts: bool,
        /// Idle timeout in seconds: kill `jj git fetch` if it produces no output
        /// for this long. 0 disables the timeout. (overrides config)
        #[arg(long)]
        idle_timeout: Option<u64>,
    },
    /// List all registered repositories, one path per line
    List,
    /// Remove a repository from the config (does not delete any files)
    Remove {
        /// Path to the jj repository; it does not have to exist anymore
        path: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
