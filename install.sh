#!/bin/sh
# Installs neno, the terminal whose shells live on remote Hosts, for this
# user: the Client from a GitHub release goes into ~/.local/bin, with no
# root. Run it again to install a newer neno.
#
#   curl -fsSL https://raw.githubusercontent.com/ftorrresd/neno/master/install.sh | sh
#
# Settings, from the environment:
#   NENO_VERSION       the release to install, such as 0.0.2 (default: the
#                      latest release)
#   NENO_INSTALL_DIR   where to put `neno` (default: ~/.local/bin)
#   NENO_RELEASES_URL  where releases are downloaded from, and NENO_API_URL
#                      where their checksums are read (default: the
#                      repository's GitHub releases and GitHub's API); for
#                      mirrors and tests
#
# The download is checked against the SHA-256 that GitHub records for it,
# and run once (`neno --version`) before it replaces anything. The file's
# name is the published name (PUBLISHED in xtask/src/package.rs);
# xtask/tests/install_sh.rs runs this script against a fake release.
#
# Everything runs from `main` on the last line, so a download cut short
# runs nothing.

set -eu
LC_ALL=C
export LC_ALL

REPO=ftorrresd/neno
ASSET=neno-linux-x86_64
MIN_GLIBC=2.34

say() {
    printf 'neno install: %s\n' "$*" >&2
}

fail() {
    say "$*"
    exit 1
}

need() {
    for tool in "$@"; do
        command -v "$tool" >/dev/null 2>&1 || fail "needs $tool, which is not installed"
    done
}

# The Client is built for x86_64 Linux and links glibc 2.34 or newer.
check_platform() {
    os=$(uname -s)
    arch=$(uname -m)
    [ "$os" = Linux ] || fail "neno runs on Linux; this is $os"
    case $arch in
        x86_64 | amd64) ;;
        *) fail "neno is built for x86_64 only; this machine is $arch" ;;
    esac
    libc=$(getconf GNU_LIBC_VERSION 2>/dev/null) || libc=
    case $libc in
        "glibc "*) ;;
        *) fail "neno needs glibc $MIN_GLIBC or newer, and this system has no glibc" ;;
    esac
    version=${libc#glibc }
    major=${version%%.*}
    minor=${version#*.}
    minor=${minor%%.*}
    case $major.$minor in
        *[!0-9.]* | .* | *.) fail "can't read the glibc version: $libc" ;;
    esac
    want_major=${MIN_GLIBC%%.*}
    want_minor=${MIN_GLIBC#*.}
    if [ "$major" -lt "$want_major" ] ||
        { [ "$major" -eq "$want_major" ] && [ "$minor" -lt "$want_minor" ]; }; then
        fail "neno needs glibc $MIN_GLIBC or newer (AlmaLinux 9, Ubuntu 22.04, Debian 12 or later); this system has glibc $version"
    fi
}

# GitHub's JSON with one "key":value per line. Spaces are dropped and
# strings holding commas or brackets (the release notes) split, which only
# makes lines that nothing below looks for.
json_lines() {
    tr -d ' \t\r\n' | tr ',{}[]' '\n\n\n\n\n'
}

# The release's tag, from GitHub's JSON for it on stdin.
release_tag() {
    json_lines | sed -n 's/^"tag_name":"\([^"]*\)"$/\1/p' | head -n 1
}

# The SHA-256 GitHub records for the asset named $1, from the release's
# JSON on stdin: the "digest" after the asset's "name" and before the next
# asset, which starts with its own API "url". (An asset's uploader may
# have a "name" of its own, so another "name" doesn't end the asset.)
asset_digest() {
    json_lines | awk -v want="\"name\":\"$1\"" '
        /^"url":".*\/releases\/assets\// { mine = 0 }
        $0 == want { mine = 1 }
        mine && /^"digest":"sha256:/ {
            sub(/^"digest":"sha256:/, "")
            sub(/"$/, "")
            print
            exit
        }'
}

# Whether $1 looks like a release tag: a v and the characters of a version.
release_tag_like() {
    case $1 in
        v[0-9]*) ;;
        *) return 1 ;;
    esac
    case $1 in
        *[!A-Za-z0-9.+-]*) return 1 ;;
    esac
}

# $1 as an absolute path without trailing slashes.
absolute() {
    case $1 in
        /*) path=$1 ;;
        *) path=$(pwd)/$1 ;;
    esac
    while :; do
        case $path in
            ?*/) path=${path%/} ;;
            *) break ;;
        esac
    done
    printf '%s\n' "$path"
}

