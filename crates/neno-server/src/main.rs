//! `neno-server`: the program neno installs on each Host.

mod release;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

use release::ReleaseIdentity;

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
    Version {
        /// Also print the SHA-256 of this binary, which installers compare
        /// with the digest they expect before activating a Release.
        #[arg(long)]
        sha256: bool,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Version { sha256 } => version(sha256),
    }
}

fn version(sha256: bool) -> ExitCode {
    print!("{}", ReleaseIdentity::current());
    if sha256 {
        match release::own_sha256() {
            Ok(digest) => println!("sha256: {digest}"),
            Err(error) => {
                eprintln!("neno-server: cannot read its own binary: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}
