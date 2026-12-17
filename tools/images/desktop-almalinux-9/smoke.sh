#!/bin/sh
# The release's smoke runs, inside the desktop image (`cargo xtask smoke`):
#   smoke.sh RELEASE_DIR TRACE_DIR
# - neno-server: version, doctor, and a Session created, listed, exported
#   and terminated, all under `strace -f` (TRACE_DIR/server.strace);
# - neno: a window under Xvfb (X11) and one under headless Weston
#   (Wayland), each traced by glibc's loader (LD_DEBUG=files, into
#   TRACE_DIR/client-x11.<pid> and TRACE_DIR/client-wayland.<pid>). The
#   window is on a Host that doesn't resolve, so it shows the failure and
#   stays open until the run ends it.
# xtask reads the traces; this script only fails when a run can't start.
set -eu
release=$1
traces=$2
smoke_seconds=${NENO_SMOKE_SECONDS:-8}

HOME=$(mktemp -d)
XDG_RUNTIME_DIR=$(mktemp -d)
chmod 700 "$XDG_RUNTIME_DIR"
SHELL=/bin/bash
export HOME XDG_RUNTIME_DIR SHELL

# --- neno-server -------------------------------------------------------
cat >"$HOME/server-run.sh" <<'EOF'
set -eu
server=$1
"$server" version
"$server" doctor || true
"$server" session create --name smoke >"$HOME/created"
"$server" session list
id=$("$server" session list | awk 'NR > 1 && /smoke/ { print $1; exit }')
[ -n "$id" ] || { echo "smoke: the Session wasn't listed" >&2; exit 1; }
"$server" session export "$id" >/dev/null
"$server" session terminate "$id"
EOF
strace -f -qq -e trace=execve,open,openat,clone,clone3,fork,vfork -e signal=none \
    -o "$traces/server.strace" \
    sh "$HOME/server-run.sh" "$release/neno-server" >"$traces/server.log" 2>&1 || {
    cat "$traces/server.log" >&2
    exit 1
}

# --- neno ---------------------------------------------------------------
# Runs neno on DISPLAY/WAYLAND_DISPLAY for smoke_seconds; it must still be
# running then (timeout's 124).
client() {
    name=$1
    status=0
    LD_DEBUG=files LD_DEBUG_OUTPUT="$traces/client-$name" \
        timeout -s TERM "$smoke_seconds" \
        "$release/neno" --connect smoke.invalid >"$traces/client-$name.log" 2>&1 || status=$?
    if [ "$status" -ne 124 ]; then
        echo "smoke: neno on $name exited with status $status before the run ended:" >&2
        cat "$traces/client-$name.log" >&2
        exit 1
    fi
}

# Wait up to 10 s for a file (a display's socket).
wait_for() {
    i=0
    while [ ! -e "$1" ]; do
        i=$((i + 1))
        [ "$i" -le 100 ] || { echo "smoke: $1 never appeared" >&2; exit 1; }
        sleep 0.1
    done
}

Xvfb :7 -nolisten tcp -screen 0 1280x800x24 >"$traces/xvfb.log" 2>&1 &
xvfb=$!
wait_for /tmp/.X11-unix/X7
DISPLAY=:7 WAYLAND_DISPLAY='' client x11
kill "$xvfb"

weston --backend=headless-backend.so --use-pixman --socket=neno-smoke \
    --idle-time=0 >"$traces/weston.log" 2>&1 &
weston=$!
wait_for "$XDG_RUNTIME_DIR/neno-smoke"
DISPLAY='' WAYLAND_DISPLAY=neno-smoke client wayland
kill "$weston"
