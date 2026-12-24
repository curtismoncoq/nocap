//! Metadata and captions through yt-dlp.

mod info;
mod reuse;
mod select;
mod speech;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use serde::Deserialize;
use serde::de::IgnoredAny;
use url::Url;

use crate::access::{Credentials, Session};
use crate::cache::{self, Reuse};
use crate::cleanup::{self, Cue};
use crate::failure::{self, extraction_failed};
use crate::input::Video;
use crate::transcript::{Segment, Source, Transcript};
use crate::{Error, ErrorCode, models, progress, temp};
pub use info::{Info, Track, TrackKind, inspect};
pub use select::Languages;
use speech::Pending;
pub use speech::{Inference, Options};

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

#[derive(Default, Deserialize)]
struct Metadata {
    title: Option<String>,
    channel: Option<String>,
    uploader: Option<String>,
    upload_date: Option<String>,
    duration: Option<f64>,
    language: Option<String>,
    live_status: Option<String>,
    subtitles: Option<BTreeMap<String, IgnoredAny>>,
    automatic_captions: Option<BTreeMap<String, Vec<Format>>>,
    chapters: Option<Vec<info::RawChapter>>,
}

#[derive(Deserialize)]
struct Format {
    ext: Option<String>,
    url: Option<String>,
}

/// The complete transcript from captions, from the cache where `reuse` allows,
/// or else the selected part transcribed here or cached earlier.
pub fn retrieve(
    video: &Video,
    credentials: &Credentials,
    languages: &Languages,
    reuse: Reuse,
    options: &Options,
) -> Result<Transcript, Error> {
    // Authenticated results can be private: they leave no trace, not even a
    // lock naming the video, and see none.
    let cache = (reuse != Reuse::Bypass && !credentials.is_authenticated())
        .then(|| cache::Video::open(&video.id))
        .flatten();
    let cache = cache.as_ref();
    let refresh = reuse == Reuse::Refresh;
    let extract = || {
        let session = Session::open(credentials)?;
        fetch(video, session, languages, options.inference, cache)
    };
    let run = || {
        // Forced transcription reads no captions, so shares none.
        let reading = cache.filter(|_| options.inference != Inference::Forced);
        let found = match reading {
            Some(cache) => cache.share(
                &[
                    languages.captions.as_deref(),
                    languages.audio.as_deref(),
                    // Missing captions fail only this kind, and waiters share
                    // failures.
                    (options.inference == Inference::Forbidden).then_some("captions only"),
                ],
                refresh,
                || {
                    reuse::cached(cache, video, languages)
                        .map(|t| Found::Captions(Box::new(t), true))
                },
                || {
                    let found = extract()?;
                    let saved = matches!(found, Found::Captions(_, true));
                    Ok((found, saved))
                },
            ),
            None => extract(),
        }?;
        // Outside that lock: what may be transcribed differs between requests
        // that read the same captions.
        match found {
            Found::Captions(transcript, saved) => Ok((*transcript, saved)),
            Found::Speech(pending) => {
                speech::transcribe(video, *pending, languages, options, cache)
            }
        }
    };
    // An alias is the same work as the ID it stands for.
    let model = options.model.and_then(|name| models::resolve(name).ok());
    // A request that may transcribe also takes turns with identical ones as a
    // whole, so that they download and transcribe once.
    match cache.filter(|_| options.inference != Inference::Forbidden) {
        Some(cache) => cache.share(
            &[
                languages.captions.as_deref(),
                languages.audio.as_deref(),
                model.as_ref().map(|model| model.id.as_str()),
                Some(&speech::part(video, options)),
            ],
            refresh,
            || reuse::answer(cache, video, languages, options),
            run,
        ),
        None => run().map(|(transcript, _)| transcript),
    }
}

/// What extraction came to.
enum Found {
    /// Also says whether it is in the cache.
    Captions(Box<Transcript>, bool),
    /// The speech is to be transcribed.
    Speech(Box<Pending>),
}

