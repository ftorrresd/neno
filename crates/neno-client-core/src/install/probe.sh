# neno's probe: the platform, the install directory, whether programs can
# run from it, and which Releases are installed. $1 is the Release the
# Client wants; when it is installed, it runs once to report itself.
release=$root/releases/$1

say "os $(one_line "$(uname -s 2>/dev/null)")"
say "arch $(one_line "$(uname -m 2>/dev/null)")"

if err=$(mkdir -p "$root/releases" 2>&1); then :; else write_failed "$root/releases" "$err"; fi
# neno's own directories are private, whoever created them.
chmod 700 "$root" "$root/releases" 2>/dev/null
say "free-kib $(free_kib "$root")"

# Can programs run from here? A noexec mount says no.
if probe=$(mktemp "$root/probe.XXXXXXXX" 2>&1); then :; else write_failed "$root/probe" "$probe"; fi
if err=$( { printf '#!/bin/sh\nexit 0\n' >"$probe"; } 2>&1); then :; else
    rm -f "$probe"
    write_failed "$probe" "$err"
fi
chmod 700 "$probe"
if "$probe" </dev/null >/dev/null 2>&1; then say "exec ok"; else exec_refused "$root"; fi
rm -f "$probe"

if [ -e "$release" ] || [ -L "$release" ]; then
    say "release present"
    identity "$release/neno-server"
fi
for dir in "$root"/releases/*; do
    [ -x "$dir/neno-server" ] && say "installed $(one_line "${dir##*/}")"
done
say "end"
