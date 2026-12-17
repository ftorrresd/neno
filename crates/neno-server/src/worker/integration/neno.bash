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

# Shells started from this one must not read this file again.
builtin unset ENV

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
for __neno_file in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
    if [[ -r $__neno_file ]]; then
        builtin source "$__neno_file"
        break
    fi
done
builtin unset __neno_file
