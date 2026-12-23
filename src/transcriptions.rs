//! Cached transcripts made by a model here, which are kept apart from
//! captions, and which of them may answer a request.
//!
//! One answers only where its model could have been used now: the pinned one,
//! by `--model` or a route, or else any that automatic choice could pick, the
//! newest first. A change of preference, usual languages or installed weights
//! therefore does not transcribe again; `--refresh` does. It also needs the
//! catalog's revision and weights, the same `--lang` hint, the same audio and
//! all of the selected part. Nothing here looks at weights, audio or network.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::cache::{self, Coverage};
use crate::choose;
use crate::config::Config;
use crate::models::Model;
use crate::section::Window;
use crate::transcript::{Segment, Transcript};

const KIND: &str = "transcription";

/// What a local file was when it was read.
#[derive(Serialize, Deserialize)]
pub(crate) struct File {
    /// Device, inode, size, and modification and change times. A rewrite moves
    /// the change time even if size and modification time are put back.
    pub identity: String,
    /// What its audio is tagged as speaking.
    pub language: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    revision: String,
    sha256: String,
    /// The code the engine was hinted with.
    hint: Option<String>,
    coverage: Coverage,
    /// For a local file; a video is told apart by the directory.
    file: Option<File>,
    /// Names the model and the audio track. Without segments if no speech was
    /// detected.
    transcript: Transcript,
}

/// Keep the transcript of `window`, replacing one made the same way.
pub(crate) fn save(
    cache: &cache::Video,
    model: &Model,
    hint: Option<&str>,
    window: Window,
    file: Option<File>,
    transcript: &Transcript,
) -> bool {
    let coverage = Coverage::of(window, transcript.duration);
    let made_of = serde_json::json!([
        model.id,
        model.revision,
        model.weights.sha256,
        hint,
        coverage,
        transcript.audio_track,
    ]);
    let key: String = Sha256::digest(made_of.to_string())[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let entry = Entry {
        revision: model.revision.clone(),
        sha256: model.weights.sha256.clone(),
        hint: hint.map(str::to_owned),
        coverage,
        file,
        transcript: transcript.clone(),
    };
    cache.write(&format!("{KIND}.{key}.json"), entry)
}

/// What was asked of a model.
pub(crate) struct Wanted<'a> {
    pub model: Option<&'a str>,
    /// `--lang`, as given.
    pub language: Option<&'a str>,
    pub config: &'a Config,
}

/// What a request makes of the recording an entry transcribed.
pub(crate) struct Source {
    /// The selected part.
    pub window: Window,
    /// What its audio's metadata says is spoken.
    pub language: Option<String>,
}

/// The newest cached transcript that answers, cut to the selection. `source`
/// gives `None` for an entry of other audio.
pub(crate) fn find(
    cache: &cache::Video,
    wanted: &Wanted,
    source: impl Fn(&Transcript, Option<&File>) -> Option<Source>,
) -> Option<Transcript> {
    for entry in cache.newest::<Entry>(KIND) {
        let Some(Source { window, language }) = source(&entry.transcript, entry.file.as_ref())
        else {
            continue;
        };
        let mut transcript = entry.transcript;
        let request = choose::Request {
            model: wanted.model,
            hint: wanted.language,
            audio_language: language.as_deref(),
        };
        let made_by = |model: &Model| {
            transcript.model.as_ref() == Some(&model.id)
                && model.revision == entry.revision
                && model.weights.sha256 == entry.sha256
        };
        let hint = wanted.language.and_then(crate::language::code);
        // Past the end is an error, which a fresh run reports.
        if entry.hint != hint
            || !choose::acceptable(&request, wanted.config)
                .iter()
                .any(made_by)
            || transcript.duration.is_some_and(|end| window.start >= end)
            || !entry.coverage.covers(window, transcript.duration)
        {
            continue;
        }
        let overlaps = |s: &Segment| {
            s.start < window.end && (s.start >= window.start || s.end > window.start)
        };
        transcript.segments.retain(overlaps);
        transcript.raw_segments.retain(overlaps);
        return Some(transcript);
    }
    None
}