/// Captions found are saved in `cache`.
fn fetch(
    video: &Video,
    session: Session,
    languages: &Languages,
    inference: Inference,
    cache: Option<&cache::Video>,
) -> Result<Found, Error> {
    let url = video.canonical_url();
    let workdir = temp::Dir::new().map_err(io_error)?;

    let (json, metadata) = fetch_metadata(&session, &url)?;
    let audio_tracks = info::offered_audio(&json)?;
    let audio = select::audio(
        audio_tracks.clone(),
        metadata.language.as_deref(),
        languages.audio.as_deref(),
    )?;
    let mut without_text = Vec::new();
    let mut read = || {
        let plan = select::captions(
            &metadata,
            &audio_tracks,
            audio.as_ref(),
            languages.captions.as_deref(),
            session.captions_withheld.get(),
        )?;
        let info = write_info(workdir.path(), &json)?;
        progress::step("Fetching captions");
        captions(plan, &info, workdir.path(), &session, &mut without_text)
    };
    let captions = match inference {
        Inference::Forced => None,
        _ => match read() {
            Ok(captions) => Some(captions),
            // Captions left out may exist, so they are not absent ones.
            Err(error) if session.captions_withheld.get() => {
                return Err(if error.code == ErrorCode::NoCaptions {
                    captions_withheld()
                } else {
                    error
                });
            }
            Err(error)
                if inference == Inference::Auto
                    && speech::can_stand_in(&error, &metadata, audio.as_ref(), languages) =>
            {
                None
            }
            Err(error) => return Err(error),
        },
    };
    let findings = Findings {
        offer: reuse::Offer::new(&metadata, &audio_tracks, session.captions_withheld.get()),
        without_text,
    };
    // A stream that just ended may not have all its captions yet.
    let complete = metadata.live_status.as_deref() != Some("post_live");
    let Some(captions) = captions else {
        let pending = Pending {
            session,
            workdir,
            json,
            metadata,
            audio,
            findings: complete.then_some(findings),
        };
        return Ok(Found::Speech(Box::new(pending)));
    };

    let kind = captions.track.kind;
    let transcript = Transcript {
        language: Some(captions.language),
        source: captions.source,
        caption_track: Some(captions.track),
        audio_track: audio,
        segments: captions.segments,
        raw_segments: captions.raw_segments,
        ..about(video, metadata)
    };
    let saved = cache.filter(|_| complete).is_some_and(|cache| {
        cache.save_transcript(kind, &captions.key, Some(&transcript)) && findings.save(cache)
    });
    Ok(Found::Captions(Box::new(transcript), saved))
}

/// What extraction learned of a video's captions. Saved only along with the
/// result it led to: a failed refresh leaves the earlier one to answer.
struct Findings {
    offer: reuse::Offer,
    without_text: Vec<(TrackKind, String)>,
}

impl Findings {
    fn save(&self, cache: &cache::Video) -> bool {
        self.without_text
            .iter()
            .all(|(kind, key)| cache.save_transcript(*kind, key, None))
            && self.offer.save(cache)
    }
}

/// A transcript of the video with its metadata and no speech yet.
fn about(video: &Video, metadata: Metadata) -> Transcript {
    Transcript {
        video_id: Some(video.id.clone()),
        url: Some(video.canonical_url()),
        title: metadata.title,
        channel: metadata.channel.or(metadata.uploader),
        published: metadata.upload_date.as_deref().and_then(iso_date),
        duration: metadata.duration,
        linked_time: video.linked_time,
        language: None,
        source: Source::LocalTranscription,
        caption_track: None,
        audio_track: None,
        model: None,
        chapters: info::chapters(metadata.chapters),
        segments: Vec::new(),
        raw_segments: Vec::new(),
    }
}

/// yt-dlp's metadata on disk, so that later runs need not extract again.
fn write_info(dir: &Path, json: &serde_json::Value) -> Result<PathBuf, Error> {
    let info = dir.join("info.json");
    fs::write(&info, json.to_string()).map_err(io_error)?;
    Ok(info)
}

struct Captions {
    track: Track,
    /// yt-dlp's name for the track.
    key: String,
    language: String,
    source: Source,
    segments: Vec<Segment>,
    raw_segments: Vec<Segment>,
}

/// The first planned track with text. Only one that has none is passed over,
/// never a failed download, and is added to `without_text`.
fn captions(
    plan: select::Plan,
    info: &Path,
    dir: &Path,
    session: &Session,
    without_text: &mut Vec<(TrackKind, String)>,
) -> Result<Captions, Error> {
    for candidate in plan.candidates {
        let manual = candidate.track.kind == TrackKind::Manual;
        // A human track that was left out is not an absent one.
        if !manual && session.captions_withheld.get() {
            return Err(captions_withheld());
        }
        let source = if manual {
            Source::ManualCaptions
        } else {
            Source::AutomaticCaptions
        };
        let cues = download(info, dir, &candidate.key, source, session)?;
        let segments = cleanup::normalize(&cues, !manual);
        if !segments.is_empty() {
            return Ok(Captions {
                key: candidate.key,
                track: candidate.track,
                language: candidate.language,
                source,
                segments,
                raw_segments: cues.into_iter().map(|cue| cue.segment).collect(),
            });
        }
        without_text.push((candidate.track.kind, candidate.key));
    }
    Err(plan.exhausted)
}

