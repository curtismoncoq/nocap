//! A JSON file standing in for the engine in tests, named by
//! `NOCAP_TEST_INFERENCE`. Each run records the number of samples it was
//! given, the first one that is loud, and any language hint. With `calls`, the
//! nth run says the nth of them. A run waits while `<script>.hold` exists.

use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::thread;

use serde::Deserialize;

use super::{Output, Piece, failed};
use crate::Error;
use crate::transcript::Segment;

pub(super) fn path() -> Option<PathBuf> {
    env::var_os("NOCAP_TEST_INFERENCE").map(PathBuf::from)
}

/// Leaves a mark, so that tests can see that no engine was loaded.
pub(super) fn loaded(path: &std::path::Path) {
    let mut name = path.as_os_str().to_owned();
    name.push(".loaded");
    let _ = fs::write(name, "");
}

pub(super) struct Engine {
    pub path: PathBuf,
    /// Runs so far.
    pub runs: usize,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Script {
    language: Option<String>,
    text: String,
    pieces: Vec<ScriptPiece>,
    error: Option<String>,
    /// Never return, like an inference that cannot be interrupted.
    hang: bool,
    calls: Vec<Script>,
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
        let script = fs::read(&self.path).map_err(|error| failed(error.to_string()))?;
        let script: Script =
            serde_json::from_slice(&script).map_err(|error| failed(error.to_string()))?;
        let run = self.runs;
        self.runs += 1;
        if run == 0 {
            self.started()?;
        }
        self.record(".heard", &audio.len().to_string())?;
        let loud = audio.iter().position(|sample| sample.abs() > 0.2);
        self.record(".loud", &loud.map_or("-".to_owned(), |at| at.to_string()))?;
        if let Some(language) = language {
            self.record(".hint", language)?;
        }
        let script = match script.calls.is_empty() {
            true => script,
            false => script.calls.into_iter().nth(run).unwrap_or_default(),
        };
        self.held();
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

    /// Adds a line to `.runs`, which every process using this script appends
    /// to, so that tests can count transcriptions.
    fn started(&self) -> Result<(), Error> {
        let mut name = self.path.clone().into_os_string();
        name.push(".runs");
        fs::File::options()
            .append(true)
            .create(true)
            .open(name)
            .and_then(|mut file| file.write_all(format!("{}\n", std::process::id()).as_bytes()))
            .map_err(|error| failed(error.to_string()))
    }

    /// Waits while the file named after the script with `.hold` exists.
    fn held(&self) {
        let mut name = self.path.clone().into_os_string();
        name.push(".hold");
        while std::path::Path::new(&name).exists() {
            thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Adds a line to the file named after the script with `suffix`; the
    /// first run of a process starts it afresh.
    fn record(&self, suffix: &str, line: &str) -> Result<(), Error> {
        let mut name = self.path.clone().into_os_string();
        name.push(suffix);
        let mut lines = match self.runs {
            1 => String::new(),
            _ => fs::read_to_string(&name).unwrap_or_default() + "\n",
        };
        lines.push_str(line);
        fs::write(name, lines).map_err(|error| failed(error.to_string()))
    }
}
