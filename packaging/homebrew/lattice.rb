class Lattice < Formula
  desc "Deterministic polyglot knowledge graphs, impact analysis, and MCP context engine"
  homepage "https://github.com/Milestones-Media-Group-LLC/lattice"
  version "0.1.0"
  license "Apache-2.0"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/Milestones-Media-Group-LLC/lattice/releases/download/v#{version}/lattice-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_AARCH64_APPLE_DARWIN_SHA256"
    else
      url "https://github.com/Milestones-Media-Group-LLC/lattice/releases/download/v#{version}/lattice-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_X86_64_APPLE_DARWIN_SHA256"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/Milestones-Media-Group-LLC/lattice/releases/download/v#{version}/lattice-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_AARCH64_UNKNOWN_LINUX_GNU_SHA256"
    else
      url "https://github.com/Milestones-Media-Group-LLC/lattice/releases/download/v#{version}/lattice-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_X86_64_UNKNOWN_LINUX_GNU_SHA256"
    end
  end

  def install
    bin.install "lattice"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/lattice --version")
  end
end
