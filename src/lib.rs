pub mod cli;
pub mod commands;
pub mod config;

use anyhow::Result;
use clap::{CommandFactory, Parser};
use clap_complete::generate;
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
    let cli = Cli::parse();

    if let Command::Completions { shell } = cli.command {
        generate(shell, &mut Cli::command(), "jgl", &mut std::io::stdout());
        return Ok(());
    }

    let config_path = config_path()?;

    match cli.command {
        Command::Completions { .. } => unreachable!(),
        Command::Add { path } => commands::add::run(&config_path, &path, &mut std::io::stdout()),
        Command::Discover { path, depth, yes } => commands::discover::run(
            &config_path,
            &path,
            depth,
            yes,
            &mut std::io::stdin().lock(),
            &mut std::io::stdout(),
        ),
        Command::List => commands::list::run(&config_path, &mut std::io::stdout()),
        Command::Remove { path } => {
            commands::remove::run(&config_path, &path, &mut std::io::stdout())
        }
        Command::Fetch {
            verbose,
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
                    verbose,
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
