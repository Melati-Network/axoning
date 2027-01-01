class Axoning < Formula
  desc "Zero-dependency repo-to-AXON migration, audit, and parity verification tool"
  homepage "https://github.com/Melati-Network/axoning"
  url "https://github.com/Melati-Network/axoning/archive/refs/tags/v1.0.0.tar.gz"
  version "1.0.0"
  license "MIT"

  depends_on "rust" => :build

  def install
    system "cargo", "install", *std_cargo_args
  end

  test do
    assert_match "axoning 1.0.0", shell_output("#{bin}/axoning version")
  end
end
