# nocap reference

`nocap --help` and `nocap <command> --help` list every option and command.

## Installing without Homebrew

Homebrew installs nocap and everything it runs. Other ways to get `nocap`:

- The install script in the [README](../README.md#installation).
- An archive from the [releases page](https://github.com/curtismoncoq/nocap/releases).
  The macOS binary is not notarized: if you downloaded it with a browser, run
  `xattr -d com.apple.quarantine nocap` once. The Linux binary is statically
  linked and runs on any x86_64 distribution.
- A checkout of the repository, with Rust installed (on a Mac you also need
  CMake): `cargo install --path . --locked`.

### Programs nocap runs

| Program | Needed for |
| --- | --- |
| `yt-dlp` | every YouTube video |
| `deno` | full YouTube support in `yt-dlp` |
| `ffmpeg`, `ffprobe` | transcription |

nocap never checks for updates. Update it the way you installed it, and
`yt-dlp` on its own whenever YouTube changes.

## Input

One video or file per run. YouTube input is a watch, mobile, `youtu.be`,
Shorts, embed or finished live stream link, or the 11-character video ID. Put
`--` before an ID that starts with `-`. Playlist parameters are ignored;
streams that are live or still to come are refused.

A path that exists is read as a local file, even if it looks like an ID.

## Options

| Option | What it does |
| --- | --- |
| `--info` | Title, duration, chapters, caption tracks and audio tracks. Downloads no media or model. YouTube only. |
| `--chapters` | List the chapters. |
| `--chapter N` | Print one chapter, numbered from 1. |
| `--start T`, `--end T` | A part of the recording. Times are seconds, `MM:SS` or `HH:MM:SS`. |
| `--from-url-time` | Start at the time in the link. Without it the whole video is printed. |
| `--max-chars N` | At most N characters of transcript text, with where to continue. A visible character such as an emoji is never split, even if it counts as more than N. |
| `--lang CODE` | Read captions in this language, or say what is spoken. nocap never translates. |
| `--audio-lang CODE` | Use this audio track. |
| `--captions-only` | Never download audio or transcribe. |
| `--transcribe` | Use a transcription even if there are captions, whatever the length. A cached one counts; add `--refresh` to redo it. |
| `--model ID` | Use this model to transcribe. Add `--transcribe` to skip captions. |
| `--json`, `--no-json` | JSON output, or Markdown when the configuration says JSON. |
| `--timestamps`, `--no-timestamps` | Paragraph times in Markdown, on or off. |
| `--raw` | Caption text as YouTube sent it, without cleanup. |
| `--refresh` | Fetch or transcribe again and replace the cached transcript. For a local file it needs `local_files = true`. |
| `--no-cache` | Neither read nor write the transcript cache. |
| `--quiet` | No progress messages. Errors are still printed. |
| `--cookies FILE` | Netscape cookie file, for videos you are allowed to watch. |
| `--cookies-from-browser NAME` | Read cookies from a browser. |
| `--no-cookies` | Ignore cookies set in the configuration. |

`--version` prints the version.

A page cut short by `--max-chars` says where to continue: run again with that
`--start`, and the `--end` it gives, in place of any earlier `--start`,
`--chapter` or `--from-url-time`. Keep the other options. In JSON the start is
`continuation_time`; the end of a chapter is in `chapters`. Where captions
overlap, it can lie before the `--start` you gave, so that no text is lost.

## Commands

| Command | What it does |
| --- | --- |
| `nocap setup` | Ask for your languages and preference, and save them. Needs a terminal. |
| `nocap doctor` | Check tools, configuration and caches. |
| `nocap models list` | Supported models, their sizes and licences, and which are installed. |
| `nocap models recommend` | Suggest a model. Takes `--languages en,fr` and `--preference fast`. |
| `nocap models pull MODEL` | Download a model. |
| `nocap models remove MODEL` | Delete a model's weights. |
| `nocap cache list` | Cached transcripts and their size. |
| `nocap cache clear` | Delete cached transcripts. |

`doctor`, `models list`, `models recommend` and `cache list` take `--json`.

## Where the text comes from

For a YouTube video, nocap takes the first of:

1. Human captions in the video's original language.
2. Automatic captions in that language.
3. Its own transcription of the original audio.

`--lang` asks for captions in another language. A machine translation is used
only if you name its exact code, as listed by `--info --json`.

**Dubbed audio usually needs transcription.** YouTube generally offers captions
for the original speech only, so `--audio-lang` with a dub normally downloads
the audio and transcribes it. Subtitles in the dub's language translate the
original speech; they are not what the dub says, so nocap does not use them for
it.

If nocap cannot tell which language is original, it asks you to choose with
`--lang` instead of guessing.

### Local files

nocap reads any file `ffmpeg` can decode. Captions do not apply.

A language tag in the file picks the model, **except English**. Many tools
write "English" when nobody said anything about the language, so that tag is
not believed. Pass `--lang en` if you know the speech is English.

### Length limit

Automatic transcription stops at 120 minutes of selected audio, and needs a
known duration. Select a shorter part with `--start` and `--end`, or pass
`--transcribe`.

## Speech models

nocap offers Cohere Transcribe 2 and 2 Nano, Parakeet Unified English, Parakeet
TDT v2 and v3, and Whisper Large v3 and v3 Turbo. It picks one from your
languages and preference (`fast`, `balanced` or `accurate`).

```sh
nocap models list
nocap models recommend --languages en,fr --preference fast
nocap models pull cohere-2-nano
nocap models remove cohere-2-nano
```

Speeds and error rates shown by `recommend` are **estimates, not measurements
of your computer**. They come from the [Handy](https://handy.computer) model
catalog built into nocap; its speeds were measured on an AMD Ryzen 7 PRO 4750U
(Vulkan).

### Turning downloads off

Downloads are on by default. To turn them off, add this to the configuration
file:

```toml
[models]
auto_download = false
```

Then automatic choice uses a model you already have if one fits. Otherwise, or if
the model you name with `--model`, a route or the fallback is not installed,
nocap fails with `MODEL_UNAVAILABLE`, naming the `nocap models pull MODEL`
command to run. To rule out any transcription for one run, use
`--captions-only`.

### Removing weights affects other apps

Weights are kept only in the Hugging Face Hub cache (`HF_HUB_CACHE`, else
`HF_HOME/hub`, else `huggingface/hub` in `XDG_CACHE_HOME` or `~/.cache`), which
other apps share.
`nocap models remove MODEL` really deletes them, so another app that used the same
model has to download it again.

## Caches and privacy

YouTube transcripts are kept in `~/.cache/nocap/transcripts` (under
`XDG_CACHE_HOME` if set). **They never expire**, whether they came from captions
or were transcribed here. If a video's captions have changed, pass `--refresh`.
That includes captions added after nocap transcribed the video: it keeps
answering with its transcription. `--no-cache` neither reads nor writes the
cache. `nocap cache clear` deletes all cached transcripts, those of local files
too, and keeps the models.

A cached transcript also answers later requests for part of it, or in another
output format.

Transcriptions are cached too, and captions still come first: for a YouTube
video, a cached transcription answers only if there are no captions to use, or
with `--transcribe`. It needs no audio or model download. It is kept separately
for each model, audio track and `--lang` value. With `--model`, or a route for
the language, only that model's transcription is reused. When nocap chooses the
model, it reuses the newest one made by any suitable model, even if it would now
prefer another; `--refresh` transcribes again. A cached part answers requests
for the same or a narrower part, never a wider one.

Local files are not cached unless you set `local_files = true` under `[cache]`.
Without it every run transcribes again, and `--refresh` on a file is
`INVALID_INPUT`. With it, nocap checks that a file has not changed before reusing
its transcript.

### Cookies

Give cookies only for videos you are allowed to watch. A run with cookies never
reads or writes the transcript cache, so a private transcript cannot show up in
a later run without them. That also means each such run fetches again.

Your cookie file is not modified: `yt-dlp` gets a temporary copy. Cookies and
signed links are never printed.

## Configuration

Optional. The file is `~/.config/nocap/config.toml` (under `XDG_CONFIG_HOME` if
set). Options on the command line win over it. Every setting is shown here with
its default, or an example where there is none:

```toml
languages = []                  # usual spoken languages, such as ["en", "fr"]
preference = "fast"             # fast, balanced or accurate

[models]
auto_download = true
# fallback = "whisper-turbo"    # when nothing else decides
# routes = { fr = "cohere-2" }  # model for a language

[transcription]
max_duration_minutes = 120      # limit for automatic transcription
jobs = 1                        # transcriptions at once

[output]
format = "markdown"             # or "json"
timestamps = false

[cache]
local_files = false

# [auth]                        # one of:
# cookies = "~/cookies.txt"
# cookies_from_browser = "firefox"
```

Only one transcription runs at a time, so several agents do not overload the
computer; others wait their turn, and `jobs` allows more. Reading captions never
waits for it. Identical requests made at the same time share one run; for local
files that needs `local_files = true`.

## JSON and errors

`--json` prints one document with `"version": 1` and a `kind`. Transcripts have
the video's metadata, `source` (`manual_captions`, `automatic_captions` or
`local_transcription`), `chapters`, `segments` with `start`, `end` and `text`
in seconds, `truncated` and `continuation_time`. Unknown values are `null`.

A failure prints one JSON object on standard error:

```json
{"error":{"code":"NO_CAPTIONS","message":"...","hint":"...","retryable":false}}
```

Without `--json` it is `error[CODE]: message`, then `hint: ...`.

nocap already retries temporary network failures twice. `retryable` is true
only where the same request can work later.

| Exit | Code | What to do |
| --- | --- | --- |
| 0 | success | |
| 2 | `INVALID_INPUT` | Fix the link, path or options. |
| 2 | `INVALID_CONFIG` | Fix the line of the configuration file that the message names. |
| 3 | `NO_CAPTIONS` | Leave out `--captions-only` to transcribe. |
| 3 | `LANGUAGE_UNAVAILABLE` | Choose a track listed by `--info`, with `--lang` or `--audio-lang`. |
| 3 | `VIDEO_UNAVAILABLE` | The video is removed or blocked here. |
| 3 | `AUTH_REQUIRED` | Sign-in needed: pass cookies if you are allowed to watch it. |
| 4 | `NETWORK_ERROR` | Check the connection and try again. |
| 4 | `RATE_LIMITED` | Wait before trying again; the hint may say how long. |
| 4 | `EXTRACTION_FAILED` | Check that the video plays in a browser, then update `yt-dlp`. |
| 5 | `MISSING_DEPENDENCY` | Install the program named; `nocap doctor` lists them. |
| 5 | `UNSUPPORTED_PLATFORM` | Transcription needs a Mac with Apple Silicon. |
| 5 | `MODEL_UNAVAILABLE` | Run the `nocap models pull MODEL` command in the hint. |
| 6 | `DURATION_LIMIT` | Select a shorter part, or pass `--transcribe`. |
| 6 | `TRANSCRIPTION_FAILED` | Try another model, or free some memory. |
| 6 | `MODEL_INTEGRITY_FAILED` | Download again; if it keeps failing, update nocap. |
| 7 | `CACHE_ERROR` | Check the permissions and disk space of the cache named. |
| 7 | `IO_ERROR` | Check disk space and permissions. |

## Doctor

```sh
nocap doctor
nocap doctor --json
nocap doctor --network
```

`doctor` reports the programs nocap runs, whether transcription and Metal are
available, the settings in effect, the Hugging Face Hub cache, installed models
and the transcript cache. It changes nothing and stays offline. `--network`
also checks that YouTube and the Hugging Face Hub can be reached. Paths under
your home directory are shown as `~`; cookie file paths are never shown.

Each check is `ok`, `info` (normal, worth knowing), `warn` or `fail`. It exits 0
unless something failed, and otherwise with the status of the first failure:

| Failure | Code | Exit |
| --- | --- | --- |
| Configuration is invalid | `INVALID_CONFIG` | 2 |
| Configured cookie file cannot be read | `INVALID_INPUT` | 2 |
| `yt-dlp` missing or not running; on Apple Silicon also `ffmpeg` or `ffprobe` | `MISSING_DEPENDENCY` | 5 |
| Apple Silicon: the Hugging Face Hub cache cannot be read | `CACHE_ERROR` | 7 |
| With `--network`: a service cannot be reached | `NETWORK_ERROR` | 4 |

A missing `deno`, an unusable transcript cache and damaged weights are only
warnings. On Linux, having no transcription is normal.

So that it stays quick, `doctor` does not read the model files. Weights it has
not checked yet are `verification pending`; they are checked when first used,
or by `nocap models list`, which can take a while.

## When something fails

- Start with `nocap doctor`.
- YouTube stopped working: update `yt-dlp` (`brew upgrade yt-dlp`), then check
  that `deno` is installed.
- A transcript looks out of date or wrong: add `--refresh`.
- `EXTRACTION_FAILED`, "YouTube refused the audio download": YouTube sometimes
  refuses an audio link it has just given out. nocap fetches a new one at most
  twice before failing; try again in a few minutes, and if it keeps failing,
  update `yt-dlp`.
- A model download was interrupted: run the same command again; it resumes.
- Captions are poor: add `--transcribe` (Apple Silicon).
