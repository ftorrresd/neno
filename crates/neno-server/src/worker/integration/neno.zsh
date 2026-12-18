# neno's zsh integration, written for neno (ADR 0007).
#
# The Session's worker writes this file as .zshenv into a private directory
# of the Session, after a header that sets the __neno_* variables below,
# and starts the shell as `-zsh` with ZDOTDIR naming that directory. zsh
# reads /etc/zshenv and then this file. It hands ZDOTDIR back, reads the
# user's own .zshenv and installs neno's hooks; zsh itself then reads every
# later start-up file (.zprofile, .zshrc, .zlogin and the system ones) as
# it always does. It prints nothing.

# zsh looks for each start-up file in $ZDOTDIR, or $HOME without it, when
# it comes to that file. The Session's environment never sets ZDOTDIR, so
# the user's files are in $HOME unless their .zshenv picks another place.
builtin unset ZDOTDIR

# The hook that runs before each prompt. It hands the commands entered
# since the last prompt over for the Session's own history and the user's
# history file, then reports the prompt to the worker through the
# Session's FIFO, $__neno_reports, as one record of NUL-ended key=value
# fields and an empty field (see the worker's `integration` module). Every
# precmd hook sees the command's $?, wherever it is in precmd_functions.
#
# Who writes which history file depends on the user's options:
#
# - zsh writes $HISTFILE at each command (share_history,
#   inc_append_history, inc_append_history_time): the hooks below note
#   where $HISTFILE was before and after zsh wrote this shell's command,
#   and the worker copies those bytes to the Session's history.
# - Otherwise zsh writes $HISTFILE only on exit, or never (no HISTFILE, or
#   SAVEHIST 0). zsh's own writer appends the new commands to the FIFO
#   $__neno_entries (`fc -AI` writes what the user's options let through,
#   in zsh's format, and marks it written so zsh doesn't write it again on
#   exit); the worker adds them to the Session's history and, when zsh
#   would save them on exit, to $HISTFILE.
#
# It prints nothing and never forks.
__neno_precmd() {
    builtin local -i __neno_status=$?
    # The user's history settings, before emulate gives zsh's defaults.
    builtin local __neno_histfile=${HISTFILE-} __neno_extended=${options[extendedhistory]-}
    builtin local -i __neno_savehist=${SAVEHIST:-0} __neno_histsize=${HISTSIZE:-0}
    builtin local __neno_writer=exit
    if [[ ${options[sharehistory]-} == on || ${options[incappendhistory]-} == on ]]; then
        __neno_writer=command
    elif [[ ${options[incappendhistorytime]-} == on ]]; then
        __neno_writer=finished
    fi
    builtin emulate -L zsh
    builtin setopt no_warn_create_global
    if [[ $__neno_extended == on ]]; then
        builtin setopt extended_history
    fi

    if [[ -z $__neno_started ]]; then
        __neno_started=1
        # Recovery: a fresh shell in an old Session gets the Session's
        # history back, after the history zsh read from $HISTFILE.
        if [[ -s $__neno_history ]]; then
            builtin fc -R "$__neno_history" 2>/dev/null
        fi
    fi

    builtin local __neno_from= __neno_to= __neno_last= __neno_source= __neno_inode= __neno_userfile=
    if [[ -z $__neno_histfile ]] || ((__neno_savehist <= 0)); then
        __neno_writer=none
    fi
    if [[ $__neno_writer == exit || $__neno_writer == none ]]; then
        if [[ -p $__neno_entries ]]; then
            if [[ $__neno_writer == none ]]; then
                # zsh's writer writes nothing with SAVEHIST 0; the
                # Session's history still keeps the commands.
                builtin local SAVEHIST=$((__neno_histsize > 0 ? __neno_histsize : 1))
            else
                # Relative to $PWD, as zsh takes it; the worker knows $PWD.
                __neno_userfile=$__neno_histfile
            fi
            builtin fc -AI "$__neno_entries" 2>/dev/null
        fi
    elif [[ $__neno_writer == command ]]; then
        # zsh wrote the command between the zshaddhistory hook and preexec.
        if ((${#__neno_hist_added} && ${#__neno_hist_run})) &&
            [[ $__neno_hist_added[1] == ($__neno_hist_run[1]|none) ]]; then
            __neno_source=$__neno_hist_added[3] __neno_inode=$__neno_hist_run[1]
            __neno_from=$__neno_hist_added[2] __neno_to=$__neno_hist_run[2]
        fi
    else
        # zsh wrote it after the command finished, just before this hook:
        # the last entry since preexec is this shell's.
        __neno_histat "$__neno_histfile"
        if ((${#__neno_hist_run} && ${#__neno_hist_stat})) &&
            [[ $__neno_hist_run[1] == ($__neno_hist_stat[1]|none) ]]; then
            __neno_source=$__neno_hist_run[3] __neno_inode=$__neno_hist_stat[1]
            __neno_from=$__neno_hist_run[2] __neno_to=$__neno_hist_stat[2] __neno_last=1
        fi
    fi
    __neno_hist_added=() __neno_hist_run=()

    if [[ -p $__neno_reports ]]; then
        builtin printf 'shell=zsh\0pid=%s\0status=%s\0cwd=%s\0histfile=%s\0histsource=%s\0histinode=%s\0histfrom=%s\0histto=%s\0histlast=%s\0\0' \
            "$$" "$__neno_status" "$PWD" "$__neno_userfile" "$__neno_source" "$__neno_inode" \
            "$__neno_from" "$__neno_to" "$__neno_last" 2>/dev/null >>"$__neno_reports"
    fi
}

# Where the history file $1 is now, in __neno_hist_stat: its inode (`none`
# if it doesn't exist) and size, and its absolute name. Empty without $1.
__neno_histat() {
    builtin emulate -L zsh
    builtin local -a __neno_st
    builtin local __neno_file=$1
    __neno_hist_stat=()
    if [[ -z $__neno_file ]]; then
        return
    elif [[ $__neno_file != /* ]]; then
        # Not ${1:a}, which costs more than all the rest.
        __neno_file=$PWD/$__neno_file
    fi
    if ((!$+builtins[zstat])); then
        # Only zstat: a `stat` builtin would hide the user's stat command.
        builtin zmodload -F zsh/stat b:zstat 2>/dev/null
    fi
    if builtin zstat -A __neno_st -- "$__neno_file" 2>/dev/null; then
        __neno_hist_stat=("$__neno_st[2]" "$__neno_st[8]" "$__neno_file")
    else
        # Not there yet: zsh creates it when it first writes.
        __neno_hist_stat=(none 0 "$__neno_file")
    fi
}

# Just before zsh adds a command line to its history (and, with
# share_history or inc_append_history, writes it to $HISTFILE). It leaves
# the decision to save the line to the user's hooks.
__neno_addhistory() {
    if [[ ${options[sharehistory]-} == on || ${options[incappendhistory]-} == on ]]; then
        __neno_histat "${HISTFILE-}"
        __neno_hist_added=("${__neno_hist_stat[@]}")
    fi
    builtin return 0
}

# Just before a command runs: after zsh wrote it to $HISTFILE with
# share_history or inc_append_history, before it does with
# inc_append_history_time.
__neno_preexec() {
    if [[ ${options[sharehistory]-} == on || ${options[incappendhistory]-} == on ||
        ${options[incappendhistorytime]-} == on ]]; then
        __neno_histat "${HISTFILE-}"
        __neno_hist_run=("${__neno_hist_stat[@]}")
    fi
}

# The `neno` command. It runs the Session's own Release of neno-server, so
# PATH needs no change. The user's files may define their own `neno`.
neno() {
    NENO_SESSION_DIR=$__neno_session_dir "$__neno_server" neno "$@"
}

__neno_started= __neno_hist_stat=() __neno_hist_added=() __neno_hist_run=()

# The user's .zshenv, read as zsh would read it, at the top level. The
# hooks go in afterwards even if it fails; the user's later files may add
# their own around them. precmd and preexec hooks all see the command's
# $?, so neno's need no particular place.
{
    if [[ -r $HOME/.zshenv && ! -d $HOME/.zshenv ]]; then
        builtin source -- "$HOME/.zshenv"
    fi
} always {
    if [[ -o interactive ]]; then
        builtin typeset -ga precmd_functions preexec_functions zshaddhistory_functions
        precmd_functions=(__neno_precmd "${precmd_functions[@]}")
        preexec_functions=(__neno_preexec "${preexec_functions[@]}")
        zshaddhistory_functions=(__neno_addhistory "${zshaddhistory_functions[@]}")
    fi
}
