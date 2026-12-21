#!/bin/sh
# Installs tty95 on macOS or Linux, or updates it to the newest version:
#
#   curl -fsSL https://raw.githubusercontent.com/rafalmaciejewski/tty95/main/install.sh | sh
#
# It downloads a ready-made program, checks it and puts it in ~/.local/bin.
# Set TTY95_DIR to use another folder, or TTY95_URL to download from elsewhere.
set -eu

fail() {
    echo "tty95 was not installed: $1" >&2
    exit 1
}

has() {
    command -v "$1" >/dev/null 2>&1
}

download() {
    if has curl; then
        curl -fsSL "$url/$1" -o "$tmp/$1"
    elif has wget; then
        wget -q "$url/$1" -O "$tmp/$1"
    else
        fail "it needs curl or wget to download files."
    fi || fail "could not download $url/$1"
}

# Prints the file that the user's shell reads when a terminal opens.
profile() {
    case "${SHELL:-}" in
        */zsh) echo "${ZDOTDIR:-$HOME}/.zshrc" ;;
        */fish) echo "${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/tty95.fish" ;;
        */bash)
            if [ "$os" = unknown-linux-musl ]; then
                echo "$HOME/.bashrc"
                return
            fi
            # Bash reads only the first of these on a Mac, so do not add a new
            # one that would hide another.
            for f in .bash_profile .bash_login; do
                if [ -e "$HOME/$f" ]; then
                    echo "$HOME/$f"
                    return
                fi
            done
            echo "$HOME/.profile"
            ;;
        *) echo "$HOME/.profile" ;;
    esac
}

# Everything is in a function, so a download that stops halfway runs nothing.
main() {
    url=${TTY95_URL:-https://github.com/rafalmaciejewski/tty95/releases/latest/download}
    dir=${TTY95_DIR:-$HOME/.local/bin}

    case "$(uname -s)" in
        Darwin) os=apple-darwin ;;
        Linux) os=unknown-linux-musl ;;
        *) fail "it runs on macOS and Linux, not on $(uname -s)." ;;
    esac
    case "$(uname -m)" in
        arm64 | aarch64) cpu=aarch64 ;;
        x86_64 | amd64) cpu=x86_64 ;;
        *) fail "there is no version for $(uname -m) processors." ;;
    esac
    # An Intel shell on a Mac with Apple silicon says it is on Intel.
    if [ "$os" = apple-darwin ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then
        cpu=aarch64
    fi
    archive=tty95-$cpu-$os.tar.gz

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    echo "Downloading tty95..."
    download "$archive"
    download SHA256SUMS
    want=$(grep " $archive\$" "$tmp/SHA256SUMS" | cut -d' ' -f1)
    if has sha256sum; then
        got=$(sha256sum "$tmp/$archive" | cut -d' ' -f1)
    elif has shasum; then
        got=$(shasum -a 256 "$tmp/$archive" | cut -d' ' -f1)
    else
        fail "it needs sha256sum or shasum to check the download."
    fi
    if [ -z "$want" ] || [ "$want" != "$got" ]; then
        fail "the download is damaged. Please try again."
    fi
    tar -xzf "$tmp/$archive" -C "$tmp" tty95 || fail "could not unpack the download."

    # The new program is tried first and then moved into place, so an older
    # one keeps working if anything goes wrong.
    mkdir -p "$dir" && cp "$tmp/tty95" "$dir/.tty95.new" && chmod 755 "$dir/.tty95.new" || fail "could not write to $dir."
    if ! version=$("$dir/.tty95.new" --version); then
        rm -f "$dir/.tty95.new"
        fail "the program does not run on this computer."
    fi
    mv -f "$dir/.tty95.new" "$dir/tty95"
    echo "Installed $version in $dir."

    case ":$PATH:" in
        *":$dir:"*)
            first=$(command -v tty95 || true)
            if [ "$first" != "$dir/tty95" ]; then
                echo "Note: another tty95 comes first on your PATH: $first"
            fi
            echo "Type tty95 to start it."
            return
            ;;
    esac

    file=$(profile)
    case "$file" in
        *.fish) line="fish_add_path \"$dir\"" ;;
        *) line="export PATH=\"$dir:\$PATH\"" ;;
    esac
    if grep -qsF "$line" "$file" || { mkdir -p "$(dirname "$file")" && printf '\n# Added by tty95\n%s\n' "$line" >>"$file"; } 2>/dev/null; then
        echo "Added $dir to your PATH in $file."
        echo "Open a new terminal window and type tty95 to start it."
    else
        echo "To start it by typing tty95, add this line to your shell's settings:"
        echo "  $line"
    fi
}

main
