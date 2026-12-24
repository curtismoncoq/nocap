//! The transcribe.cpp binding, using Metal.

use std::path::Path;

use transcribe_cpp::{Model, RunOptions, Session};

use super::{Output, Piece, failed};
use crate::Error;
use crate::transcript::Segment;

pub(super) struct Engine(Session);

impl Engine {
    pub(super) fn load(weights: &Path) -> Result<Self, Error> {
        // The native default is to log to stderr, which carries only failures.
        transcribe_cpp::disable_logging();
        Model::load(weights)
            .and_then(|model| model.session())
            .map(Self)
            .map_err(|error| failed(error.to_string()))
    }

    /// The defaults detect the language, unless hinted, and give the finest times the model has.
    /// Truncated and repeating output are errors, so no partial text gets out.
    pub(super) fn run(&mut self, audio: &[f32], language: Option<&str>) -> Result<Output, Error> {
        let options = RunOptions {
            language: language.map(str::to_owned),
            ..RunOptions::default()
        };
        let result = self
            .0
            .run(audio, &options)
            .map_err(|error| failed(error.to_string()))?;
        let segment = |t0_ms: i64, t1_ms: i64, text: String| Segment {
            start: t0_ms as f64 / 1000.0,
            end: t1_ms as f64 / 1000.0,
            text,
        };
        let mut words = result.words.into_iter().peekable();
        let pieces = result
            .segments
            .into_iter()
            .enumerate()
            .map(|(index, piece)| {
                let mut timed = Vec::new();
                while let Some(word) = words.next_if(|word| word.seg_index <= index as i32) {
                    if word.seg_index == index as i32 {
                        timed.push(segment(word.t0_ms, word.t1_ms, word.text));
                    }
                }
                Piece {
                    segment: segment(piece.t0_ms, piece.t1_ms, piece.text),
                    words: timed,
                }
            })
            .collect();
        Ok(Output {
            language: result.language,
            text: result.text,
            pieces,
        })
    }
}
