//! Speech recognition by transcribe.cpp, on Apple Silicon only.
//!
//! The engine returns long pieces of text, sometimes with word times; this
//! module joins the pieces of overlapping chunks and turns them into segments
//! worth reading and citing.

mod join;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod native;
#[cfg(debug_assertions)]
mod substitute;

use std::path::Path;

pub use join::Joined;

use crate::transcript::Segment;
use crate::{Error, ErrorCode};

/// Audio is mono `f32` at this rate.
pub const SAMPLE_RATE: usize = 16_000;

/// The length of `samples` samples of audio.
pub fn seconds(samples: usize) -> f64 {
    samples as f64 / SAMPLE_RATE as f64
}

/// What was said in a recording.
pub struct Recognition {
    /// Only if the engine detected it.
    pub language: Option<String>,
    /// Times are seconds of the recording.
    pub segments: Vec<Segment>,
}

/// The engine's own result for one buffer, in seconds from its start.
pub struct Output {
    language: Option<String>,
    /// The whole text, for an engine result with no pieces.
    text: String,
    pieces: Vec<Piece>,
}

/// A stretch of speech: up to the whole buffer, depending on the model.
struct Piece {
    segment: Segment,
    /// May be missing some or all of the words.
    words: Vec<Segment>,
}

/// Fails where local transcription is impossible, before any work is done.
pub fn check_platform() -> Result<(), Error> {
    #[cfg(debug_assertions)]
    if substitute::path().is_some() {
        return Ok(());
    }
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Ok(())
    } else {
        Err(unsupported())
    }
}

fn unsupported() -> Error {
    Error::new(
        ErrorCode::UnsupportedPlatform,
        "local transcription needs a Mac with Apple Silicon",
        "Run it on such a Mac; YouTube captions work everywhere.",
    )
}

/// A loaded model.
pub struct Engine(Loaded);

enum Loaded {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    Native(native::Engine),
    /// Tests stand a file in for the engine; release builds compile this out.
    #[cfg(debug_assertions)]
    Substitute(substitute::Engine),
}

impl Engine {
    pub fn load(weights: &Path) -> Result<Self, Error> {
        #[cfg(debug_assertions)]
        if let Some(path) = substitute::path() {
            substitute::loaded(&path);
            return Ok(Self(Loaded::Substitute(substitute::Engine {
                path,
                runs: 0,
            })));
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            native::Engine::load(weights).map(|engine| Self(Loaded::Native(engine)))
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            let _ = weights;
            Err(unsupported())
        }
    }

    /// `audio` is at [`SAMPLE_RATE`]. `language` is a hint, spelled as the
    /// model advertises it. An incomplete result is an error.
    ///
    /// Nothing is heard in silence: silent audio does not reach the engine,
    /// and text it places in a silent stretch is dropped.
    pub fn hear(&mut self, audio: &[f32], language: Option<&str>) -> Result<Output, Error> {
        let nothing = Output {
            language: None,
            text: String::new(),
            pieces: Vec::new(),
        };
        if silent(audio) {
            return Ok(nothing);
        }
        let mut output: Output = match &mut self.0 {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            Loaded::Native(engine) => engine.run(audio, language),
            #[cfg(debug_assertions)]
            Loaded::Substitute(engine) => engine.run(audio, language),
            // A release build for another platform has no engine at all.
            #[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), debug_assertions)))]
            _ => {
                let _ = language;
                Err(unsupported())
            }
        }?;
        if output.pieces.is_empty() && !output.text.trim().is_empty() {
            output.pieces.push(Piece {
                segment: Segment {
                    start: 0.0,
                    end: seconds(audio.len()),
                    text: std::mem::take(&mut output.text),
                },
                words: Vec::new(),
            });
        }
        output.pieces.retain(|piece| {
            let sample = |time: f64| ((time * SAMPLE_RATE as f64) as usize).min(audio.len());
            let span = sample(piece.segment.start)..sample(piece.segment.end);
            span.is_empty() || !silent(&audio[span])
        });
        Ok(output)
    }
}

/// Below about -60 dBFS throughout: no speech anyone could make out.
fn silent(audio: &[f32]) -> bool {
    audio.chunks(SAMPLE_RATE / 10).all(|window| {
        let power: f32 = window.iter().map(|sample| sample * sample).sum();
        power / (window.len() as f32) < 1e-6
    })
}

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), debug_assertions))]
fn failed(message: String) -> Error {
    Error::new(
        ErrorCode::TranscriptionFailed,
        format!("transcription failed: {message}"),
        "Try another model, and check that there is enough free memory.",
    )
}

fn segments(pieces: Vec<Piece>) -> Vec<Segment> {
    let mut segments = Vec::new();
    for Piece { segment, words } in pieces {
        match sentences(&segment.text, &words) {
            Some(timed) => segments.extend(timed),
            // Without a time for every word, the piece stays whole.
            None => {
                let text = segment.text.trim().to_owned();
                if !text.is_empty() {
                    segments.push(Segment { text, ..segment });
                }
            }
        }
    }
    segments
}

/// Silence, in seconds, that ends a segment.
const PAUSE: f64 = 2.0;
/// Speech without punctuation is cut at this many characters.
const TOO_LONG: usize = 300;

/// Where each word starts in `text`. `None` if any part of the text has no word.
fn locate<'a>(text: &str, words: &'a [Segment]) -> Option<Vec<(usize, &'a Segment)>> {
    let spoken = |gap: &str| gap.chars().any(char::is_alphanumeric);
    let mut found = Vec::new();
    let mut end = 0;
    for word in words {
        let letters = word.text.trim();
        if letters.is_empty() {
            continue;
        }
        let start = end + text[end..].find(letters)?;
        if spoken(&text[end..start]) {
            return None;
        }
        end = start + letters.len();
        found.push((start, word));
    }
    if found.is_empty() || spoken(&text[end..]) {
        return None;
    }
    Some(found)
}

/// Cuts `text` into sentences, timed by its words. The text is sliced, never
/// rebuilt from the words, so punctuation and spacing are the engine's own.
/// `None` if any part of the text has no word.
fn sentences(text: &str, words: &[Segment]) -> Option<Vec<Segment>> {
    let found = locate(text, words)?;

    let mut segments = Vec::new();
    let (mut from, mut began) = (0, found[0].1.start);
    for (index, &(_, word)) in found.iter().enumerate() {
        let next = found.get(index + 1);
        // Up to the next word, to take the punctuation between them along.
        let to = next.map_or(text.len(), |&(start, _)| start);
        let sentence = text[from..to].trim();
        let ends = sentence
            .trim_end_matches(['"', '\'', ')', ']', '”', '’'])
            .ends_with(['.', '!', '?', '…', '。', '！', '？']);
        if next.is_none_or(|&(_, next)| {
            ends || next.start - word.end >= PAUSE || sentence.chars().count() >= TOO_LONG
        }) {
            segments.push(Segment {
                start: began,
                end: word.end,
                text: sentence.to_owned(),
            });
            if let Some(&(_, next)) = next {
                (from, began) = (to, next.start);
            }
        }
    }
    Some(segments)
}
