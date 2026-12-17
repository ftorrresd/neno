//! `neno`: the neno Client.
//!
//! `neno config path|check|schema` work without a display, so that users
//! and coding agents can find and check the config file (ADR 0013).

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use neno_client_core::config;

#[derive(Parser)]
#[command(name = "neno", about = "A terminal whose shells live on remote Hosts")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Find and check the config file.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Print where the config file is (it may not exist yet).
    Path,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Some(Command::Config { command }) => match command {
            ConfigCommand::Path => config_path(),
        },
        None => {
            eprintln!("neno: the window isn't built yet; see `neno --help`");
            ExitCode::FAILURE
        }
    }
}

fn config_path() -> ExitCode {
    match config::default_path() {
        Some(path) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        None => {
            eprintln!("neno: neither XDG_CONFIG_HOME nor HOME is set");
            ExitCode::FAILURE
        }
    }
}
