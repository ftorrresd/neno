# The start of every neno install script; the probe or the installer
# follows it. A script reaches the Host as the first bytes of an exec
# channel's stdin and runs as `sh -c 'eval "$(head -c LENGTH)"' NAME ARGS...`,
# so the user's login shell (bash, zsh, fish, csh...) only ever sees that
# one line. It sticks to POSIX sh and to tools every supported distribution
# ships, and speaks to the Client in lines of `word [value]`.
#
# The first line names the script; anything on stdout before it came from
# the user's login scripts.
printf '%s 1\n' "$0"

LC_ALL=C
export LC_ALL
umask 077

say() { printf '%s\n' "$*"; }

# $1 on one line.
one_line() { printf '%s' "$1" | tr '\n' ' '; }

# The deepest part of path $1 that exists.
existing() {
    p=$1
    while [ ! -e "$p" ] && [ "$p" != / ] && [ "$p" != . ]; do
        p=$(dirname "$p")
    done
    printf '%s' "$p"
}

# The mount point of the file system holding $1, its mount options, and the
# KiB available on it.
mount_point() { df -P "$1" 2>/dev/null | awk 'NR == 2 { print $NF }'; }
mount_options() { awk -v m="$1" '$2 == m { o = $4 } END { print o }' /proc/self/mounts 2>/dev/null; }
free_kib() { df -Pk "$1" 2>/dev/null | awk 'NR == 2 { print $4 }'; }

# Reports why creating or writing $1 failed with error text $2, and stops.
write_failed() {
    at=$(existing "$1")
    case $2 in
        *"Read-only file system"*) say "error read-only" ;;
        *"No space left"* | *"quota exceeded"* | *"Quota exceeded"*)
            say "error no-space"
            say "error-free-kib $(free_kib "$at")"
            ;;
        *"Permission denied"* | *"Operation not permitted"*)
            say "error permission"
            say "error-owner $(ls -ld "$at" 2>/dev/null | awk '{ print $1, $3, $4 }')"
            ;;
        *) say "error write" ;;
    esac
    say "error-path $(one_line "$1")"
    say "error-at $(one_line "$at")"
    say "error-detail $(one_line "$2")"
    exit 0
}

# Why a program in directory $1 couldn't run.
exec_refused() {
    mp=$(mount_point "$1")
    case ,$(mount_options "$mp"), in
        *,noexec,*) say "exec noexec $(one_line "$mp")" ;;
        *) say "exec refused $(one_line "$mp")" ;;
    esac
}

# Runs the neno-server at $1 once: its identity and its own SHA-256.
identity() {
    out=$("$1" version --sha256 </dev/null 2>&1)
    status=$?
    printf '%s\n' "$out" | while IFS= read -r line; do say "identity $line"; done
    # 126: found but not runnable.
    [ "$status" -ne 126 ] || exec_refused "$(dirname "$1")"
    say "identity-status $status"
}

# Releases live in $XDG_DATA_HOME/neno, or ~/.local/share/neno.
case ${HOME-} in
    /*) ;;
    *)
        say "error home"
        say "error-detail HOME is $(one_line "${HOME-not set}")"
        exit 0
        ;;
esac
data=${XDG_DATA_HOME-}
case $data in
    /*) ;;
    *) data=${HOME%/}/.local/share ;;
esac
root=${data%/}/neno
case $root in
    *'
'*)
        say "error home"
        say "error-detail the path of the install directory has a line break in it"
        exit 0
        ;;
esac
say "root $root"