fn download(
    info: &Path,
    dir: &Path,
    track: &str,
    source: Source,
    session: &Session,
) -> Result<Vec<Cue>, Error> {
    // Separate names, so an empty human file cannot pass for the automatic one.
    let (flag, name) = match source {
        Source::AutomaticCaptions => ("--write-auto-subs", "auto"),
        _ => ("--write-subs", "captions"),
    };
    let template = format!("{name}.%(ext)s");
    let args = [
        OsStr::new("--load-info-json"),
        info.as_os_str(),
        OsStr::new("--skip-download"),
        OsStr::new(flag),
        OsStr::new("--sub-langs"),
        OsStr::new(track),
        OsStr::new("--sub-format"),
        OsStr::new("json3"),
        OsStr::new("--paths"),
        dir.as_os_str(),
        OsStr::new("--output"),
        OsStr::new(&template),
    ];
    yt_dlp(session, args)?;
    let captions = fs::read(dir.join(format!("{name}.{track}.json3")))
        .map_err(|_| extraction_failed("yt-dlp did not write the caption track"))?;
    parse_json3(&captions)
}

/// Whether a tag says which language it is, unlike `und` for undetermined.
fn names_language(code: &str) -> bool {
    !["und", "mul", "mis", "zxx"].contains(&primary(code).as_str())
}

/// yt-dlp's JSON and parsed metadata of a video that is not streaming.
fn fetch_metadata(session: &Session, url: &str) -> Result<(serde_json::Value, Metadata), Error> {
    progress::step("Fetching metadata");
    let mut json = json_document(&yt_dlp(
        session,
        // --write-subs writes nothing here, but without it yt-dlp keeps quiet
        // about captions it had to leave out.
        ["--dump-single-json", "--write-subs", "--", url].map(OsStr::new),
    )?)?;
    let mut metadata = Metadata::deserialize(&json)
        .map_err(|_| extraction_failed("yt-dlp returned unreadable metadata"))?;
    if metadata.language.is_none() {
        metadata.language = info::offered_audio(&json)?
            .into_iter()
            .find(|track| track.kind == TrackKind::Original)
            .and_then(|track| track.language)
            .filter(|code| names_language(code));
    }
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
    Ok((json, metadata))
}

/// Codes end up in a yt-dlp pattern and a file name.
fn is_track_code(code: &str) -> bool {
    code != "live_chat"
        && !code.starts_with('-')
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The automatic caption tracks that can be read, each with whether it is a
/// machine translation. Only `json3` entries can be: HLS copies of human
/// subtitles are listed under `automatic_captions` too. A translation is a
/// track not labelled `-orig` whose links ask for one with `tlang`.
fn readable_automatic(metadata: &Metadata) -> impl Iterator<Item = (&str, bool)> {
    let untranslated = |format: &Format| {
        let url = format.url.as_deref().and_then(|url| Url::parse(url).ok());
        url.is_some_and(|url| url.query_pairs().all(|(key, _)| key != "tlang"))
    };
    metadata
        .automatic_captions
        .iter()
        .flatten()
        .filter_map(move |(code, formats)| {
            let mut json3 = formats
                .iter()
                .filter(|format| format.ext.as_deref() == Some("json3"))
                .peekable();
            (is_track_code(code) && json3.peek().is_some()).then(|| {
                let translated = !code.ends_with("-orig") && !json3.all(untranslated);
                (code.as_str(), translated)
            })
        })
}

/// Automatic tracks holding recognised speech.
fn automatic_tracks(metadata: &Metadata) -> Vec<&str> {
    readable_automatic(metadata)
        .filter(|(_, translated)| !translated)
        .map(|(code, _)| code)
        .collect()
}

/// The language of an automatic track.
fn spoken(code: &str) -> &str {
    code.strip_suffix("-orig").unwrap_or(code)
}

fn primary(code: &str) -> String {
    code.split(['-', '_'])
        .next()
        .unwrap_or(code)
        .to_ascii_lowercase()
}

/// From the metadata, or else the one language speech was recognised in.
fn original_language<'a>(
    metadata: &'a Metadata,
    automatic: &[&'a str],
) -> Result<Option<&'a str>, Error> {
    if let Some(language) = metadata.language.as_deref() {
        return Ok(Some(language));
    }
    let Some(first) = automatic.first().map(|code| spoken(code)) else {
        return Ok(None);
    };
    if automatic
        .iter()
        .any(|code| primary(spoken(code)) != primary(first))
    {
        return Err(ambiguous(automatic));
    }
    Ok(Some(first))
}

