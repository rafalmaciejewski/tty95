class Tty95 < Formula
  desc "Windows 95 style desktop for your terminal"
  homepage "https://github.com/rafalmaciejewski/tty95"
  version "0.1.1"
  license "MIT"

  bottle do
    root_url "https://github.com/rafalmaciejewski/tty95/releases/download/v0.1.1"
    sha256 cellar: :any_skip_relocation, arm64_monterey: "b58bfcb2fcbcdc0f209823c5c4ad074d955306ae7f2e5e5118a97019e834e3f3"
    sha256 cellar: :any_skip_relocation, monterey: "d5526e1135dcf525654b562b93a4620f290abf589a1377a3c8006d7ecd9dd081"
    sha256 cellar: :any_skip_relocation, arm64_linux: "8fa9c90809714217c231149e4e2556f8a4c396a26217a475a09f12c0d2a8d8ea"
    sha256 cellar: :any_skip_relocation, x86_64_linux: "99a911b739a7709a5c94a3075e89c94a08ee6204da64e6681404506200b2c182"
  end

  on_macos do
    on_arm do
      url "https://github.com/rafalmaciejewski/tty95/releases/download/v0.1.1/tty95-aarch64-apple-darwin.tar.gz"
      sha256 "fd6ae8f3a6b6c184f441df58393c61baa473535aa6a34580763d0bd41a5643ee"
    end
    on_intel do
      url "https://github.com/rafalmaciejewski/tty95/releases/download/v0.1.1/tty95-x86_64-apple-darwin.tar.gz"
      sha256 "fdb89214fe4c5aa69dd6f8a30afb307f02d2d84d7093db0ca04538efd2c8ea04"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/rafalmaciejewski/tty95/releases/download/v0.1.1/tty95-aarch64-unknown-linux-musl.tar.gz"
      sha256 "895ef04e158614699adf37fd35499ff8fb329402ad13733973fd6313805f86a3"
    end
    on_intel do
      url "https://github.com/rafalmaciejewski/tty95/releases/download/v0.1.1/tty95-x86_64-unknown-linux-musl.tar.gz"
      sha256 "e87b3a0c74c2ae5abb7a3b9fe74ef5d146966d4c92a14457aa0f0b24bed15e63"
    end
  end

  def install
    bin.install "tty95"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/tty95 --version")
  end
end
