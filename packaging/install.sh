#!/bin/sh
# Installs a Crustline node on Linux. Made by packaging/build.py, which fills in
# the addresses and the hash below.
#
# This script only downloads the installer, checks it and starts it. The
# installer verifies everything else through signed update metadata.
set -eu

URLS='@URLS@'
SHA256='@SHA256@'

fail() {
    echo "error: $*" >&2
    exit 1
}

download() {
    if command -v curl >/dev/null 2>&1; then
        curl --fail --silent --show-error --location --connect-timeout 10 \
            --speed-limit 1000 --speed-time 15 --output "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget --quiet --timeout=15 --tries=1 --output-document="$2" "$1"
    else
        fail "curl or wget is needed"
    fi
}

# A function, so that nothing runs if the download of this script breaks off.
main() {
    [ "$(uname -s)" = Linux ] || fail "this script is for Linux"
    [ "$(uname -m)" = x86_64 ] || fail "only 64-bit x86 processors are supported so far"
    command -v sha256sum >/dev/null 2>&1 || fail "sha256sum is needed"
    if [ "$(id -u)" = 0 ]; then
        as_root=
    else
        command -v sudo >/dev/null 2>&1 || fail "run this as root"
        as_root=sudo
    fi

    directory=$(mktemp -d)
    trap 'rm -rf "$directory"' EXIT
    trap 'exit 1' HUP INT TERM
    program=$directory/crustline-setup
    for url in $URLS none; do
        [ "$url" != none ] || fail "the installer could not be downloaded"
        echo "Downloading $url"
        if download "$url" "$program"; then
            actual=$(sha256sum "$program" | cut -d ' ' -f 1)
            [ "$actual" != "$SHA256" ] || break
            echo "This file is not the expected one. Trying the next source." >&2
        fi
    done
    chmod 755 "$program"

    # The standard input may be this script and not the terminal.
    if [ ! -t 0 ] && [ -t 1 ] && (: </dev/tty) 2>/dev/null; then
        $as_root "$program" "$@" </dev/tty
    else
        $as_root "$program" "$@"
    fi
}

main "$@"
