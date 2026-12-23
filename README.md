# nocap

`nocap` prints the transcript of a YouTube video, or of an audio or video file
on your computer. It is made for coding agents and works just as well by hand.

It reads YouTube's captions when there are some. When there are none, it
transcribes the audio on your own computer. There is no account, no hosted
service and no telemetry.

| Platform | Captions | Local transcription |
| --- | --- | --- |
| macOS on Apple Silicon | yes | yes |
| Linux x86_64 | yes | no |

## Install

With Homebrew, which also installs the programs nocap runs:

```sh
brew install curtismoncoq/tools/nocap
```

It builds from source unless the tap has a bottle for your system.

Or with the install script, which downloads the release binary for your
computer, checks its SHA-256 checksum and puts it in `~/.local/bin`, without
`sudo`:

```sh
curl -fsSL https://raw.githubusercontent.com/curtismoncoq/nocap/main/scripts/install.sh | sh
```

To install somewhere else, end the line with `| sh -s -- DIRECTORY`. You can
also download an archive from the
[releases page](https://github.com/curtismoncoq/nocap/releases) yourself. The
macOS binary needs macOS 13.3 or later and is not notarized: if you downloaded
it with a browser, run `xattr -d com.apple.quarantine nocap` once. The Linux
binary is statically linked and runs on any x86_64 distribution.

Or from a checkout of this repository, with Rust installed (on a Mac you also
need CMake):

```sh
cargo install --path . --locked
```

nocap runs these programs. Homebrew installs them with nocap; otherwise install
them yourself:

| Program | Needed for |
| --- | --- |
| `yt-dlp` | every YouTube video |
| `deno` | full YouTube support in `yt-dlp` |
| `ffmpeg`, `ffprobe` | transcription |

```sh
brew install yt-dlp deno ffmpeg
```

nocap never checks for updates and sends no telemetry. Update it the way you
installed it, and `yt-dlp` on its own whenever YouTube changes.

Then check the setup:

```sh
nocap doctor
```

## Quick start

```sh
nocap "https://youtu.be/dQw4w9WgXcQ"
```

The transcript is Markdown on standard output, headed by the title, channel,
duration and source. Progress and errors go to standard error. Put links in
quotes.

**Models are downloaded automatically.** The first time a transcription is
needed, nocap downloads a speech model, from about 0.5 GB to 2.4 GB. With
`--quiet` or `--json` it does so without saying anything. See
[turning downloads off](docs/reference.md#turning-downloads-off).

## Common tasks

Look at a long video before reading it, then read a part:

```sh
nocap --info "https://youtu.be/dQw4w9WgXcQ"
nocap --chapters "https://youtu.be/dQw4w9WgXcQ"
nocap --chapter 2 "https://youtu.be/dQw4w9WgXcQ"
nocap --start 10:00 --end 15:00 "https://youtu.be/dQw4w9WgXcQ"
nocap --from-url-time "https://youtu.be/dQw4w9WgXcQ?t=90"
```

Keep the output small, with paragraph times or as JSON:

```sh
nocap --max-chars 8000 "https://youtu.be/dQw4w9WgXcQ"
nocap --timestamps "https://youtu.be/dQw4w9WgXcQ"
nocap --json "https://youtu.be/dQw4w9WgXcQ"
```

Choose a language, or decide where the text comes from:

```sh
nocap --lang fr "https://youtu.be/dQw4w9WgXcQ"
nocap --captions-only "https://youtu.be/dQw4w9WgXcQ"
nocap --transcribe "https://youtu.be/dQw4w9WgXcQ"
```

Transcribe a file (Apple Silicon only):

```sh
nocap recording.m4a
```

Optionally, save your usual languages and whether you prefer speed or accuracy:

```sh
nocap setup
```

## More

- [Reference](docs/reference.md): options, configuration, models, caches,
  privacy, exit codes and what to do when something fails.
- [Agent skill](skills/nocap/SKILL.md): teaches a coding agent to use nocap. To
  install it for Claude Code, copy the folder into your skills directory:

  ```sh
  mkdir -p ~/.claude/skills
  cp -R skills/nocap ~/.claude/skills/
  ```

  Other agents that read `SKILL.md` folders take the same folder in their own
  skills directory.

## Licence

nocap is [MIT licensed](LICENSE). The licences of what its binaries contain are
in the [third-party notices](THIRD-PARTY-NOTICES.md).

Speech models are not part of nocap. Each has its own licence, shown by
`nocap models list`.
