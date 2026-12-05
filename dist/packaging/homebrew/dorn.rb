class Dorn < Formula
  desc "Deterministic, source- and target-aware package manager for C and C++"
  homepage "https://github.com/dorn-project/dorn"
  version "0.1.0"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    on_arm do
      url "https://github.com/dorn-project/dorn/releases/download/v#{version}/dorn-#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256_AARCH64_APPLE_DARWIN"
    end
    on_intel do
      url "https://github.com/dorn-project/dorn/releases/download/v#{version}/dorn-#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256_X86_64_APPLE_DARWIN"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/dorn-project/dorn/releases/download/v#{version}/dorn-#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_SHA256_AARCH64_UNKNOWN_LINUX_GNU"
    end
    on_intel do
      url "https://github.com/dorn-project/dorn/releases/download/v#{version}/dorn-#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_SHA256_X86_64_UNKNOWN_LINUX_GNU"
    end
  end

  def install
    bin.install "dorn"
    bash_completion.install "completions/dorn.bash" => "dorn" if File.exist?("completions/dorn.bash")
    zsh_completion.install "completions/dorn.zsh" => "_dorn" if File.exist?("completions/dorn.zsh")
    fish_completion.install "completions/dorn.fish" if File.exist?("completions/dorn.fish")
  end

  test do
    assert_match "dorn #{version}", shell_output("#{bin}/dorn --version")
  end
end
