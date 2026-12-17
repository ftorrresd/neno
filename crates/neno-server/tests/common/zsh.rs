//! Comparing neno's zsh with a plain login zsh: the same binary under
//! another name, which neno starts without its integration.

/// A command line that dumps a zsh's state to `~/state-<name>`, renamed
/// into place when done: variables, functions, aliases, options, traps,
/// flags and umask. It loads `zsh/parameter` first, which neno's hooks
/// load and a plain zsh loads when first asked for `$options` and the like.
pub fn dump_state(name: &str) -> String {
    format!(
        "{{ zmodload zsh/parameter; typeset -p; for f in ${{(ok)functions}}; do print -r -- \"function $f ${{(q)functions[$f]}}\"; done; \
         alias -L; setopt | sed 's/^/setopt /'; trap; print -r -- \"flags=$-\"; \
         print -r -- \"umask=$(umask)\"; }} >~/.state-{name} 2>&1; mv ~/.state-{name} ~/state-{name}"
    )
}

/// Variables that differ between any two shells, or that only say which
/// program runs or how it was started.
const DYNAMIC: &[&str] = &[
    "0",
    "'$'",
    "_",
    "ERRNO",
    "argv",
    "EPOCHREALTIME",
    "EPOCHSECONDS",
    "HISTCMD",
    "LINENO",
    "NENO_SESSION_ID",
    "OLDPWD",
    "PPID",
    "RANDOM",
    "SECONDS",
    "SHELL",
    "TTY",
    "TTYIDLE",
    "ZSH_ARGZERO",
    "ZSH_NAME",
    "ZSH_SUBSHELL",
    "pipestatus",
];

/// neno's hooks are in these, by design.
const HOOKS: &[&str] = &[
    "precmd_functions",
    "preexec_functions",
    "zshaddhistory_functions",
];

/// The variable or function an entry of a dump is about.
fn entry_name(entry: &str) -> Option<&str> {
    let Some(rest) = entry
        .strip_prefix("typeset ")
        .or_else(|| entry.strip_prefix("export "))
        .or_else(|| entry.strip_prefix("function "))
    else {
        // zsh 5.0 gives an array's value on a line of its own: `name=(...)`.
        let (name, _) = entry.split_once("=(")?;
        return name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            .then_some(name);
    };
    // Flags, such as `-i10`, come first.
    let word = rest.split(' ').find(|word| !word.starts_with('-'))?;
    Some(word.split('=').next().unwrap_or(word))
}

/// Checks that neno's zsh ended up like the plain one, apart from neno's own
/// functions and variables, its hooks, and what differs between any two
/// shells.
pub fn assert_same_state(neno_dump: &str, plain_dump: &str) {
    let comparable = |dump: &str| -> Vec<String> {
        dump.lines()
            .filter(|entry| match entry_name(entry) {
                Some(name) => {
                    !DYNAMIC.contains(&name)
                        && !HOOKS.contains(&name)
                        && !name.starts_with("__neno")
                        && name != "neno"
                }
                None => true,
            })
            .map(str::to_owned)
            .collect()
    };
    let (neno_state, plain_state) = (comparable(neno_dump), comparable(plain_dump));
    let neno_only: Vec<&String> = neno_state
        .iter()
        .filter(|entry| !plain_state.contains(entry))
        .collect();
    let plain_only: Vec<&String> = plain_state
        .iter()
        .filter(|entry| !neno_state.contains(entry))
        .collect();
    assert!(
        neno_only.is_empty() && plain_only.is_empty(),
        "neno's zsh differs from a plain login zsh:\nonly in neno's: {neno_only:#?}\n\
         only in the plain one: {plain_only:#?}"
    );
}

/// A command line that times neno's hooks, run as zsh runs them around a
/// command, against a fork (`$(:)`, the least a hook that ran a program
/// would cost), in the same shell, in turns, three times over; then prints
/// the fastest times each took, in seconds: `hook=<s> fork=<s>`. A machine
/// shared with other work slows both alike. Each hook round reports a
/// prompt.
pub const TIME_HOOKS: &str = "zmodload zsh/datetime; typeset -F h=1e9 f=1e9 d; repeat 3 { \
    s=$EPOCHREALTIME; repeat 1000 { __neno_addhistory x; __neno_preexec x x x; __neno_precmd }; \
    (( d = (EPOCHREALTIME - s) / 1000, h = d < h ? d : h )); \
    s=$EPOCHREALTIME; repeat 100 { : $(:) }; (( d = (EPOCHREALTIME - s) / 100, f = d < f ? d : f )) \
    }; print hook=$h fork=$f";

/// What one round of neno's hooks and one fork took, from the line
/// [`TIME_HOOKS`] printed.
pub fn hook_and_fork(line: &str) -> Option<(std::time::Duration, std::time::Duration)> {
    let (hook, fork) = line.strip_prefix("hook=")?.split_once(" fork=")?;
    let seconds = |s: &str| s.parse().ok().map(std::time::Duration::from_secs_f64);
    Some((seconds(hook)?, seconds(fork)?))
}
