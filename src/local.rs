//! Transcribing a recording on this machine. Nothing about it is cached.

use std::path::Path;

use crate::config::Config;
use crate::section::Window;
use crate::transcript::{Segment, Source, Transcript};
use crate::{Error, ErrorCode, audio, choose, inference, limit, output, progress};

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
}

/// The transcript has no segments if no speech was detected.
pub fn transcribe(path: &Path, request: &Request, config: &Config) -> Result<Transcript, Error> {
    // Everything cheap is checked before anything is downloaded, loaded or
    // decoded.
    inference::check_platform()?;
    if !path.is_file() {
        return Err(audio::invalid_file("the input is not a file"));
    }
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

    let heard = hear(&recording, path, window, &weights, chosen.hint.as_deref())?;

    Ok(Transcript {
        video_id: None,
        url: None,
        title: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        channel: None,
        published: None,
        duration: heard.duration,
        linked_time: None,
        language: heard.language,
        source: Source::LocalTranscription,
        model: Some(chosen.model.id),
        caption_track: None,
        audio_track: None,
        chapters: Vec::new(),
        raw_segments: heard.segments.clone(),
        segments: heard.segments,
    })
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

/// Loads the model and decodes and transcribes `window` of the file.
pub(crate) fn hear(
    recording: &audio::Recording,
    path: &Path,
    window: Window,
    weights: &Path,
    hint: Option<&str>,
) -> Result<Heard, Error> {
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
