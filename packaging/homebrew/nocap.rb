# The formula for curtismoncoq/homebrew-tools, kept here and copied there as
# Formula/nocap.rb. See docs/releasing.md.
class Nocap < Formula
  desc "Readable, attributable transcripts of YouTube videos from the command-line"
  homepage "https://github.com/curtismoncoq/nocap"
  # Only CI builds this copy, from the checkout: the sha256 is not real. The one
  # users install is in curtismoncoq/homebrew-tools.
  url "https://github.com/curtismoncoq/nocap/archive/refs/tags/v0.1.0.tar.gz"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"
  license "MIT"

  depends_on "rust" => :build
  depends_on "deno"
  depends_on "ffmpeg"
  depends_on "yt-dlp"

  on_macos do
    depends_on "cmake" => :build
    depends_on arch: :arm64
  end

  on_linux do
    depends_on arch: :x86_64
  end

  def install
    system "cargo", "install", *std_cargo_args
    prefix.install "THIRD-PARTY-NOTICES.md"
    pkgshare.install "skills"
  end

  def caveats
    <<~EOS
      To teach a coding agent to use nocap, copy its skill. For Claude Code:
        mkdir -p ~/.claude/skills
        cp -R #{opt_pkgshare}/skills/nocap ~/.claude/skills/
      For Codex and Antigravity:
        mkdir -p ~/.agents/skills
        cp -R #{opt_pkgshare}/skills/nocap ~/.agents/skills/
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/nocap --version")
    assert_match "error[INVALID_INPUT]", shell_output("#{bin}/nocap https://example.com 2>&1", 2)
    # Offline: finds yt-dlp, ffmpeg and deno, and contacts nothing.
    assert_match "yt-dlp", shell_output("#{bin}/nocap doctor --json")
  end
end
