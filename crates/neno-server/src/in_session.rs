//! The `neno` command inside Sessions. The shell integration defines `neno`
//! as a shell function that runs `neno-server neno ARGS...` from the
//! Session's own Release, so `PATH` stays as the user's files made it. Its
//! commands (`neno get`, later) are written here, once for every shell.

use std::ffi::OsString;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::release::ReleaseIdentity;

#[derive(Parser)]
#[command(
    name = "neno",
    about = "neno's commands inside a Session",
    disable_version_flag = true
)]
struct Neno {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Print the identity of the Release that runs this Session.
    Version,
}

/// Runs `neno ARGS...`.
pub fn run(args: Vec<OsString>) -> ExitCode {
    let neno = match Neno::try_parse_from(std::iter::once(OsString::from("neno")).chain(args)) {
        Ok(neno) => neno,
        Err(error) => {
            let _ = error.print();
            return ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2));
        }
    };
    match neno.command {
        Some(Command::Version) => print!("{}", ReleaseIdentity::current()),
        None => {
            let mut help = <Neno as clap::CommandFactory>::command();
            print!("{}", help.render_help());
        }
    }
    ExitCode::SUCCESS
}
