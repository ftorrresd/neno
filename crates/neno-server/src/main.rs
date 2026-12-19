//! `neno-server`: the program neno installs on each Host.

mod attach;
mod bridge;
mod child;
mod connect;
mod create;
mod doctor;
mod drops;
mod export;
mod identity;
mod in_session;
mod layout;
mod licenses;
mod moving;
mod mux;
mod query_filter;
mod recipe;
mod record;
mod recover;
mod release;
mod releases;
mod sessions;
mod storage;
mod transfer;
mod worker;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use neno_server::saved;

use create::CreateOptions;
use layout::Layout;
use release::ReleaseIdentity;
use worker::{SavingOptions, WorkerArgs};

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
    /// Check this machine for what keeps neno from working: a noexec or
    /// full home, a missing XDG_RUNTIME_DIR, host policies that end your
    /// processes at logout, and Sessions that didn't survive one. Exits
    /// with status 1 if anything is an error.
    Doctor {
        /// Print the findings as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the licence notices of neno-server and of the third-party
    /// code in it.
    Licenses,
    /// Create, list, name, attach and terminate Sessions.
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
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value_t = worker::DEFAULT_STORAGE_QUOTA, value_parser = session_quota())]
        storage_quota: u64,
        #[arg(long, default_value_t = default_snapshot_interval_ms())]
        snapshot_interval_ms: u64,
        /// Recover the Interrupted Session whose directory this is.
        #[arg(long)]
        recover: bool,
        /// Where the new Session's shell starts, as written (`~` is the
        /// home directory).
        #[arg(long, conflicts_with = "recover")]
        directory: Option<PathBuf>,
        /// The Recipe that creates the Session.
        #[arg(long, requires = "tab", conflicts_with = "recover")]
        recipe: Option<String>,
        /// The Recipe's Tab that creates the Session.
        #[arg(long, requires = "recipe")]
        tab: Option<String>,
        /// Read the commands to type into the new shell and the Local
        /// Host's environment from stdin (`create::Handover`, Protobuf).
        #[arg(long)]
        handover_on_stdin: bool,
        /// The Recovery Moves the Session onto this Release.
        #[arg(long, requires = "recover")]
        moved: bool,
    },
    /// Serve a Client on stdin and stdout: list, create and attach this
    /// machine's Sessions. Clients start it over SSH.
    Bridge {
        /// Speak the bridge protocol on stdin and stdout (the only way
        /// today).
        #[arg(long, required = true)]
        stdio: bool,
        /// The most bytes neno's saved state on this machine may take
        /// before new Sessions are refused.
        #[arg(long, default_value_t = storage::DEFAULT_TOTAL_QUOTA)]
        storage_quota: u64,
    },
    /// Move files between a Client and this machine (uploads, downloads
    /// and Drops) on stdin and stdout. Clients start it over SSH, on a
    /// channel of its own.
    Transfer {
        /// Speak the transfer protocol on stdin and stdout (the only way
        /// today).
        #[arg(long, required = true)]
        stdio: bool,
        /// The most bytes neno's saved state and Drops on this machine may
        /// take: a Drop that would go over it is refused.
        #[arg(long, default_value_t = storage::DEFAULT_TOTAL_QUOTA)]
        storage_quota: u64,
    },
    /// Carry every channel a Client needs (bridges and Transfers, of any
    /// installed Release) over stdin and stdout. Clients run it as the
    /// remote command of their one `ssh` per Host.
    Mux {
        /// Speak the mux protocol on stdin and stdout (the only way today).
        #[arg(long, required = true)]
        stdio: bool,
    },
    /// The `neno` command inside Sessions (run by the shell integration's
    /// `neno` function).
    #[command(hide = true, disable_help_flag = true)]
    Neno {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Become a Session's login shell (started by its worker on the PTY).
    #[command(hide = true)]
    ExecShell {
        shell: PathBuf,
        /// The shell's arguments.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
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
        /// The Session's name.
        #[arg(long)]
        name: Option<String>,
        /// The most bytes the Session's saved state (its screen, scrollback
        /// and history) may take on disk.
        #[arg(long, default_value_t = worker::DEFAULT_STORAGE_QUOTA, value_parser = session_quota())]
        storage_quota: u64,
        /// How often, at most, a snapshot of a changing screen is saved
        /// (for tests).
        #[arg(long, default_value_t = default_snapshot_interval_ms(), hide = true)]
        snapshot_interval_ms: u64,
        /// Where the shell starts: `~` is your home directory, and a
        /// relative path starts there. If it isn't a directory you can
        /// enter, the shell starts in your home directory, the Session's
        /// screen says so, and no command is typed.
        #[arg(long)]
        directory: Option<PathBuf>,
        /// A command to type into the shell at its first prompt; repeat for
        /// more. Each is typed at the prompt after the one before it, if
        /// that one succeeded; a failure raises an Alert. Shells other than
        /// bash and zsh get the commands listed on their screen instead.
        #[arg(long = "command", value_name = "COMMAND")]
        commands: Vec<String>,
        /// The Recipe that creates the Session, recorded in its metadata
        /// (with --tab).
        #[arg(long, requires = "tab")]
        recipe: Option<String>,
        /// The Recipe's Tab that creates the Session (with --recipe).
        #[arg(long, requires = "recipe")]
        tab: Option<String>,
    },
    /// Show a Session in this terminal (a debug tool). Ctrl+\ detaches and
    /// leaves the Session running.
    Attach {
        /// The Session's ID.
        session: String,
    },
    /// List this machine's Sessions: name, state, Release, attachers and
    /// last known working directory.
    List {
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Give a Session a name that every Client shows. An empty name removes
    /// it.
    Rename {
        /// The Session's ID.
        session: String,
        /// The new name.
        name: String,
    },
    /// Print a Session's saved screen and scrollback as plain terminal
    /// output, read from its state directory. Works while its worker runs
    /// and after it is gone. A full-screen program's screen is left out:
    /// the export shows the main screen, as the shell left it.
    Export {
        /// The Session's ID.
        session: String,
        /// Write the output to this file instead, and print what it is as
        /// JSON: the size of terminal it is meant for, and the generation
        /// and sequence number of the last event it includes.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// End a Session: hang up its shell and every program in it, kill what
    /// is left after a grace period, and delete its saved state.
    Terminate {
        /// The Session's ID.
        session: String,
    },
}

/// [`worker::DEFAULT_SNAPSHOT_INTERVAL`] for the command line.
fn default_snapshot_interval_ms() -> u64 {
    worker::DEFAULT_SNAPSHOT_INTERVAL.as_millis() as u64
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Version { sha256 } => version(sha256),
        Command::Doctor { json } => doctor::run(json),
        Command::Licenses => {
            use std::io::Write;
            // Ignore a closed stdout (`neno-server licenses | head`).
            let _ = std::io::stdout().write_all(licenses::notices().as_bytes());
            ExitCode::SUCCESS
        }
        Command::Session { command } => match command {
            SessionCommand::Create {
                cols,
                rows,
                name,
                replay_buffer,
                storage_quota,
                snapshot_interval_ms,
                directory,
                commands,
                recipe,
                tab,
            } => create(
                CreateOptions {
                    cols,
                    rows,
                    name,
                    replay_buffer,
                    saving: SavingOptions {
                        storage_quota,
                        snapshot_interval: Duration::from_millis(snapshot_interval_ms),
                    },
                    directory,
                    commands,
                    recipe: None,
                    environment: Vec::new(),
                },
                (recipe.unwrap_or_default(), tab.unwrap_or_default()),
            ),
            SessionCommand::Attach { session } => attach::run(&session),
            SessionCommand::List { json } => sessions::run_list(json),
            SessionCommand::Rename { session, name } => sessions::run_rename(&session, &name),
            SessionCommand::Terminate { session } => sessions::run_terminate(&session),
            SessionCommand::Export { session, output } => export::run(&session, output.as_deref()),
        },
        Command::Worker {
            session,
            cols,
            rows,
            replay_buffer,
            name,
            storage_quota,
            snapshot_interval_ms,
            recover,
            directory,
            recipe,
            tab,
            handover_on_stdin,
            moved,
        } => worker::run(WorkerArgs {
            session,
            cols,
            rows,
            replay_buffer,
            name,
            saving: SavingOptions {
                storage_quota,
                snapshot_interval: Duration::from_millis(snapshot_interval_ms),
            },
            recover,
            directory,
            recipe: recipe.zip(tab),
            handover_on_stdin,
            moved,
        }),
        Command::Bridge {
            stdio: _,
            storage_quota,
        } => bridge::run(bridge::BridgeArgs { storage_quota }),
        Command::Transfer {
            stdio: _,
            storage_quota,
        } => transfer::run(transfer::TransferArgs { storage_quota }),
        Command::Mux { stdio: _ } => mux::run(),
        Command::Neno { args } => in_session::run(args),
        Command::ExecShell { shell, args } => worker::shell::exec_login_shell(&shell, &args),
    }
}

/// A Session's storage quota: no saved file may grow past what a reader
/// takes in ([`saved::MAX_FILE_LEN`]).
fn session_quota() -> clap::builder::RangedU64ValueParser<u64> {
    clap::value_parser!(u64).range(1..=saved::MAX_FILE_LEN)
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

fn create(mut options: CreateOptions, (recipe, tab): (String, String)) -> ExitCode {
    let checked = (|| -> Result<(), Box<dyn std::error::Error>> {
        options.name = options
            .name
            .as_deref()
            .map(record::session_name)
            .transpose()?
            .flatten();
        if let Some(directory) = &options.directory {
            recipe::starting_directory(directory.as_os_str().as_encoded_bytes())?;
        }
        recipe::check_commands(&options.commands)?;
        options.recipe = recipe::recipe_link(&recipe, &tab)?;
        Ok(())
    })();
    if let Err(error) = checked {
        eprintln!("neno-server: cannot create a Session: {error}");
        return ExitCode::FAILURE;
    }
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
