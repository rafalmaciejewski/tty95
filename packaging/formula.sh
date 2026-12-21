#!/bin/sh
# Makes the Homebrew packages ("bottles") of a release from its archives, puts
# them next to those, and prints the formula that belongs to them.
# Usage: formula.sh VERSION OWNER/REPO FOLDER_WITH_ARCHIVES
#
# Without bottles Homebrew thinks that it has to build something, and asks for
# compilers first. TTY95_BOTTLES sets another place to download them from.
set -eu
version=$1 repo=$2 dist=$3
url=https://github.com/$repo/releases/download/v$version

# System of each archive, and the oldest one that Homebrew may use it for.
systems="aarch64-apple-darwin:arm64_monterey x86_64-apple-darwin:monterey
aarch64-unknown-linux-musl:arm64_linux x86_64-unknown-linux-musl:x86_64_linux"

for s in $systems; do
    [ -s "$dist/tty95-${s%:*}.tar.gz" ] || { echo "missing archive for ${s%:*}" >&2; exit 1; }
done

sum() {
    if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}
download() {
    echo "      url \"$url/tty95-$1.tar.gz\""
    echo "      sha256 \"$(sum "$dist/tty95-$1.tar.gz")\""
}
bottle() {
    echo "$dist/tty95-$version.$1.bottle.tar.gz"
}

# Prints the formula, with the lines in $1 after the licence.
formula() {
    cat <<END
class Tty95 < Formula
  desc "Windows 95 style desktop for your terminal"
  homepage "https://github.com/$repo"
  version "$version"
  license "MIT"
$1
  on_macos do
    on_arm do
$(download aarch64-apple-darwin)
    end
    on_intel do
$(download x86_64-apple-darwin)
    end
  end

  on_linux do
    on_arm do
$(download aarch64-unknown-linux-musl)
    end
    on_intel do
$(download x86_64-unknown-linux-musl)
    end
  end

  def install
    bin.install "tty95"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/tty95 --version")
  end
end
END
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export COPYFILE_DISABLE=1 # no extra files from a Mac
for s in $systems; do
    keg=$work/${s#*:}/tty95/$version
    mkdir -p "$keg/bin" "$keg/.brew"
    tar -xzf "$dist/tty95-${s%:*}.tar.gz" -C "$keg"
    mv "$keg/tty95" "$keg/bin/tty95"
    chmod 755 "$keg/bin/tty95"
    formula "" >"$keg/.brew/tty95.rb"
    tar -czf "$(bottle "${s#*:}")" -C "$work/${s#*:}" tty95
done

formula "
  bottle do
    root_url \"${TTY95_BOTTLES:-$url}\"
$(for s in $systems; do echo "    sha256 cellar: :any_skip_relocation, ${s#*:}: \"$(sum "$(bottle "${s#*:}")")\""; done)
  end
"
