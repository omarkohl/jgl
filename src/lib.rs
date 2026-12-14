pub mod cli;
pub mod commands;
pub mod completions;
pub mod config;
mod config_edit;
pub mod targets;

use anyhow::Result;
use clap::{CommandFactory, Parser};
use clap_complete::CompleteEnv;
use etcetera::{choose_app_strategy, AppStrategy, AppStrategyArgs};

use std::time::Duration;

use cli::{Cli, Command};

/// Value of a `--flag`/`--no-flag` pair; `None` if neither is given.
const fn flag_pair(cli_true: bool, cli_false: bool) -> Option<bool> {
    if cli_true {
        Some(true)
    } else if cli_false {
        Some(false)
    } else {
        None
    }
}

/// # Errors
/// Returns an error if argument parsing fails or the subcommand returns an error.
pub fn run() -> Result<()> {
    // Handles the calls of the completion scripts; must run before any output
    CompleteEnv::with_factory(Cli::command)
        .var(completions::ENV_VAR)
        .complete();

    let cli = Cli::parse();

    if let Command::Completions { shell } = cli.command {
        return completions::write_script(shell, &mut std::io::stdout());
    }

    let config_path = config_path()?;

    match cli.command {
        Command::Completions { .. } => unreachable!(),
        Command::Add {
            path, ignore: true, ..
        } => commands::add::ignore(&config_path, &path, &mut std::io::stdout()),
        Command::Add { path, groups, .. } => {
            commands::add::run(&config_path, &path, &groups, &mut std::io::stdout())
        }
        Command::Discover {
            path,
            depth,
            yes,
            groups,
        } => commands::discover::run(
            &config_path,
            &path,
            depth,
            yes,
            &groups,
            &mut std::io::stdin().lock(),
            &mut std::io::stdout(),
        ),
        Command::List { targets } => {
            commands::list::run(&config_path, &targets, &mut std::io::stdout())
        }
        Command::Remove { target, groups } => {
            commands::remove::run(&config_path, &target, &groups, &mut std::io::stdout())
        }
        Command::Fetch {
            targets,
            verbose,
            remotes,
            rebase,
            no_rebase,
            rebase_onto,
            with_conflicts,
            without_conflicts,
            idle_timeout,
        } => {
            let config = config::Config::load_or_default(&config_path)?;
            let with_conflicts = flag_pair(with_conflicts, without_conflicts)
                .or(config.fetch.with_conflicts)
                .unwrap_or(false);
            let idle_timeout_secs = idle_timeout
                .or(config.fetch.idle_timeout)
                .unwrap_or(commands::fetch::DEFAULT_IDLE_TIMEOUT_SECS);
            commands::fetch::run(
                &config_path,
                &commands::fetch::FetchOptions {
                    targets,
                    verbose,
                    remotes,
                    rebase: flag_pair(rebase || rebase_onto.is_some(), no_rebase),
                    rebase_onto,
                    with_conflicts,
                    idle_timeout: Duration::from_secs(idle_timeout_secs),
                },
                &mut std::io::stdout(),
            )
        }
    }
}

fn config_path() -> Result<std::path::PathBuf> {
    let strategy = choose_app_strategy(AppStrategyArgs {
        top_level_domain: "io".into(),
        author: "jgl".into(),
        app_name: "jgl".into(),
    })
    .map_err(|e| anyhow::anyhow!("failed to determine config dir: {e}"))?;
    Ok(strategy.config_dir().join("config.toml"))
}
