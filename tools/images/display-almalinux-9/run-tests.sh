#!/bin/sh
# The display tests, inside the display image (`cargo xtask ci display`):
#   run-tests.sh EXECUTABLE...
# Each executable is one of neno-platform's display tests (named after the
# test, with Cargo's hash), or `neno:PATH`, neno's own display test, which
# also needs a container Host (xtask runs it on the machine's network with
# NENO_CONTAINER_TESTS, NENO_SERVER_BIN and podman-remote's CONTAINER_HOST
# set). The x11_* tests and wayland_smoke start their own Xvfb (and
# Weston); `display` and neno's run once under Xvfb (X11) and once under
# headless Weston (Wayland), `clipboard` under Xvfb. A test that says it
# was skipped fails here: every tool it needs is in the image.
set -u
NENO_DISPLAY_TESTS=1
XKB_LOG_LEVEL=critical
HOME=$(mktemp -d)
XDG_RUNTIME_DIR=$(mktemp -d)
chmod 700 "$XDG_RUNTIME_DIR"
export NENO_DISPLAY_TESTS XKB_LOG_LEVEL HOME XDG_RUNTIME_DIR
unset DISPLAY WAYLAND_DISPLAY
failed=""

# Wait up to 20 s for a file (a display's socket).
wait_for() {
    i=0
    while [ ! -e "$1" ]; do
        i=$((i + 1))
        [ "$i" -le 200 ] || return 1
        sleep 0.1
    done
}

# run NAME COMMAND...: runs a test, fails it when it skipped.
run() {
    name=$1
    shift
    echo "=== $name"
    out=$("$@" 2>&1)
    status=$?
    printf '%s\n' "$out"
    if [ "$status" -ne 0 ]; then
        failed="$failed $name"
    elif printf '%s\n' "$out" | grep -q ': skipped'; then
        echo "$name skipped: the image lacks something it needs"
        failed="$failed $name"
    fi
}

under_xvfb() {
    test=$1
    exe=$2
    Xvfb :7 -nolisten tcp -nolisten local -noreset -screen 0 1280x800x24 >/dev/null 2>&1 &
    xvfb=$!
    if wait_for /tmp/.X11-unix/X7; then
        run "$test on Xvfb" env DISPLAY=:7 "$exe"
    else
        echo "Xvfb didn't start"
        failed="$failed $test-on-Xvfb"
    fi
    kill "$xvfb"
    wait "$xvfb" 2>/dev/null
}

under_headless_weston() {
    test=$1
    exe=$2
    weston --backend=headless-backend.so --use-pixman --socket=neno-display \
        --idle-time=0 >"$XDG_RUNTIME_DIR/weston.log" 2>&1 &
    weston=$!
    if wait_for "$XDG_RUNTIME_DIR/neno-display"; then
        run "$test on headless Weston" env WAYLAND_DISPLAY=neno-display "$exe"
    else
        cat "$XDG_RUNTIME_DIR/weston.log"
        failed="$failed $test-on-Weston"
    fi
    kill "$weston"
    wait "$weston" 2>/dev/null
}

for exe; do
    case $exe in
        neno:*)
            under_xvfb neno-display "${exe#neno:}"
            under_headless_weston neno-display "${exe#neno:}"
            continue
            ;;
    esac
    test=$(basename "$exe" | sed 's/-[0-9a-f]*$//')
    case $test in
        display)
            under_xvfb "$test" "$exe"
            under_headless_weston "$test" "$exe"
            ;;
        clipboard)
            under_xvfb "$test" "$exe"
            ;;
        *)
            run "$test" "$exe"
            ;;
    esac
done

if [ -n "$failed" ]; then
    echo "failed:$failed"
    exit 1
fi
echo "every display test passed"
