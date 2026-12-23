//! Metadata and captions through yt-dlp.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::process::{Command, Stdio};
use std::thread;

use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::access::{Credentials, Session};
use crate::failure::{self, extraction_failed};
use crate::input::Video;
use crate::transcript::{Segment, Source, Transcript};
use crate::{Error, ErrorCode};

/// Keeps the user's yt-dlp configuration, plugins, cache and cookies out.
const ISOLATION: &[&str] = &[
    "--ignore-config",
    "--no-plugin-dirs",
    "--no-cache-dir",
    "--no-cookies",
    "--no-cookies-from-browser",
    "--no-playlist",
    // Retrying is done here, so yt-dlp's own retries would multiply it.
    "--retries",
    "0",
    "--fragment-retries",
    "0",
    "--extractor-retries",
    "0",
    "--file-access-retries",
    "0",
    // Makes a failed caption download report an error.
    "--abort-on-error",
    // The only way yt-dlp shows a server's Retry-After, on stdout.
    "--print-traffic",
];

#[derive(Deserialize)]
struct Metadata {
    title: Option<String>,
    channel: Option<String>,
    uploader: Option<String>,
    upload_date: Option<String>,
    duration: Option<f64>,
    language: Option<String>,
    live_status: Option<String>,
    subtitles: Option<BTreeMap<String, IgnoredAny>>,
    automatic_captions: Option<BTreeMap<String, IgnoredAny>>,
}

pub fn retrieve(video: &Video, credentials: &Credentials) -> Result<Transcript, Error> {
    let session = Session::open(credentials)?;
    fetch(video, &session).map_err(|error| {
        if error.code == ErrorCode::NoCaptions && session.captions_withheld.get() {
            extraction_failed("YouTube withheld captions that need a PO token")
        } else {
            error
        }
    })
}

fn fetch(video: &Video, session: &Session) -> Result<Transcript, Error> {
    let url = video.canonical_url();
    let workdir = tempfile::tempdir().map_err(io_error)?;

    let mut json = json_document(&yt_dlp(
        session,
        // --write-subs writes nothing here, but without it yt-dlp keeps quiet
        // about captions it had to leave out.
        ["--dump-single-json", "--write-subs", "--", &url],
    )?)?;
    let metadata = Metadata::deserialize(&json)
        .map_err(|_| extraction_failed("yt-dlp returned unreadable metadata"))?;
    // With it, yt-dlp answers a failed download by extracting all over again.
    if let Some(fields) = json.as_object_mut() {
        fields.remove("webpage_url");
    }
    if matches!(
        metadata.live_status.as_deref(),
        Some("is_live" | "is_upcoming")
    ) {
        return Err(Error::new(
            ErrorCode::InvalidInput,
            "ongoing and upcoming streams are not supported",
            "Try again after the stream has ended.",
        ));
    }

    let language = human_track(&metadata)?;
    let info = workdir.path().join("info.json");
    fs::write(&info, json.to_string()).map_err(io_error)?;
    yt_dlp(
        session,
        [
            OsStr::new("--load-info-json"),
            info.as_os_str(),
            OsStr::new("--skip-download"),
            OsStr::new("--write-subs"),
            OsStr::new("--sub-langs"),
            OsStr::new(&language),
            OsStr::new("--sub-format"),
            OsStr::new("json3"),
            OsStr::new("--paths"),
            workdir.path().as_os_str(),
            OsStr::new("--output"),
            OsStr::new("captions.%(ext)s"),
        ],
    )?;
    let captions = fs::read(workdir.path().join(format!("captions.{language}.json3")))
        .map_err(|_| extraction_failed("yt-dlp did not write the caption track"))?;
    let segments = parse_json3(&captions)?;
    if segments.is_empty() {
        return Err(no_captions());
    }

    Ok(Transcript {
        video_id: video.id.clone(),
        url,
        title: metadata.title,
        channel: metadata.channel.or(metadata.uploader),
        published: metadata.upload_date.as_deref().and_then(iso_date),
        duration: metadata.duration,
        linked_time: video.linked_time,
        language: Some(language),
        source: Source::ManualCaptions,
        segments,
    })
}

