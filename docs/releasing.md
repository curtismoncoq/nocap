# Releasing nocap

A `v*` tag makes a release: `.github/workflows/release.yml` checks that the tag
is the version in `Cargo.toml`, builds for macOS on Apple Silicon and Linux
x86_64, checks a clean install of each archive and of the Homebrew formula, and
only then creates the GitHub Release.

## The first release

**The repository is private.** While it is, only people with access to it can
download a release, run the install script or build the formula.
`brew install curtismoncoq/tools/nocap` and the commands in the README work for
others only once the repository is public.

1. Decide the version. `Cargo.toml` says `0.1.0`. To change it, edit it there,
   run `cargo build` and `scripts/notices.sh`, and use it in the formula's `url`.
2. Merge the release branch into `main`, after the Release workflow has passed
   on its pull request. The install script is downloaded from `main`.
3. Decide whether to make the repository public (Settings, General, Change
   visibility). This publishes the whole history, including the names and email
   addresses in commits, so look first: `git log --all --format='%an <%ae>' | sort -u`.
4. Tag the merged commit and push the tag:

   ```sh
   git switch main && git pull
   git tag v0.1.0
   git push origin v0.1.0
   ```

5. Watch the Release workflow. It publishes nothing if a check fails; fix the
   problem, delete the tag (`git push --delete origin v0.1.0`) and tag again.

## Homebrew

`packaging/homebrew/nocap.rb` has a placeholder `sha256`. Once the release
exists and the repository is public:

1. Take the checksum of GitHub's source tarball:

   ```sh
   curl -fsSL https://github.com/curtismoncoq/nocap/archive/refs/tags/v0.1.0.tar.gz | shasum -a 256
   ```

2. In [curtismoncoq/homebrew-tools](https://github.com/curtismoncoq/homebrew-tools),
   on a branch, add the formula as `Formula/nocap.rb` with that `sha256` and
   without the `PLACEHOLDER` comment, add nocap to the README, and open a pull
   request.
3. When `brew test-bot` has passed and built the bottles, run the tap's
   `brew pr-pull` workflow with the pull request number. It publishes the
   bottles and merges.
4. Check what users get:

   ```sh
   brew install curtismoncoq/tools/nocap
   brew test curtismoncoq/tools/nocap
   scripts/check-install.sh "$(brew --prefix)/bin/nocap"
   nocap doctor --network
   ```

   Run `scripts/check-install.sh` from a checkout of the tag.

## Later releases

Change the version in `Cargo.toml`, merge, then tag as above. The tap's daily
`brew bump` workflow opens the pull request that updates the formula; run
`brew pr-pull` on it as above. Other changes to the formula, such as a new
dependency, must be made both here and in the tap.

After updating a dependency, run `scripts/notices.sh` (it needs
[cargo-about](https://github.com/EmbarkStudios/cargo-about)). If
`transcribe-cpp` or `aws-lc-sys` changed, also check that
`packaging/notices/intro.md` still lists what their sources contain.

## Not covered by CI

Live YouTube and real transcription are opt-in. Before tagging, try the release
build on a few videos and an audio file.
