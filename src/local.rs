//! Transcribing a recording on this machine. Its transcript is kept only if
//! the configuration opts local files in.

use std::fs;
use std::io;
use std::num::NonZeroUsize;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::cache::{self, Reuse};
use crate::config::Config;
use crate::models;
use crate::section::Window;
use crate::transcript::{Segment, Source, Transcript};
use crate::transcriptions::{self, File, Wanted};
use crate::{Error, ErrorCode, audio, choose, hub, inference, limit, output, progress, slot};

/// Audio decoded around the selection, in seconds, so that speech running into
/// it is heard whole.
const MARGIN: f64 = 10.0;

/// How to transcribe a file.
pub struct Request<'a> {
    /// An ID or alias, and what is spoken. Without them [`choose`] picks a
    /// model, which detects the language itself.
    pub model: Option<&'a str>,
    pub language: Option<&'a str>,
    /// Only this part is read, and only segments overlapping it are returned.
    pub window: Window,
    /// Transcribe even more than the configured maximum duration.
    pub forced: bool,
    /// What may be done with the cache, if local files are opted in.
    pub reuse: Reuse,
}

/// The transcript has no segments if no speech was detected.
///
/// A cached one needs neither the audio, the weights nor the engine. Without
/// the opt-in nothing is shared, so identical runs each transcribe.
pub fn transcribe(path: &Path, request: &Request, config: &Config) -> Result<Transcript, Error> {
    if !path.is_file() {
        inference::check_platform()?;
        return Err(audio::invalid_file("the input is not a file"));
    }
    let cached = (config.cache_local_files && request.reuse != Reuse::Bypass)
        .then(|| Cached::open(path))
        .flatten();
    let Some(Cached { cache, identity }) = cached else {
        return run(path, request, config, None).map(|(transcript, _)| transcript);
    };
    let wanted = Wanted {
        model: request.model,
        language: request.language,
        config,
    };
    let found = || {
        let mut transcript = transcriptions::find(&cache, &wanted, |_, file| {
            let file = file.filter(|file| file.identity == identity)?;
            Some(transcriptions::Source {
                window: request.window,
                language: file.language.clone(),
            })
        })?;
        transcript.title = title(path);
        Some(transcript)
    };
    let window = format!("{} {}", request.window.start, request.window.end);
    // An alias is the same work as the ID it stands for.
    let model = request.model.and_then(|name| models::resolve(name).ok());
    cache.share(
        &[
            Some(&identity),
            model.as_ref().map(|model| model.id.as_str()),
            request.language,
            Some(&window),
        ],
        request.reuse == Reuse::Refresh,
        found,
        || run(path, request, config, Some((&cache, &identity))),
    )
}

/// Where one file's transcripts are, and what it is now.
struct Cached {
    cache: cache::Video,
    identity: String,
}

impl Cached {
    fn open(path: &Path) -> Option<Self> {
        let identity = identity(path).ok()?;
        let name = fs::canonicalize(path).ok()?;
        let hash: String = Sha256::digest(name.as_os_str().as_bytes())[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Some(Self {
            cache: cache::Video::open(&format!("file-{hash}"))?,
            identity,
        })
    }
}

fn identity(path: &Path) -> io::Result<String> {
    fs::metadata(path).map(|metadata| hub::identity(&metadata))
}

fn title(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

/// Transcribe the file, and keep the result in `cache` if the file held still.
/// Also says whether it was kept.
fn run(
    path: &Path,
    request: &Request,
    config: &Config,
    cache: Option<(&cache::Video, &str)>,
) -> Result<(Transcript, bool), Error> {
    // Everything cheap is checked before anything is downloaded, loaded or
    // decoded.
    inference::check_platform()?;
    audio::check_ffmpeg()?;
    let recording = audio::probe(path)?;
    let window = request.window;
    if recording.duration.is_some_and(|end| window.start >= end) {
        return Err(past_the_end());
    }
    limit::check(
        recording.duration,
        window,
        config.transcription.max_duration,
        request.forced,
    )?;
    progress::step("Verifying model weights");
    let chosen = choose::select(
        &choose::Request {
            model: request.model,
            hint: request.language,
            audio_language: recording.language.as_deref(),
        },
        config,
    )?;
    // May download, so it comes after every check.
    let weights = chosen.weights()?;

    let heard = hear(
        &recording,
        path,
        window,
        &weights,
        chosen.hint.as_deref(),
        config.transcription.jobs,
    )?;

    let transcript = Transcript {
        video_id: None,
        url: None,
        title: title(path),
        channel: None,
        published: None,
        duration: heard.duration,
        linked_time: None,
        language: heard.language,
        source: Source::LocalTranscription,
        model: Some(chosen.model.id.clone()),
        caption_track: None,
        audio_track: None,
        chapters: Vec::new(),
        raw_segments: heard.segments.clone(),
        segments: heard.segments,
    };
    let saved = cache.is_some_and(|(cache, before)| {
        identity(path).is_ok_and(|now| now == before)
            && transcriptions::save(
                cache,
                &chosen.model,
                chosen.hint.as_deref(),
                window,
                Some(File {
                    identity: before.to_owned(),
                    language: recording.language.clone(),
                }),
                &transcript,
            )
    });
    Ok((transcript, saved))
}

/// What was said in the selected part of a recording.
pub(crate) struct Heard {
    /// Only if the engine detected it.
    pub language: Option<String>,
    /// Those overlapping the selection, in the recording's own time.
    pub segments: Vec<Segment>,
    /// Of the whole recording, if the file says or all of it was read.
    pub duration: Option<f64>,
}

/// Loads the model and decodes and transcribes `window` of the file, once one
/// of the `jobs` slots is free.
pub(crate) fn hear(
    recording: &audio::Recording,
    path: &Path,
    window: Window,
    weights: &Path,
    hint: Option<&str>,
    jobs: NonZeroUsize,
) -> Result<Heard, Error> {
    let _slot = slot::wait(jobs);
    progress::step("Loading the model");
    let mut engine = inference::Engine::load(weights)?;
    let from = (window.start - MARGIN).max(0.0);
    let mut chunks = recording.chunks(path, from, window.end + MARGIN)?;
    let mut joined = inference::Joined::default();
    let mut decoded = None;
    while let Some((first, samples)) = chunks.next_chunk()? {
        let start = from + inference::seconds(first);
        let end = start + inference::seconds(samples.len());
        progress::step(&format!(
            "Transcribing from {}",
            output::clock(start as u64)
        ));
        joined.add(engine.hear(&samples, hint)?, start, end);
        decoded = Some(end);
    }
    // A file of unknown length is measured by reading all of it.
    let decoded = decoded.ok_or_else(|| {
        if window.start > 0.0 {
            past_the_end()
        } else {
            audio::invalid_file("ffmpeg could not read any audio from the file")
        }
    })?;
    let whole = from == 0.0 && window.end.is_infinite();
    let recognition = joined.finish();
    let mut segments = recognition.segments;
    segments.retain(|s| s.start < window.end && (s.start >= window.start || s.end > window.start));
    Ok(Heard {
        language: recognition.language,
        segments,
        duration: recording.duration.or(whole.then_some(decoded)),
    })
}

pub(crate) fn past_the_end() -> Error {
    Error::new(
        ErrorCode::InvalidInput,
        "the selection starts after the recording ends",
        "Pass an earlier --start.",
    )
}
