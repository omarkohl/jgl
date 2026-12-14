use clap::builder::NonEmptyStringValueParser;
use clap::{Parser, Subcommand, ValueHint};
use clap_complete::{ArgValueCompleter, Shell};

use crate::commands::discover::DEFAULT_DEPTH;
use crate::completions;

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
        #[arg(value_hint = ValueHint::DirPath)]
        path: String,
        /// Ignore the repository, even if it is already registered: all commands skip
        /// it and `discover` does not offer it. To undo, add it without this option
        #[arg(long, conflicts_with = "groups")]
        ignore: bool,
        /// Add the repository to this group, even if it is already registered.
        /// Can be repeated
        #[arg(
            short,
            long = "group",
            value_name = "GROUP",
            value_parser = NonEmptyStringValueParser::new(),
            add = ArgValueCompleter::new(completions::groups)
        )]
        groups: Vec<String>,
    },
    /// Find jj repositories in a directory and add them after confirmation
    Discover {
        /// Directory to search recursively
        #[arg(default_value = ".", value_hint = ValueHint::DirPath)]
        path: String,
        /// How many directory levels below PATH to search; 0 checks only PATH itself
        #[arg(short, long, default_value_t = DEFAULT_DEPTH)]
        depth: usize,
        /// Add the repositories without confirmation
        #[arg(short, long)]
        yes: bool,
        /// Add all repositories found to this group, also those that are already
        /// registered. Can be repeated
        #[arg(
            short,
            long = "group",
            value_name = "GROUP",
            value_parser = NonEmptyStringValueParser::new(),
            add = ArgValueCompleter::new(completions::groups)
        )]
        groups: Vec<String>,
    },
    /// Generate shell completions
    Completions { shell: Shell },
    /// Run `jj git fetch` in all or some registered repositories
    Fetch {
        /// Repositories to fetch, all by default. Each is a group, a path, a name
        /// such as `foo` or `parent/foo`, or an unambiguous prefix of a name
        #[arg(value_name = "REPO|GROUP", add = ArgValueCompleter::new(completions::targets))]
        targets: Vec<String>,
        /// Show full jj output for each repository
        #[arg(short, long)]
        verbose: bool,
        /// Remote to fetch from: a name or a jj string pattern, `*` for all.
        /// Can be repeated (overrides config)
        #[arg(long = "remote", value_name = "REMOTE")]
        remotes: Option<Vec<String>>,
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
    /// List all or some registered repositories, one path per line
    List {
        /// Repositories to list, all by default; see `jgl fetch --help`
        #[arg(value_name = "REPO|GROUP", add = ArgValueCompleter::new(completions::targets))]
        targets: Vec<String>,
    },
    /// Remove a repository from the config, or only from a group (does not delete any files)
    Remove {
        /// Path (does not have to exist anymore) or full name of the repository
        #[arg(
            value_name = "REPO",
            add = ArgValueCompleter::new(completions::repos_and_dirs)
        )]
        target: String,
        /// Remove the repository only from this group and keep it registered.
        /// Can be repeated
        #[arg(
            short,
            long = "group",
            value_name = "GROUP",
            value_parser = NonEmptyStringValueParser::new(),
            add = ArgValueCompleter::new(completions::groups)
        )]
        groups: Vec<String>,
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
