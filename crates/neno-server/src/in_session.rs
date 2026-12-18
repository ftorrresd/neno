//! The `neno` command inside Sessions. The shell integration defines `neno`
//! as a shell function that runs `neno-server neno ARGS...` from the
//! Session's own Release, so `PATH` stays as the user's files made it. Its
//! commands are written here, once for every shell.
//!
//! `neno get FILE...` asks the neno window in Control of the Session to
//! download files to its computer's Downloads folder: it hands their
//! absolute paths to the Session's worker (`SendToClient`), which passes
//! them on, and returns at once; the window shows the Transfers.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use neno_proto::{Body, ErrorCode, SendToClient};

use crate::layout::Layout;
use crate::record::SessionId;
use crate::release::ReleaseIdentity;
use crate::sessions::{RequestError, WorkerClient};

/// How long `neno get` waits for its Session's worker.
const WORKER_TIMEOUT: Duration = Duration::from_secs(10);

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
    /// Download files to the Downloads folder of the computer whose neno
    /// window shows this Session.
    Get {
        /// The files, on this machine.
        #[arg(required = true, value_name = "FILE")]
        files: Vec<PathBuf>,
    },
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
        Some(Command::Get { files }) => return get(&files),
        None => {
            let mut help = <Neno as clap::CommandFactory>::command();
            print!("{}", help.render_help());
        }
    }
    ExitCode::SUCCESS
}

/// `neno get FILE...`.
fn get(files: &[PathBuf]) -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let mut paths = Vec::new();
    let mut failed = false;
    for file in files {
        let path = cwd.join(file);
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => paths.push(path),
            Ok(_) => {
                eprintln!("neno get: {}: not a file", file.display());
                failed = true;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("neno get: {}: no such file", file.display());
                failed = true;
            }
            Err(error) => {
                eprintln!("neno get: {}: {error}", file.display());
                failed = true;
            }
        }
    }
    if failed {
        return ExitCode::FAILURE;
    }
    match ask_client(&paths) {
        Ok(client) => {
            let names: Vec<_> = paths.iter().map(|path| file_name(path)).collect();
            println!("{}: downloading to {client}", names.join(", "));
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("neno get: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Asks the window in Control to download `paths`; the name of its
/// computer.
fn ask_client(paths: &[PathBuf]) -> Result<String, String> {
    let session = std::env::var("NENO_SESSION_ID")
        .ok()
        .and_then(|id| SessionId::parse(&id).ok())
        .ok_or("run it in a neno Session")?;
    // The Session's directory comes from the `neno` shell function; the
    // shell's environment may differ from the worker's.
    let dir = match std::env::var_os("NENO_SESSION_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => Layout::from_env()
            .map_err(|error| error.to_string())?
            .session_dir(&session),
    };
    let request = Body::SendToClient(SendToClient {
        paths: paths
            .iter()
            .map(|path| path.as_os_str().as_bytes().to_vec())
            .collect(),
    });
    let reply = WorkerClient::open_in(&dir, &session)
        .and_then(|mut worker| worker.request(request, WORKER_TIMEOUT));
    match reply {
        Ok(Body::SentToClient(sent)) => Ok(sent.client_name),
        Ok(_) => Err("the Session's worker gave an unexpected reply".to_owned()),
        Err(RequestError::Refused(error)) if error.code() == ErrorCode::NoClient => {
            Err(error.message)
        }
        Err(RequestError::Refused(error))
            if error.code() == ErrorCode::UnknownMessage
                || error.code() == ErrorCode::UnexpectedMessage =>
        {
            Err("this Session's neno-server is too old for neno get".to_owned())
        }
        Err(error) => Err(error.to_string()),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}
