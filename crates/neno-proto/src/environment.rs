//! A Local Host Session's environment (ADR 0019).
//!
//! A Session on the Local Host starts from the environment of the neno that
//! creates it, so that `xdg-open`, `wl-copy` and graphical programs work in
//! it; a Session Recovered or Moved there gets the environment of the neno
//! that Recovers or Moves it, never the one it had. The Client sends it in
//! [`CreateSession::environment`](crate::CreateSession::environment),
//! [`Attach::environment`](crate::Attach::environment) and
//! [`MoveSession::environment`](crate::MoveSession::environment); only the
//! Local Host's Client does, and only the Local Host's bridges, which the
//! Client starts with [`LOCAL_HOST_MARKER`] set, use it. Any other bridge
//! ignores it, so a remote Session keeps the environment sshd gives it.
//!
//! [`session_environment`] is what the Client sends: its own variables
//! without neno's ([`is_nenos_own`]), within [`MAX_ENVIRONMENT_LEN`].

use std::ffi::OsString;
use std::fmt;
use std::os::unix::ffi::OsStringExt;

/// The variable the Client sets on the `neno-server` processes it starts on
/// the Local Host. A bridge uses a Client's environment only when it has
/// this.
pub const LOCAL_HOST_MARKER: &str = "NENO_LOCAL_HOST";

/// The most bytes an environment may take ([`environment_len`]): well
/// within a frame, and more than a desktop's environment takes.
pub const MAX_ENVIRONMENT_LEN: usize = 256 * 1024;

/// One environment variable: its name and value, as bytes. Its `Debug`
/// shows the name and only the value's length, so that no log ever holds
/// a value (an environment may carry tokens).
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
#[prost(skip_debug)]
pub struct EnvVar {
    /// The name: not empty, without `=` or NUL.
    #[prost(bytes = "vec", tag = "1")]
    pub name: Vec<u8>,
    /// The value: without NUL.
    #[prost(bytes = "vec", tag = "2")]
    pub value: Vec<u8>,
}

impl EnvVar {
    /// The variable `name`=`value`.
    pub fn new(name: impl Into<Vec<u8>>, value: impl Into<Vec<u8>>) -> EnvVar {
        EnvVar {
            name: name.into(),
            value: value.into(),
        }
    }
}

impl fmt::Debug for EnvVar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvVar")
            .field("name", &String::from_utf8_lossy(&self.name))
            .field("value", &format_args!("<{} bytes>", self.value.len()))
            .finish()
    }
}

/// Whether neno sets `name` itself, so that a Session never takes it from a
/// Client: `TERM`, `COLORTERM` and every `NENO_*`.
pub fn is_nenos_own(name: &[u8]) -> bool {
    name == b"TERM" || name == b"COLORTERM" || name.starts_with(b"NENO_")
}

/// The bytes `environment` takes: each name and value, with an `=` and a
/// NUL, as in a process's environment block.
pub fn environment_len(environment: &[EnvVar]) -> usize {
    environment
        .iter()
        .map(|var| var.name.len() + var.value.len() + 2)
        .sum()
}

/// The environment a Client sends for a Local Host Session: `vars` without
/// neno's own ([`is_nenos_own`]) or any a shell couldn't be given, in
/// order, leaving out any that would take it over [`MAX_ENVIRONMENT_LEN`].
pub fn session_environment(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<EnvVar> {
    let mut environment = Vec::new();
    let mut len = 0;
    for (name, value) in vars {
        let var = EnvVar::new(name.into_vec(), value.into_vec());
        let var_len = environment_len(std::slice::from_ref(&var));
        if is_nenos_own(&var.name) || check_var(&var).is_err() {
            continue;
        }
        if len + var_len > MAX_ENVIRONMENT_LEN {
            continue;
        }
        len += var_len;
        environment.push(var);
    }
    environment
}

/// Refuses an environment over [`MAX_ENVIRONMENT_LEN`] or with a variable a
/// shell can't be given.
pub fn check_environment(environment: &[EnvVar]) -> Result<(), String> {
    let len = environment_len(environment);
    if len > MAX_ENVIRONMENT_LEN {
        return Err(format!(
            "the environment takes {len} bytes, more than {MAX_ENVIRONMENT_LEN}"
        ));
    }
    environment.iter().try_for_each(check_var)
}

fn check_var(var: &EnvVar) -> Result<(), String> {
    let name = String::from_utf8_lossy(&var.name);
    if var.name.is_empty() {
        Err("an environment variable has no name".to_owned())
    } else if var.name.contains(&b'=') || var.name.contains(&0) {
        Err(format!(
            "the environment variable name {name:?} holds `=` or NUL"
        ))
    } else if var.value.contains(&0) {
        Err(format!(
            "the value of the environment variable {name} holds NUL"
        ))
    } else {
        Ok(())
    }
}
