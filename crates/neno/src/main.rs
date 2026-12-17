//! `neno`: the neno Client.
//!
//! `neno config path|check|schema` work without a display, so that users
//! and coding agents can find and check the config file (ADR 0013).

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use neno_client_core::config::{self, Config, Diagnostic};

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
    /// Check the config file, and print each problem with its line and
    /// column. Exits with status 1 if there are errors.
    Check {
        /// The file to check, instead of the config file.
        file: Option<PathBuf>,
    },
    /// Print the config file's JSON Schema.
    Schema,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Some(Command::Config { command }) => match command {
            ConfigCommand::Path => config_path(),
            ConfigCommand::Check { file } => config_check(file),
            ConfigCommand::Schema => {
                // Ignore a closed stdout (`neno config schema | head`).
                let _ = writeln!(std::io::stdout(), "{:#}", config::schema());
                ExitCode::SUCCESS
            }
        },
        None => {
            eprintln!("neno: the window isn't built yet; see `neno --help`");
            ExitCode::FAILURE
        }
    }
}

fn config_path() -> ExitCode {
    match default_config_path() {
        Ok(path) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(code) => code,
    }
}

fn default_config_path() -> Result<PathBuf, ExitCode> {
    config::default_path().ok_or_else(|| {
        eprintln!("neno: neither XDG_CONFIG_HOME nor HOME is set");
        ExitCode::FAILURE
    })
}

/// `neno config check [FILE]`: problems as `FILE:LINE:COLUMN: error: …`.
fn config_check(file: Option<PathBuf>) -> ExitCode {
    let given = file.is_some();
    let path = match file.map_or_else(default_config_path, Ok) {
        Ok(path) => path,
        Err(code) => return code,
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound && !given => {
            println!("{} doesn't exist: neno uses its defaults", path.display());
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("neno: cannot read {}: {error}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let (diagnostics, valid) = match Config::parse(&text) {
        Ok(parsed) => (parsed.warnings, true),
        Err(invalid) => (invalid.diagnostics, false),
    };
    for diagnostic in &diagnostics {
        println!("{}", located(&path, diagnostic));
    }
    if !valid {
        ExitCode::FAILURE
    } else {
        if diagnostics.is_empty() {
            println!("{}: no problems found", path.display());
        }
        ExitCode::SUCCESS
    }
}

/// `FILE:LINE:COLUMN: error: message`, as compilers print it.
fn located(path: &Path, diagnostic: &Diagnostic) -> String {
    let place = match diagnostic.location {
        Some(location) => format!("{}:{}:{}", path.display(), location.line, location.column),
        None => path.display().to_string(),
    };
    format!("{place}: {}: {}", diagnostic.severity, diagnostic.message)
}
