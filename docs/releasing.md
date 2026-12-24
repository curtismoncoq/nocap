# Releasing nocap

A `v*` tag makes a release: `.github/workflows/release.yml` checks that the tag
is the version in `Cargo.toml`, builds for macOS on Apple Silicon and Linux
x86_64, checks a clean install of each archive and of the Homebrew formula, and
only then creates the GitHub Release.

1. Change the version in `Cargo.toml`, run `cargo build`, and merge once the
   Release workflow has passed on the pull request.
2. Try the release build on a few videos and an audio file: CI covers neither
   live YouTube nor real transcription.
3. Tag the merged commit and push the tag:

   ```sh
   git switch main && git pull
   git tag v0.2.0
   git push origin v0.2.0
   ```

4. Watch the Release workflow. It publishes nothing if a check fails; fix the
   problem, delete the tag (`git push --delete origin v0.2.0`) and tag again.

## Homebrew

The formula users install is in
[curtismoncoq/homebrew-tools](https://github.com/curtismoncoq/homebrew-tools).
Its daily `brew bump` workflow opens the pull request for a new version. When
`brew test-bot` has passed there, run the tap's `brew pr-pull` workflow with the
pull request number: it publishes the bottles and merges. Then check what users
get, from a checkout of the tag:

```sh
brew install curtismoncoq/tools/nocap
brew test curtismoncoq/tools/nocap
scripts/check-install.sh "$(brew --prefix)/bin/nocap"
nocap doctor --network
```

`packaging/homebrew/nocap.rb` is the copy CI builds. Other changes to the
formula, such as a new dependency, must be made both there and in the tap.

## Dependencies

After updating a dependency, run `scripts/notices.sh` (it needs
[cargo-about](https://github.com/EmbarkStudios/cargo-about)). If
`transcribe-cpp` or `aws-lc-sys` changed, also check that
`packaging/notices/intro.md` still lists what their sources contain.
