#!/bin/sh
# Install packaging/homebrew/nocap.rb from a source tarball of HEAD, through a
# temporary local tap, then test what was installed. For CI: it installs
# nocap and its dependencies with Homebrew and leaves them there.
set -eu
cd "$(dirname "$0")/.."
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
tmp=$(mktemp -d)
tarball=$tmp/nocap-$version.tar.gz
git archive --prefix="nocap-$version/" -o "$tarball" HEAD
if command -v sha256sum >/dev/null; then
    sha=$(sha256sum "$tarball" | cut -d' ' -f1)
else
    sha=$(shasum -a 256 "$tarball" | cut -d' ' -f1)
fi

brew tap-new --no-git nocap/check
# Newer Homebrew loads formulae only from taps it has been told to trust.
brew trust --tap nocap/check
formula=$(brew --repository nocap/check)/Formula/nocap.rb
sed -e "s|^  url \".*\"|  url \"file://$tarball\"|" \
    -e "s|^  sha256 \"[0-9a-f]*\"|  sha256 \"$sha\"|" \
    packaging/homebrew/nocap.rb >"$formula"

brew style "$formula"
brew install --build-from-source nocap/check/nocap
brew test nocap/check/nocap
scripts/check-install.sh "$(brew --prefix nocap/check/nocap)/bin/nocap"
