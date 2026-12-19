# neno's bash integration, written for neno (ADR 0007).
#
# The Session's worker writes this file into the Session's private state
# directory, after a header that sets the __neno_* variables below, and
# starts the shell as `-bash --posix` with ENV naming it. In POSIX mode an
# interactive bash reads nothing at start-up but $ENV, so this script runs
# first: it defines neno's functions while no user alias can change them,
# leaves POSIX mode, reads the login files as bash itself would, and only
# then installs the prompt hook, after whatever those files put in
# PROMPT_COMMAND. It prints nothing.

# Shells started from this one must not read this file again. A Local Host
# Session's environment (ADR 0019) may have had an ENV of its own: the
# worker passes it as NENO_ENV, and it comes back. Its PATH, which the
# worker passes as NENO_PATH, comes back once /etc/profile ran (below).
if [[ -n ${NENO_ENV+set} ]]; then
    ENV=$NENO_ENV
    builtin unset NENO_ENV
else
    builtin unset ENV
fi
__neno_path=${NENO_PATH-} __neno_has_path=${NENO_PATH+set}
builtin unset NENO_PATH

# The hook PROMPT_COMMAND runs first at each prompt. It appends the
# commands entered since the last prompt to the Session's own history file,
# $__neno_history (history -a writes only what passed HISTCONTROL and
# HISTIGNORE, in bash's own format), then reports the prompt to the worker
# through the Session's FIFO, $__neno_reports, as one record of NUL-ended
# key=value fields and an empty field (see the worker's `integration`
# module). The worker copies the new history to $HISTFILE. The hook keeps
# the exit status for the rest of PROMPT_COMMAND and the prompt, prints
# nothing and never forks.
#
# history -a counts what it wrote as being in $HISTFILE already: bash keeps
# one count of the entries in "the history file", whichever file it writes.
# A profile's own `history -a; history -n`, which runs next, reads $HISTFILE
# from that count on. Should it run before the worker's copy lands, it finds
# the file shorter than counted: history -n lowers the count, takes the
# copied commands for new at the next prompt and, with histappend off,
# counts this session's entries below zero, so the next command reaches
# neither history file. That is a race on every bash from 4.2 to 5.2
# (their history code is the same here), and bash 5.2 nearly always runs
# history -n first. With the wait, the user's history file ends up as a
# plain bash with that profile leaves it (checked on bash 4.2 to 5.2). So when the history list may have grown ($HISTCMD
# changed; before bash 5.1 it stays 1 in PROMPT_COMMAND, so at every
# prompt), the hook numbers its report and waits for the worker to answer
# that number on the FIFO $__neno_copied, half a second at most per line
# read, and skips answers to earlier reports. The FIFO is opened
# read-write, which never blocks, and only for the wait, so no program run
# from the shell inherits it.
#
# At the first prompt, after bash loaded $HISTFILE, the hook reads back the
# Session's own history if it has any (the Session was Recovered), so its
# commands come last, after any other Session's. `history -a` appends as
# many entries as commands were entered since the last one, and none were
# before the first prompt, so the lines read back are never appended again
# (checked on bash 4.2 to 5.2).
__neno_prompt() {
    builtin local __neno_status=$? __neno_copied_ack __neno_try
    if [[ -n ${__neno_restore-} ]]; then
        builtin unset __neno_restore
        if [[ -s $__neno_history ]]; then
            builtin history -r "$__neno_history" 2>/dev/null
        fi
    fi
    builtin history -a "$__neno_history" 2>/dev/null
    if [[ -p $__neno_reports ]]; then
        if [[ -n ${HISTFILE-} && -p $__neno_copied &&
            (-z ${__neno_histcmd_counts-} || -z ${HISTCMD-} ||
            $HISTCMD != "${__neno_histcmd-}") ]]; then
            __neno_histcmd=${HISTCMD-}
            __neno_reported=$((${__neno_reported:-0} + 1))
            {
                builtin printf 'shell=bash\0pid=%s\0status=%s\0cwd=%s\0histfile=%s\0ack=%s\0\0' \
                    "$$" "$__neno_status" "${PWD-}" "${HISTFILE-}" "$__neno_reported" >>"$__neno_reports"
                for __neno_try in 1 2 3 4; do
                    builtin read -r -t 0.5 __neno_copied_ack || builtin break
                    [[ $__neno_copied_ack == "$__neno_reported" ]] && builtin break
                done
            } <>"$__neno_copied" 2>/dev/null
        else
            builtin printf 'shell=bash\0pid=%s\0status=%s\0cwd=%s\0histfile=%s\0\0' \
                "$$" "$__neno_status" "${PWD-}" "${HISTFILE-}" 2>/dev/null >>"$__neno_reports"
        fi
    fi
    builtin return "$__neno_status"
}

# The `neno` command. It runs the Session's own Release of neno-server, so
# PATH needs no change; NENO_SESSION_DIR tells it where its Session is.
# The login files may define their own `neno`.
neno() {
    NENO_SESSION_DIR=$__neno_session_dir "$__neno_server" neno "$@"
}

# Back to bash's normal mode. Starting in POSIX mode also turned on
# inherit_errexit (bash 4.4 and later), which leaving POSIX mode keeps.
builtin set +o posix
builtin shopt -u inherit_errexit 2>/dev/null

# Defaults that differ in POSIX mode. bash sets them before reading any
# file, so the login files below may still change them.
HISTFILE=$HOME/.bash_history
if [[ $MAILCHECK == 600 ]]; then
    MAILCHECK=60
fi

# The login files, as bash(1) INVOCATION describes them for a login shell:
# /etc/profile, then the first of these three that can be read. They are
# read at the top level, never inside a function, where their `declare`s
# would make local variables.
if [[ -r /etc/profile ]]; then
    builtin source /etc/profile
fi
# A Local Host Session keeps its Client's PATH, which the system profile
# may have replaced (Debian's assigns PATH outright); the
# user's own files below add to it as they would in a desktop terminal.
if [[ -n $__neno_has_path ]]; then
    PATH=$__neno_path
fi
builtin unset __neno_path __neno_has_path
for __neno_file in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
    if [[ -r $__neno_file ]]; then
        builtin source "$__neno_file"
        break
    fi
done
builtin unset __neno_file

# PROMPT_COMMAND runs the hook through a variable that only this shell has,
# so a shell that inherits an exported PROMPT_COMMAND finds nothing to run
# instead of a missing function. The hook goes first: before anything that
# changes $? or (like Starship's preexec timer) watches for the next
# command. An array PROMPT_COMMAND (bash 5.1+) stays an array; bash gives
# each of its elements the command's $? and PIPESTATUS.
__neno_hook=__neno_prompt
__neno_restore=1
if ((BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1))); then
    __neno_histcmd_counts=1
fi
if [[ -n ${__neno_histcmd_counts-} && ${PROMPT_COMMAND@a} == *a* ]]; then
    PROMPT_COMMAND=('${__neno_hook-}' "${PROMPT_COMMAND[@]}")
elif [[ -n ${PROMPT_COMMAND-} ]]; then
    PROMPT_COMMAND='${__neno_hook-}'$'\n'$PROMPT_COMMAND
else
    PROMPT_COMMAND='${__neno_hook-}'
fi
