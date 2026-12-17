# neno's installer. $1: the Release ID, $2: the binary's size in bytes,
# $3: how many seconds to wait for another neno's install, $4: `install`,
# or `replace` to move an installed copy of the Release aside first.
#
# Under the install lock it stages the binary that follows on stdin in a
# private, uniquely named directory, runs it once to report its identity and
# SHA-256, and renames the directory into place when the Client answers
# `activate`. The rename is the only step that makes a Release visible, so
# an upload that stops early or doesn't verify is never activated.
id=$1
size=$2
wait=$3
mode=$4
release=$root/releases/$id
lock=$root/install.lock
stage=
me=

cleanup() {
    [ -z "$stage" ] || rm -rf "$stage"
    [ -z "$me" ] || [ "$(readlink "$lock" 2>/dev/null)" != "$me" ] || rm -f "$lock"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM PIPE

if err=$(mkdir -p "$root/releases" "$root/staging" 2>&1); then :; else write_failed "$root/staging" "$err"; fi
chmod 700 "$root" "$root/releases" "$root/staging" 2>/dev/null

# The lock is a symbolic link whose target names its holder, so creating
# it is atomic everywhere (NFS too) and reading it never sees half a name.
machine=$(cat /etc/machine-id 2>/dev/null)
host=$(uname -n 2>/dev/null)
[ -n "$machine" ] || machine=host-$host
boot=$(cat /proc/sys/kernel/random/boot_id 2>/dev/null)
# Field 22 of /proc/PID/stat: when the process started, in clock ticks
# after boot. Together with the boot ID it tells a live holder from a
# reused PID.
start_of() { sed 's/.*) //' "/proc/$1/stat" 2>/dev/null | cut -d ' ' -f 20; }
holder="neno-install-lock machine=$machine host=$host boot=$boot pid=$$ start=$(start_of $$) time=$(date +%s)"

# The value of key $2 in lock text $1.
field() {
    set -f
    for word in $1; do
        case $word in "$2="*)
            set +f
            printf '%s' "${word#*=}"
            return
            ;;
        esac
    done
    set +f
}

waited=0
told=
tries=0
while :; do
    if err=$(ln -s "$holder" "$lock" 2>&1); then
        me=$holder
        break
    fi
    tries=$((tries + 1))
    if [ ! -L "$lock" ]; then
        # Not because of another lock (or it just went away).
        [ "$tries" -lt 5 ] || write_failed "$lock" "$err"
        continue
    fi
    owner=$(readlink "$lock" 2>/dev/null) || continue
    owner=$(one_line "$owner")
    since=$(field "$owner" time)
    case $since in '' | *[!0-9]*) since=0 ;; esac
    age=$(($(date +%s) - since))
    stale=
    if [ "$(field "$owner" machine)" = "$machine" ]; then
        if [ "$(field "$owner" boot)" != "$boot" ]; then
            stale=1 # left over from before this machine rebooted
        else
            pid=$(field "$owner" pid)
            case $pid in '' | *[!0-9]*) stale=1 ;; *)
                [ "$(start_of "$pid")" = "$(field "$owner" start)" ] || stale=1 ;;
            esac
        fi
    fi
    if [ -n "$stale" ] && [ "$tries" -lt 20 ]; then
        # Its holder is gone. Two installers may both get here; the rename
        # into place keeps that safe, the lock only saves an upload.
        if [ "$(readlink "$lock" 2>/dev/null)" = "$owner" ]; then
            if err=$(rm -f "$lock" 2>&1); then :; else write_failed "$lock" "$err"; fi
        fi
        say "lock-stale age=$age $owner"
        continue
    fi
    if [ -z "$told" ]; then
        say "lock-wait age=$age $owner"
        told=1
    fi
    if [ "$waited" -ge "$wait" ]; then
        if [ "$(field "$owner" machine)" = "$machine" ]; then
            say "error lock-busy"
        else
            say "error lock-elsewhere"
        fi
        say "error-path $(one_line "$lock")"
        say "error-owner age=$age $owner"
        exit 0
    fi
    sleep 1
    waited=$((waited + 1))
done

# Leftovers of installs that died: no one writes here without the lock.
for leftover in "$root"/staging/* "$root"/staging/.[!.]*; do
    if [ -e "$leftover" ] || [ -L "$leftover" ]; then rm -rf "$leftover"; fi
done

if [ -e "$release" ] || [ -L "$release" ]; then
    if [ "$mode" = install ] && [ -x "$release/neno-server" ]; then
        # Another Client installed it meanwhile.
        say "present"
        identity "$release/neno-server"
        exit 0
    fi
    # Damaged, or the Client found it wrong: move it out of the way at once,
    # then delete it. Workers running it keep running; Linux keeps the file
    # alive for them.
    if aside=$(mktemp -d "$root/staging/replaced.XXXXXXXX" 2>&1); then :; else
        write_failed "$root/staging" "$aside"
    fi
    if err=$(mv "$release" "$aside/" 2>&1); then say "replaced"; else write_failed "$release" "$err"; fi
    rm -rf "$aside"
fi

if staged=$(mktemp -d "$root/staging/$id.XXXXXXXX" 2>&1); then stage=$staged; else
    write_failed "$root/staging" "$staged"
fi
say "send"
if err=$(head -c "$size" 2>&1 >"$stage/neno-server"); then :; else
    write_failed "$stage/neno-server" "$err"
fi
received=$(wc -c <"$stage/neno-server" | tr -d ' ')
say "received $received"
[ "$received" = "$size" ] || exit 0

chmod 700 "$stage/neno-server"
identity "$stage/neno-server"
IFS= read -r answer || answer=
case $answer in
    activate)
        if err=$(mv -T "$stage" "$release" 2>&1); then
            stage=
            say "activated"
        elif [ -x "$release/neno-server" ]; then
            say "exists"
        else
            write_failed "$release" "$err"
        fi
        ;;
    *) say "aborted" ;;
esac