/// The closest match to the original language, preferring the labelled track.
fn automatic_track<'a>(automatic: &[&'a str], original: &str) -> Option<&'a str> {
    automatic
        .iter()
        .copied()
        .filter(|code| primary(spoken(code)) == primary(original))
        .max_by_key(|code| {
            (
                spoken(code).eq_ignore_ascii_case(original),
                code.ends_with("-orig"),
            )
        })
}

/// The human caption tracks in the video's original language, best first.
fn human_tracks<'a>(metadata: &'a Metadata, original: Option<&str>) -> Result<Vec<&'a str>, Error> {
    let mut tracks: Vec<&str> = metadata
        .subtitles
        .iter()
        .flat_map(BTreeMap::keys)
        .map(String::as_str)
        .filter(|code| is_track_code(code))
        .collect();

    let Some(original) = original else {
        return if tracks.len() > 1 {
            Err(ambiguous(&tracks))
        } else {
            Ok(tracks)
        };
    };
    tracks.retain(|code| primary(code) == primary(original));
    tracks.sort_by_key(|code| !code.eq_ignore_ascii_case(original));
    Ok(tracks)
}

fn ambiguous(tracks: &[&str]) -> Error {
    Error::new(
        ErrorCode::LanguageUnavailable,
        format!(
            "cannot tell which caption track is the original language: {}",
            tracks.join(", ")
        ),
        "Choose one with `--lang CODE`, or pass --transcribe to transcribe the audio.",
    )
}

/// Run yt-dlp with isolated settings, without a shell, and return its stdout.
fn yt_dlp<const N: usize>(session: &Session, args: [&OsStr; N]) -> Result<Vec<u8>, Error> {
    yt_dlp_after(&mut 0, session, args)
}

/// [`yt_dlp`] when `retries` were made already, which it goes on counting.
fn yt_dlp_after<const N: usize>(
    retries: &mut u32,
    session: &Session,
    args: [&OsStr; N],
) -> Result<Vec<u8>, Error> {
    loop {
        let mut command = Command::new("yt-dlp");
        command.args(ISOLATION).args(&session.args).args(args);
        let output = temp::output(&mut command).map_err(|error| match error.kind() {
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
        // A signal, not an answer, perhaps the very one now ending nocap. An
        // I/O error is not passed on to requests waiting for this one.
        if output.status.code().is_none() {
            return Err(Error::new(
                ErrorCode::IoError,
                "yt-dlp was stopped by a signal",
                "Run the request again.",
            ));
        }
        let failure = failure::diagnose(
            &output.stdout,
            &output.stderr,
            session.authenticated,
            *retries,
        );
        match failure.retry_after {
            Some(delay) => {
                *retries += 1;
                thread::sleep(delay);
            }
            None => {
                session
                    .audio_refused
                    .set(failure::is_audio_refused(&output.stderr));
                return Err(failure.error);
            }
        }
    }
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
fn parse_json3(bytes: &[u8]) -> Result<Vec<Cue>, Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Json3 {
        wire_magic: Option<String>,
        events: Option<Vec<Event>>,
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
    #[serde(rename_all = "camelCase")]
    struct Piece {
        #[serde(default)]
        utf8: String,
        t_offset_ms: Option<u64>,
        ac_asr_conf: Option<IgnoredAny>,
    }

    let unreadable = || extraction_failed("the caption track is unreadable");
    let json3: Json3 = serde_json::from_slice(bytes).map_err(|_| unreadable())?;
    let events = match json3.events {
        Some(events) => events,
        // An empty list is left out, but only of a real caption document.
        None if json3.wire_magic.is_some() => Vec::new(),
        None => return Err(unreadable()),
    };
    Ok(events
        .into_iter()
        .filter_map(|event| {
            let start = event.t_start_ms as f64 / 1000.0;
            let word_timed = event
                .segs
                .iter()
                .any(|piece| piece.t_offset_ms.is_some() || piece.ac_asr_conf.is_some());
            let offset = event
                .segs
                .iter()
                .filter_map(|piece| piece.t_offset_ms)
                .max();
            let text: String = event.segs.into_iter().map(|piece| piece.utf8).collect();
            (!text.trim().is_empty()).then(|| Cue {
                segment: Segment {
                    start,
                    end: event.t_start_ms.saturating_add(event.d_duration_ms) as f64 / 1000.0,
                    text,
                },
                last_word: word_timed.then(|| start + offset.unwrap_or(0) as f64 / 1000.0),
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
        "this video has no usable captions in its original language",
        "Leave out --captions-only to transcribe the audio.",
    )
}

fn captions_withheld() -> Error {
    extraction_failed("YouTube withheld captions that need a PO token")
}

fn io_error(error: io::Error) -> Error {
    Error::new(
        ErrorCode::IoError,
        error.to_string(),
        "Check free disk space and permissions.",
    )
}
