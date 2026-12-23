//! A JSON file standing in for the engine in tests, named by
//! `NOCAP_TEST_INFERENCE`. It records the number of samples it was given,
//! and any language hint.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::thread;

use serde::Deserialize;

use super::{Output, Piece, failed};
use crate::Error;
use crate::transcript::Segment;

pub(super) fn path() -> Option<PathBuf> {
    env::var_os("NOCAP_TEST_INFERENCE").map(PathBuf::from)
}

pub(super) struct Engine(pub PathBuf);

#[derive(Default, Deserialize)]
#[serde(default)]
struct Script {
    language: Option<String>,
    text: String,
    pieces: Vec<ScriptPiece>,
    error: Option<String>,
    /// Never return, like an inference that cannot be interrupted.
    hang: bool,
}

#[derive(Deserialize)]
struct ScriptPiece {
    start: f64,
    end: f64,
    text: String,
    words: Vec<Word>,
}

#[derive(Deserialize)]
struct Word {
    start: f64,
    end: f64,
    text: String,
}

impl Engine {
    pub(super) fn run(&mut self, audio: &[f32], language: Option<&str>) -> Result<Output, Error> {
        let script = fs::read(&self.0).map_err(|error| failed(error.to_string()))?;
        let script: Script =
            serde_json::from_slice(&script).map_err(|error| failed(error.to_string()))?;
        let mut heard = self.0.clone().into_os_string();
        heard.push(".heard");
        fs::write(heard, audio.len().to_string()).map_err(|error| failed(error.to_string()))?;
        if let Some(language) = language {
            let mut hint = self.0.clone().into_os_string();
            hint.push(".hint");
            fs::write(hint, language).map_err(|error| failed(error.to_string()))?;
        }
        if script.hang {
            loop {
                thread::park();
            }
        }
        if let Some(error) = script.error {
            return Err(failed(error));
        }
        let segment = |start, end, text| Segment { start, end, text };
        Ok(Output {
            language: script.language,
            text: script.text,
            pieces: script
                .pieces
                .into_iter()
                .map(|piece| Piece {
                    segment: segment(piece.start, piece.end, piece.text),
                    words: piece
                        .words
                        .into_iter()
                        .map(|word| segment(word.start, word.end, word.text))
                        .collect(),
                })
                .collect(),
        })
    }
}
