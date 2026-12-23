//! Transcribing a recording on this machine. Nothing about it is cached.

use std::path::Path;
use std::time::Duration;

use crate::section::Window;
use crate::transcript::{Source, Transcript};
use crate::{Error, ErrorCode, audio, inference, language, limit, models, output, progress};

/// Audio decoded around the selection, in seconds, so that speech running into
/// it is heard whole.
const MARGIN: f64 = 10.0;

/// How to transcribe a file.
pub struct Request<'a> {
    /// An ID or alias of installed weights.
    pub model: Option<&'a str>,
    /// What is spoken; without it the model detects that itself.
    pub language: Option<&'a str>,
    /// Only this part is read, and only segments overlapping it are returned.
    pub window: Window,
    pub max_duration: Duration,
    /// Ignore `max_duration`.
    pub forced: bool,
}

/// The transcript has no segments if no speech was detected.
pub fn transcribe(path: &Path, request: &Request) -> Result<Transcript, Error> {
    // Everything cheap is checked before anything is decoded or loaded.
    inference::check_platform()?;
    if !path.is_file() {
        return Err(audio::invalid_file("the input is not a file"));
    }
    let model = models::resolve(request.model.ok_or_else(|| {
        Error::new(
            ErrorCode::InvalidInput,
            "local files need a speech model",
            "Pass --model ID; `nocap models list` shows which are installed.",
        )
    })?)?;
    let language = request
        .language
        .map(|given| hint(&model, given))
        .transpose()?;
    let recording = audio::probe(path)?;
    let window = request.window;
    if recording.duration.is_some_and(|end| window.start >= end) {
        return Err(past_the_end());
    }
    limit::check(
        recording.duration,
        window,
        request.max_duration,
        request.forced,
    )?;
    progress::step("Verifying model weights");
    let weights = model.installed_path()?.ok_or_else(|| {
        Error::new(
            ErrorCode::ModelUnavailable,
            format!("{} is not installed", model.id),
            format!("Run `nocap models pull {}`.", model.id),
        )
    })?;
    audio::check_ffmpeg()?;

    progress::step("Loading the model");
    let mut engine = inference::Engine::load(&weights)?;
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
        joined.add(engine.hear(&samples, language.as_deref())?, start, end);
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

    Ok(Transcript {
        video_id: None,
        url: None,
        title: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        channel: None,
        published: None,
        duration: recording.duration.or(whole.then_some(decoded)),
        linked_time: None,
        language: recognition.language,
        source: Source::LocalTranscription,
        model: Some(model.id),
        caption_track: None,
        audio_track: None,
        chapters: Vec::new(),
        raw_segments: segments.clone(),
        segments,
    })
}

/// The code to hint the engine with: exactly one the model advertises.
fn hint(model: &models::Model, given: &str) -> Result<String, Error> {
    language::code(given)
        .filter(|code| model.languages.contains(code))
        .ok_or_else(|| {
            Error::new(
                ErrorCode::InvalidInput,
                format!("{} does not support the language {given:?}", model.id),
                format!(
                    "Pass --lang with one of {}, or leave it out.",
                    model.languages.join(", ")
                ),
            )
        })
}

fn past_the_end() -> Error {
    Error::new(
        ErrorCode::InvalidInput,
        "the selection starts after the recording ends",
        "Pass an earlier --start.",
    )
}