/// The human caption track in the video's original language.
fn human_track(metadata: &Metadata) -> Result<String, Error> {
    let tracks: Vec<&str> = metadata
        .subtitles
        .iter()
        .flat_map(BTreeMap::keys)
        .map(String::as_str)
        // Codes end up in a yt-dlp pattern and a file name.
        .filter(|code| {
            *code != "live_chat"
                && !code.starts_with('-')
                && code
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .collect();

    // yt-dlp labels the original automatic track `<code>-orig`.
    let original = metadata.language.as_deref().or_else(|| {
        metadata
            .automatic_captions
            .iter()
            .flat_map(BTreeMap::keys)
            .find_map(|code| code.strip_suffix("-orig"))
    });

    let Some(original) = original else {
        return match tracks[..] {
            [] => Err(no_captions()),
            [only] => Ok(only.to_owned()),
            _ => Err(Error::new(
                ErrorCode::LanguageUnavailable,
                format!(
                    "cannot tell which caption track is the original language: {}",
                    tracks.join(", ")
                ),
                "Choosing a caption language is not supported yet.",
            )),
        };
    };

    let primary = |code: &str| {
        code.split(['-', '_'])
            .next()
            .unwrap_or(code)
            .to_ascii_lowercase()
    };
    tracks
        .iter()
        .find(|code| code.eq_ignore_ascii_case(original))
        .or_else(|| {
            tracks
                .iter()
                .find(|code| primary(code) == primary(original))
        })
        .map(|code| (*code).to_owned())
        .ok_or_else(no_captions)
}

/// Run yt-dlp with isolated settings, without a shell, and return its stdout.
fn yt_dlp<I, S>(session: &Session, args: I) -> Result<Vec<u8>, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<S> = args.into_iter().collect();
    for attempt in 0.. {
        let output = Command::new("yt-dlp")
            .args(ISOLATION)
            .args(&session.args)
            .args(&args)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => Error::new(
                    ErrorCode::MissingDependency,
                    "yt-dlp is not installed or not on PATH",
                    "Install yt-dlp, for example with `brew install yt-dlp`.",
                ),
                _ => io_error(error),
            })?;
        if output.status.success() {
            if String::from_utf8_lossy(&output.stderr)
                .contains("missing subtitles languages because a PO token")
            {
                session.captions_withheld.set(true);
            }
            return Ok(output.stdout);
        }
        let failure = failure::diagnose(
            &output.stdout,
            &output.stderr,
            session.authenticated,
            attempt,
        );
        match failure.retry_after {
            Some(delay) => thread::sleep(delay),
            None => return Err(failure.error),
        }
    }
    unreachable!("the last attempt returns")
}

/// The JSON document among the traffic lines `--print-traffic` adds to stdout.
fn json_document(stdout: &[u8]) -> Result<serde_json::Value, Error> {
    let mut start = 0;
    for line in stdout.split_inclusive(|byte| *byte == b'\n') {
        if line.starts_with(b"{") {
            break;
        }
        start += line.len();
    }
    serde_json::Deserializer::from_slice(&stdout[start..])
        .into_iter()
        .next()
        .and_then(Result::ok)
        .ok_or_else(|| extraction_failed("yt-dlp returned unreadable metadata"))
}

/// YouTube's `json3` caption format.
fn parse_json3(bytes: &[u8]) -> Result<Vec<Segment>, Error> {
    #[derive(Deserialize)]
    struct Captions {
        events: Vec<Event>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Event {
        #[serde(default)]
        t_start_ms: u64,
        #[serde(default)]
        d_duration_ms: u64,
        #[serde(default)]
        segs: Vec<Piece>,
    }
    #[derive(Deserialize)]
    struct Piece {
        #[serde(default)]
        utf8: String,
    }

    let captions: Captions = serde_json::from_slice(bytes)
        .map_err(|_| extraction_failed("the caption track is unreadable"))?;
    Ok(captions
        .events
        .into_iter()
        .filter_map(|event| {
            let text: String = event.segs.into_iter().map(|piece| piece.utf8).collect();
            let start = event.t_start_ms as f64 / 1000.0;
            (!text.trim().is_empty()).then(|| Segment {
                start,
                end: start + event.d_duration_ms as f64 / 1000.0,
                text,
            })
        })
        .collect())
}

/// `YYYYMMDD` to `YYYY-MM-DD`.
fn iso_date(date: &str) -> Option<String> {
    (date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..]))
}

fn no_captions() -> Error {
    Error::new(
        ErrorCode::NoCaptions,
        "this video has no usable human captions in its original language",
        "Automatic captions and local transcription are not supported yet.",
    )
}

fn io_error(error: io::Error) -> Error {
    Error::new(
        ErrorCode::IoError,
        error.to_string(),
        "Check free disk space and permissions.",
    )
}
