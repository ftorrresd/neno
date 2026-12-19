//! Comparing neno's bash with a plain login bash: the same binary under
//! another name, which neno starts without its integration.

/// A command line that dumps a shell's state to `~/state-<name>`, renamed
/// into place when done: variables, functions, aliases, options, traps and
/// umask.
pub fn dump_state(name: &str) -> String {
    format!(
        "{{ declare -p; declare -F; alias; shopt | sed 's/^/shopt /'; \
         set -o | sed 's/^/shopt -o /'; trap -p; echo \"flags=$-\"; \
         echo \"umask=$(umask)\"; }} >~/.state-{name} 2>&1; mv ~/.state-{name} ~/state-{name}"
    )
}

/// Variables that differ between any two shells, or that only say which
/// program runs.
const DYNAMIC: &[&str] = &[
    "_",
    "BASH",
    "BASHPID",
    "BASH_ARGC",
    "BASH_ARGV",
    "BASH_ARGV0",
    "BASH_COMMAND",
    "BASH_LINENO",
    "BASH_SOURCE",
    "COLUMNS",
    "EPOCHREALTIME",
    "EPOCHSECONDS",
    "FUNCNAME",
    "HISTCMD",
    "LINENO",
    "LINES",
    "NENO_SESSION_ID",
    "OLDPWD",
    "PIPESTATUS",
    "PPID",
    "RANDOM",
    "SECONDS",
    "SHELL",
    "SRANDOM",
];

/// The entries of a dump that [`dump_state`] wrote, one per item.
pub fn shell_state(dump: &str) -> Vec<String> {
    let mut entries: Vec<String> = Vec::new();
    for line in dump.lines() {
        let starts_entry = ["declare ", "alias ", "trap ", "flags=", "umask=", "shopt "]
            .iter()
            .any(|prefix| line.starts_with(prefix))
            || entries.is_empty();
        if starts_entry {
            entries.push(line.to_owned());
        } else {
            // A value that spans lines.
            let last = entries.last_mut().unwrap();
            last.push('\n');
            last.push_str(line);
        }
    }
    entries
}

/// The variable or function an entry of [`shell_state`] is about.
fn entry_name(entry: &str) -> Option<&str> {
    let rest = entry.strip_prefix("declare ")?;
    let rest = rest.split_once(' ')?.1;
    Some(rest.split(['=', ' ', '\n']).next().unwrap_or(rest))
}

/// Checks that neno's bash ended up like the plain one, apart from neno's
/// own functions and variables, its hook in PROMPT_COMMAND, and what
/// differs between any two shells (the [`STARSHIP_LIKE`] prompt's timer
/// too).
pub fn assert_same_state(neno_dump: &str, plain_dump: &str) {
    let neno_state = shell_state(neno_dump);
    let plain_state = shell_state(plain_dump);
    let comparable = |state: &[String]| -> Vec<String> {
        state
            .iter()
            .filter(|entry| match entry_name(entry) {
                Some(name) => {
                    !DYNAMIC.contains(&name)
                        && !name.starts_with("__neno")
                        && name != "fx_started"
                        && name != "neno"
                        && name != "PROMPT_COMMAND"
                }
                None => true,
            })
            .cloned()
            .collect()
    };
    let neno_only: Vec<String> = comparable(&neno_state)
        .into_iter()
        .filter(|entry| !plain_state.contains(entry))
        .collect();
    let plain_only: Vec<String> = comparable(&plain_state)
        .into_iter()
        .filter(|entry| !neno_state.contains(entry))
        .collect();
    assert!(
        neno_only.is_empty() && plain_only.is_empty(),
        "neno's bash differs from a plain login bash:\nonly in neno's: {neno_only:#?}\n\
         only in the plain one: {plain_only:#?}"
    );
}

/// How many prompts (ending in `$`) a screen shows.
pub fn prompts_drawn(screen: &str) -> usize {
    screen
        .lines()
        .filter(|line| line.contains("$ ") || line.ends_with('$'))
        .count()
}

/// A prompt set up the way Starship's bash init does it, to check neno's
/// hook gets along with one: PROMPT_COMMAND is wrapped between a function
/// that saves `$?` and one that draws the prompt, and a DEBUG trap (what
/// Starship uses on bash before 4.4) starts the timer for the next command
/// once the prompt is drawn. A hook that ran after the prompt is drawn would
/// start it, and the user's time at the prompt would count. (bash 5+)
pub const STARSHIP_LIKE: &str = r#"PS1='$ '
PROMPT_COMMAND='old_hook=ran'
fx_ready= fx_started=
fx_preexec() {
    if [[ $fx_ready == true ]]; then fx_ready=false; fx_started=${EPOCHREALTIME/[.,]/}; fi
}
fx_set_status() { return "$1"; }
fx_pre() { fx_status=$?; fx_set_status "$fx_status"; }
fx_post() {
    fx_took=quick
    if [[ -n $fx_started ]] && ((${EPOCHREALTIME/[.,]/} - fx_started > 300000)); then
        fx_took=slow
    fi
    fx_started=
    PS1="[$fx_status $old_hook $fx_took] \$ "
    fx_ready=true
}
PROMPT_COMMAND=$'fx_pre\n'"$PROMPT_COMMAND"$'\nfx_post'
trap 'fx_preexec' DEBUG
"#;

/// A command line that times neno's prompt hook, as PROMPT_COMMAND runs it,
/// against a fork (`$(:)`, the least a hook that ran a program would cost),
/// in the same shell, in turns, three times over, then prints [`TIMED`].
/// bash's own `time` prints `hook=<s>` for a thousand hooks and `fork=<s>`
/// for a hundred forks each round: bash before 5.0 has no `EPOCHREALTIME`.
/// A machine shared with other work slows both alike. Each hook run reports
/// a prompt.
pub const TIME_HOOK: &str = "for round in 1 2 3; do \
    TIMEFORMAT=hook=%3R; time for ((i = 0; i < 1000; i++)); do ${__neno_hook-}; done; \
    TIMEFORMAT=fork=%3R; time for ((i = 0; i < 100; i++)); do : $(:); done; \
    done; echo timed-$((6 * 7))";

/// The line [`TIME_HOOK`] ends with, which its own command line doesn't
/// show.
pub const TIMED: &str = "timed-42";

/// What one run of neno's prompt hook and one fork took, the fastest of the
/// rounds [`TIME_HOOK`] printed on `screen`.
pub fn hook_and_fork(screen: &str) -> Option<(std::time::Duration, std::time::Duration)> {
    let fastest = |prefix: &str, runs: f64| {
        screen
            .lines()
            .filter_map(|line| line.strip_prefix(prefix)?.parse::<f64>().ok())
            .reduce(f64::min)
            .map(|seconds| std::time::Duration::from_secs_f64(seconds / runs))
    };
    Some((fastest("hook=", 1000.0)?, fastest("fork=", 100.0)?))
}
