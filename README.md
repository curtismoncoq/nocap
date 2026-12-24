<div align="center">

# nocap—read a YouTube video instead of watching it

<p><a href="https://github.com/curtismoncoq/nocap/blob/main/docs/images/nocap.svg"><img title="nocap logo" src="https://github.com/curtismoncoq/nocap/raw/main/docs/images/nocap.svg" width="320" height="320" alt="A baseball cap, crossed out"></a></p>

[![Release](https://img.shields.io/github/v/release/curtismoncoq/nocap?color=e05d44)](https://github.com/curtismoncoq/nocap/releases)
[![CI](https://github.com/curtismoncoq/nocap/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/curtismoncoq/nocap/actions/workflows/ci.yml)<br>
[![License](https://img.shields.io/badge/license-MIT-4c1)](https://github.com/curtismoncoq/nocap/blob/main/LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Linux-3776ab)](#installation)

**[Installation](#installation)** &nbsp;&nbsp;&bull;&nbsp;&nbsp;
**[Getting Started](#getting-started)** &nbsp;&nbsp;&bull;&nbsp;&nbsp;
**[Features](#features)** &nbsp;&nbsp;&bull;&nbsp;&nbsp;
**[Reference](https://github.com/curtismoncoq/nocap/blob/main/docs/reference.md)** &nbsp;&nbsp;&bull;&nbsp;&nbsp;
**[Contributing](https://github.com/curtismoncoq/nocap/blob/main/docs/contributing.md)**

</div>

## Introduction

nocap prints the transcript of a YouTube video, or of an audio or video file on
your computer, as Markdown. It's made for coding agents and works just as well
by hand.

It reads YouTube's captions when there are some, and cleans up the doubled lines
of automatic ones. When there are none, it transcribes the audio on your own
Mac. There is no account, no hosted service and no telemetry.

## Installation

```sh
brew install curtismoncoq/tools/nocap
```

Homebrew also installs the programs nocap runs: `yt-dlp`, `deno` and `ffmpeg`.

Or, without Homebrew:

```sh
curl -fsSL https://raw.githubusercontent.com/curtismoncoq/nocap/main/scripts/install.sh | sh
```

This checks the download's SHA-256 checksum and puts `nocap` in `~/.local/bin`,
without `sudo`. For another folder, end the line with `| sh -s -- DIRECTORY`.
Install the [other programs](https://github.com/curtismoncoq/nocap/blob/main/docs/reference.md#programs-nocap-runs) yourself.

| Platform | Captions | Local transcription |
| --- | --- | --- |
| macOS 13.3 or later on Apple Silicon | yes | yes |
| Linux x86_64 | yes | no |

Then check the setup:

```sh
nocap doctor
```

## Getting started

Give it a link, in quotes:

```sh
nocap "https://youtu.be/dQw4w9WgXcQ"
```

Or a file (Apple Silicon only):

```sh
nocap recording.m4a
```

- The transcript goes to standard output, progress and errors to standard error.
- **Speech models are downloaded automatically.** The first time a transcription
  is needed, nocap downloads one, from about 0.5 GB to 2.4 GB. With `--quiet` or
  `--json` it does so without saying anything. You can
  [turn that off](https://github.com/curtismoncoq/nocap/blob/main/docs/reference.md#turning-downloads-off),
  or pass `--captions-only`.
- `nocap setup` saves your usual languages and whether you prefer speed or
  accuracy. It's optional.

## Features

### Read only the part you need

Look at a long video first, then read one chapter or a time range:

```sh
nocap --info "https://youtu.be/dQw4w9WgXcQ"
nocap --chapters "https://youtu.be/dQw4w9WgXcQ"
nocap --chapter 2 "https://youtu.be/dQw4w9WgXcQ"
nocap --start 10:00 --end 15:00 "https://youtu.be/dQw4w9WgXcQ"
nocap --from-url-time "https://youtu.be/dQw4w9WgXcQ?t=90"
```

### Made for agents

`--max-chars` cuts the output between captions and says where to continue.
`--json` prints one document, and failures come with a code, a hint and their
own exit status.

```sh
nocap --max-chars 8000 "https://youtu.be/dQw4w9WgXcQ"
nocap --timestamps "https://youtu.be/dQw4w9WgXcQ"
nocap --json "https://youtu.be/dQw4w9WgXcQ"
```

The [agent skill](https://github.com/curtismoncoq/nocap/blob/main/skills/nocap/SKILL.md)
teaches a coding agent to use it. With Node.js installed, this asks which agents
you use and installs it for them:

```sh
npx skills add curtismoncoq/nocap -g
```

Or copy its folder yourself to where your agent looks for skills:

| Agent | Skills folder |
| --- | --- |
| Claude Code | `~/.claude/skills` |
| Codex, Antigravity | `~/.agents/skills` |

Homebrew installs the skill along with nocap. For Codex, for example:

```sh
mkdir -p ~/.agents/skills
cp -R "$(brew --prefix)/share/nocap/skills/nocap" ~/.agents/skills/
```

Without Homebrew, copy [`skills/nocap`](https://github.com/curtismoncoq/nocap/tree/main/skills/nocap)
from this repository.

### The original language, not a translation

nocap reads captions in the language the video was spoken in, human ones before
automatic ones, and asks rather than guesses if it can't tell which that is. You
can pick another language, or a dubbed audio track:

```sh
nocap --lang fr "https://youtu.be/dQw4w9WgXcQ"
nocap --audio-lang de "https://youtu.be/dQw4w9WgXcQ"
```

### Transcription on your Mac

Without captions, nocap picks a speech model for the language, downloads it once
and transcribes locally with Metal. Models are kept in the Hugging Face cache,
so other apps can share them.

```sh
nocap --transcribe "https://youtu.be/dQw4w9WgXcQ"
nocap models recommend --languages en,fr
```

### Asks YouTube once

Transcripts are cached, so reading another part of a video needs no network.
Agents asking for the same video at the same time share one run. `--refresh`
fetches again.

## Configuration

`~/.config/nocap/config.toml` is optional:

```toml
languages = ["en", "fr"]   # the languages you usually listen to
preference = "balanced"    # "fast" (default), "balanced" or "accurate"

[models]
auto_download = false      # never download a speech model unasked
```

The [reference](https://github.com/curtismoncoq/nocap/blob/main/docs/reference.md)
has every option and setting, and what to do when something fails.

## Status

nocap is a personal project and still experimental. It depends on `yt-dlp`, which
breaks when YouTube changes: if videos stop working, update `yt-dlp` first.
Transcripts are only as good as the captions or the speech model, so check
anything important against the video.

## Contributing

See [docs/contributing.md](https://github.com/curtismoncoq/nocap/blob/main/docs/contributing.md)
for setup, the project layout and how tests work.

## License

nocap is released under the [MIT License](https://github.com/curtismoncoq/nocap/blob/main/LICENSE).
The licenses of what its binaries contain are in the
[third-party notices](https://github.com/curtismoncoq/nocap/blob/main/THIRD-PARTY-NOTICES.md).
Speech models keep their own licenses, shown by `nocap models list`.
