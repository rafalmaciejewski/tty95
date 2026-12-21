class Tty95 < Formula
  desc "Windows 95 style desktop for your terminal"
  homepage "https://github.com/rafalmaciejewski/tty95"
  version "0.1.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/rafalmaciejewski/tty95/releases/download/v0.1.0/tty95-aarch64-apple-darwin.tar.gz"
      sha256 "0f712d8d41419729ac887ab2d82a3ddeba5d18b22127086c28614a9cbb8b18a5"
    end
    on_intel do
      url "https://github.com/rafalmaciejewski/tty95/releases/download/v0.1.0/tty95-x86_64-apple-darwin.tar.gz"
      sha256 "70aa755c0f2c52231a95b93c9d80cb1728092710eba3ff281b65843d3924e620"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/rafalmaciejewski/tty95/releases/download/v0.1.0/tty95-aarch64-unknown-linux-musl.tar.gz"
      sha256 "b2e52d43bad641ea1880bc1c8d51997c6152283364633d8b50605644411a07b5"
    end
    on_intel do
      url "https://github.com/rafalmaciejewski/tty95/releases/download/v0.1.0/tty95-x86_64-unknown-linux-musl.tar.gz"
      sha256 "ff6bb8e8ff4d970b7a56813ed7511ffec02534bb82399ce66b0d308ffe4e56cd"
    end
  end

  def install
    bin.install "tty95"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/tty95 --version")
  end
end
