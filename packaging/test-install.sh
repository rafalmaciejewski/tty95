#!/bin/sh
# Tests install.sh with a program built here, in a home folder made for the
# test. Usage: test-install.sh PROGRAM
set -eu
program=$1
script=$(cd "$(dirname "$0")/.." && pwd)/install.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
site=$work/site
url=file://$site
mkdir -p "$site"

pack() {
    cp "$program" "$work/tty95"
    for t in aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl; do
        tar -czf "$site/tty95-$t.tar.gz" -C "$work" tty95
    done
    (cd "$site" && if command -v sha256sum >/dev/null; then sha256sum ./*.tar.gz; else shasum -a 256 ./*.tar.gz; fi | sed 's|\./||' >SHA256SUMS)
}

# Runs install.sh for a new user of the shell $1.
run() {
    shell=$1
    shift
    env -i HOME="$home" SHELL="/bin/$shell" PATH="$path" TTY95_URL="$url" "$@" "${SH:-sh}" <"$script"
}

fresh() {
    home="$work/home $1"
    path=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin
    rm -rf "$home"
    mkdir -p "$home"
}

check() {
    if ! eval "$2"; then
        echo "FAILED: $1" >&2
        exit 1
    fi
    echo "ok: $1"
}

pack
for shell in zsh bash fish sh; do
    fresh "$shell"
    out=$(run "$shell")
    check "$shell: installs" '"$home/.local/bin/tty95" --version >/dev/null'
    check "$shell: says what to do next" 'echo "$out" | grep -q "Open a new terminal"'
    run "$shell" >/dev/null
    check "$shell: adds one line to one settings file, even when run twice" '[ "$(find "$home" -type f ! -name tty95 -exec grep -F ".local/bin" {} + | wc -l)" -eq 1 ]'
done

fresh path
path="$home/.local/bin:$path"
out=$(run zsh)
check "leaves settings alone when the folder is on the PATH" '[ ! -e "$home/.zshrc" ] && echo "$out" | grep -q "^Type tty95"'

fresh dir
run zsh TTY95_DIR="$home/my programs" >/dev/null
check "installs in another folder" '[ -x "$home/my programs/tty95" ] && [ ! -e "$home/.local" ]'

fresh damaged
run zsh >/dev/null
for f in "$site"/*.tar.gz; do echo x >>"$f"; done
echo old >"$home/.local/bin/tty95"
check "refuses a damaged download" '! run zsh >/dev/null 2>&1'
check "keeps the old program then" '[ "$(cat "$home/.local/bin/tty95")" = old ]'

pack
printf 'not a program' >"$work/broken"
program_ok=$program program=$work/broken
pack
check "refuses a program that does not run" '! run zsh >/dev/null 2>&1 && [ "$(cat "$home/.local/bin/tty95")" = old ] && [ ! -e "$home/.local/bin/.tty95.new" ]'
program=$program_ok

rm "$site"/*
check "explains a failed download" 'run zsh 2>&1 | grep -q "could not download"'
echo "All install tests passed."