# Whether the directory $1 is on PATH.
on_path() {
    old_ifs=$IFS
    IFS=:
    for entry in $PATH; do
        IFS=$old_ifs
        [ -n "$entry" ] && [ "$(absolute "$entry")" = "$1" ] && return 0
    done
    IFS=$old_ifs
    return 1
}

main() {
    need uname curl mktemp mkdir chmod mv tr sed awk head
    check_platform

    api=${NENO_API_URL:-https://api.github.com/repos/$REPO}
    releases=${NENO_RELEASES_URL:-https://github.com/$REPO/releases}
    [ -n "${HOME:-}" ] || [ -n "${NENO_INSTALL_DIR:-}" ] ||
        fail "HOME is not set: set NENO_INSTALL_DIR to where neno should go"
    dir=$(absolute "${NENO_INSTALL_DIR:-$HOME/.local/bin}")

    # The release's JSON gives the latest release's tag and the asset's
    # SHA-256. Without it (GitHub's API refuses unauthenticated clients
    # past 60 requests an hour) the download goes ahead unchecked.
    case ${NENO_VERSION:-latest} in
        latest)
            json=$(curl -fsSL "$api/releases/latest" 2>/dev/null) || json=
            tag=$(printf '%s' "$json" | release_tag)
            release_tag_like "$tag" || tag=
            if [ -n "$tag" ]; then
                url=$releases/download/$tag/$ASSET
            else
                url=$releases/latest/download/$ASSET
            fi
            ;;
        *)
            tag=v${NENO_VERSION#v}
            release_tag_like "$tag" ||
                fail "NENO_VERSION must be a release's version, such as 0.0.2; not $NENO_VERSION"
            json=$(curl -fsSL "$api/releases/tags/$tag" 2>/dev/null) || json=
            url=$releases/download/$tag/$ASSET
            ;;
    esac
    digest=$(printf '%s' "$json" | asset_digest "$ASSET")
    case $digest in
        *[!0-9a-f]*) digest= ;;
    esac
    [ "${#digest}" -eq 64 ] || digest=

    # The download goes next to its final name, so the rename that installs
    # it is atomic, and running it finds a noexec filesystem.
    mkdir -p "$dir" || fail "can't create $dir"
    tmp=$(mktemp "$dir/.neno.XXXXXX") || fail "can't write to $dir"
    trap 'rm -f "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    say "downloading neno ${tag:-(the latest release)} from $url"
    if [ -t 2 ]; then
        progress=--progress-bar
    else
        progress=--silent
    fi
    status=0
    http=$(curl -fSL $progress -o "$tmp" -w '%{http_code}' "$url") || status=$?
    # Not found: HTTP 404, or no such file (37) on a file:// mirror.
    case $status:$http in
        0:*) ;;
        22:404 | 37:*)
            fail "${tag:-the latest release} has no $ASSET: releases before 0.0.2 have none, so download neno from $releases"
            ;;
        *) fail "downloading $url failed" ;;
    esac

    if [ -n "$digest" ]; then
        need sha256sum
        actual=$(sha256sum "$tmp")
        actual=${actual%% *}
        [ "$actual" = "$digest" ] ||
            fail "the download's SHA-256 is $actual, but GitHub records $digest for $ASSET; nothing was installed"
    else
        say "GitHub gave no SHA-256 for $ASSET (its API may be limiting requests), so only HTTPS vouches for the download"
    fi

    chmod 755 "$tmp"
    out=$("$tmp" --version </dev/null 2>&1) ||
        fail "the downloaded neno doesn't run in $dir (a noexec filesystem? set NENO_INSTALL_DIR to another directory): $out"
    case $out in
        "neno "*) ;;
        *) fail "the download is not neno: \`--version\` printed $out" ;;
    esac

    replacing=
    [ -e "$dir/neno" ] && replacing=yes
    mv -f "$tmp" "$dir/neno" || fail "can't put neno in $dir"
    say "installed $out as $dir/neno"

    if ! on_path "$dir"; then
        say "$dir is not on your PATH; add it (in ~/.profile: export PATH=\"$dir:\$PATH\") or run $dir/neno"
    fi
    found=$(command -v neno 2>/dev/null) || found=
    if [ -n "$found" ] && ! [ "$found" -ef "$dir/neno" ]; then
        say "another neno comes first on your PATH: $found"
    fi
    if [ -n "$replacing" ]; then
        say "a neno already running keeps its version until you quit it (Ctrl+Shift+Q)"
    fi
}

main "$@"
