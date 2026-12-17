//! `neno-server`: the program neno installs on each Host.

mod attach;
mod connect;
mod create;
mod identity;
mod layout;
mod record;
mod release;
mod worker;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use create::CreateOptions;
use layout::Layout;
use release::ReleaseIdentity;
use worker::WorkerArgs;

// musl's own allocator is slow, and neno-server is a static musl binary.
// libghostty-vt allocates through this too (see neno-vt).
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Parser)]
#[command(name = "neno-server", about = "The remote half of neno")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print this Release's identity.
    Version,
    /// Create and attach Sessions.
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
    /// Run one Session (started by `session create`).
    #[command(hide = true)]
    Worker {
        #[arg(long)]
        session: String,
        #[arg(long, default_value_t = 80)]
        cols: u16,
        #[arg(long, default_value_t = 24)]
        rows: u16,
        #[arg(long, default_value_t = worker::DEFAULT_REPLAY_BUFFER)]
        replay_buffer: usize,
    },
    /// Become a Session's login shell (started by its worker on the PTY).
    #[command(hide = true)]
    ExecShell { shell: PathBuf },
}

#[derive(Subcommand)]
enum SessionCommand {
    /// Start a new Session running your login shell, and print its ID.
    Create {
        /// Width in cells until something attaches.
        #[arg(long, default_value_t = 80, value_parser = clap::value_parser!(u16).range(1..=4096))]
        cols: u16,
        /// Height in cells until something attaches.
        #[arg(long, default_value_t = 24, value_parser = clap::value_parser!(u16).range(1..=4096))]
        rows: u16,
        /// Bytes of recent output kept so a re-attach can catch up by replay.
        /// Also the most output queued for an attacher that falls behind.
        #[arg(long, default_value_t = worker::DEFAULT_REPLAY_BUFFER)]
        replay_buffer: usize,
    },
    /// Show a Session in this terminal (a debug tool). Ctrl+\ detaches and
    /// leaves the Session running.
    Attach {
        /// The Session's ID.
        session: String,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Version => {
            print!("{}", ReleaseIdentity::current());
            ExitCode::SUCCESS
        }
        Command::Session { command } => match command {
            SessionCommand::Create {
                cols,
                rows,
                replay_buffer,
            } => create(CreateOptions {
                cols,
                rows,
                replay_buffer,
            }),
            SessionCommand::Attach { session } => attach::run(&session),
        },
        Command::Worker {
            session,
            cols,
            rows,
            replay_buffer,
        } => worker::run(WorkerArgs {
            session,
            cols,
            rows,
            replay_buffer,
        }),
        Command::ExecShell { shell } => worker::shell::exec_login_shell(&shell),
    }
}

fn create(options: CreateOptions) -> ExitCode {
    let result = Layout::from_env().and_then(|layout| create::create_session(&layout, options));
    match result {
        Ok(session) => {
            println!("{session}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("neno-server: cannot create a Session: {error}");
            ExitCode::FAILURE
        }
    }
}
