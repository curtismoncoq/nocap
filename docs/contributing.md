# Contributing

## Setup

You need [Rust](https://rustup.rs), and on a Mac also CMake. To run nocap by
hand, install the [programs it runs](reference.md#programs-nocap-runs).

```sh
cargo run -- <link or file>      # run from the checkout
cargo install --path . --locked  # optional: put it on your PATH
```

## Checks

Run these before opening a pull request. CI runs the same commands on macOS and
Linux.

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Layout

| Module | Role |
| --- | --- |
| `src/main.rs`, `cli.rs`, `config.rs`, `setup.rs` | Arguments, settings and guided setup |
| `src/youtube.rs`, `src/youtube/` | Metadata and captions through `yt-dlp`, which track to read, and what the cache can answer |
| `src/access.rs`, `failure.rs` | Cookies, retries and what a failed `yt-dlp` run means |
| `src/cleanup.rs`, `section.rs`, `transcript.rs` | Caption cleanup, ranges and page limits, paragraphs |
| `src/models.rs`, `recommend.rs`, `choose.rs` | Model catalog, ranking and automatic choice |
| `src/hub.rs`, `pull.rs`, `remove.rs` | Model weights in the shared Hugging Face cache |
| `src/audio.rs`, `local.rs`, `src/inference/` | `ffmpeg` and transcribe.cpp (Apple Silicon only) |
| `src/cache.rs`, `transcriptions.rs`, `slot.rs` | Transcript cache, shared runs and the job limit |
| `src/output.rs`, `json.rs`, `progress.rs`, `doctor.rs` | Markdown, JSON and diagnostics |

## Tests

Tests in `tests/` run the real `nocap` program in an isolated folder, with
stand-ins for `yt-dlp`, `ffmpeg`, the Hugging Face Hub and the speech engine
(`tests/support/`). No test touches the internet or downloads a model.

`tests/docs.rs` runs the commands in the README, the reference and the agent
skill, and checks their options against `--help`.

## Pull requests

- Keep each pull request to one change, and describe what a user would notice.
- Add or update tests for behaviour changes.
- Update the README or these docs when usage changes.

[Releasing](releasing.md) covers new versions.
