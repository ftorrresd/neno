//! `neno-server`: the program neno installs on each Host.

mod release;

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
    Version,
}

fn main() {
    match Cli::parse().command {
        Command::Version => print!("{}", ReleaseIdentity::current()),
    }
}
