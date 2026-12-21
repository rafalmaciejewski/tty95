#!/bin/sh
# Prints the Homebrew formula for a release.
# Usage: formula.sh VERSION OWNER/REPO FOLDER_WITH_ARCHIVES
set -eu
version=$1 repo=$2 dist=$3

for target in aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl; do
    [ -s "$dist/tty95-$target.tar.gz" ] || { echo "missing archive for $target" >&2; exit 1; }
done

sum() {
    file="$dist/tty95-$1.tar.gz"
    if command -v sha256sum >/dev/null; then sha256sum "$file"; else shasum -a 256 "$file"; fi | cut -d' ' -f1
}
download() {
    echo "      url \"https://github.com/$repo/releases/download/v$version/tty95-$1.tar.gz\""
    echo "      sha256 \"$(sum "$1")\""
}

cat <<END
class Tty95 < Formula
  desc "Windows 95 style desktop for your terminal"
  homepage "https://github.com/$repo"
  version "$version"
  license "MIT"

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
