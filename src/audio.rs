//! Reading a recording with ffprobe and ffmpeg, a chunk at a time.
//!
//! The samples go to a pipe, so there is no temporary audio to remove, and the
//! recording is only ever read.

use std::ffi::OsString;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, ExitStatus};

use serde::Deserialize;

use crate::{Error, ErrorCode, inference, tag, temp};

/// Audio given to the engine at once. Its memory use grows with this: Parakeet
/// takes 0.5 GB for two minutes and 2.6 GB for ten, and up to two minutes it
/// runs exactly as its authors evaluated it. The engine cuts this further
/// itself where its model needs that.
const CHUNK: usize = 120 * inference::SAMPLE_RATE;
/// Audio that successive chunks share, so that every word is whole in one of
/// them, well away from the engine's edges, with enough words to join on.
const OVERLAP: usize = 10 * inference::SAMPLE_RATE;

/// What a local file holds.
pub struct Recording {
    /// The index of the audio stream to read: the default one, else the first.
    stream: u32,
    /// Seconds, if the file says.
    pub duration: Option<f64>,
    /// What that stream is tagged as speaking, if that is worth believing.
    pub language: Option<String>,
}

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<Stream>,
    format: Option<Format>,
}

#[derive(Deserialize)]
struct Stream {
    index: u32,
    codec_type: Option<String>,
    disposition: Option<Disposition>,
    tags: Option<Tags>,
}

#[derive(Deserialize)]
struct Tags {
    language: Option<String>,
}

#[derive(Deserialize)]
struct Disposition {
    default: u8,
}

#[derive(Deserialize)]
struct Format {
    duration: Option<String>,
}

/// Reads only the file's headers.
pub fn probe(path: &Path) -> Result<Recording, Error> {
    let mut command = Command::new("ffprobe");
    command
        .args(["-v", "error", "-protocol_whitelist", "file,pipe"])
        .args([
            "-show_entries",
            "format=duration:stream=index,codec_type:stream_disposition=default\
             :stream_tags=language",
        ])
        .args(["-of", "json"])
        .arg(input(path));
    let output = temp::output(&mut command).map_err(|error| failure("ffprobe", &error))?;
    check_signal("ffprobe", output.status)?;
    let probe: Probe = serde_json::from_slice(&output.stdout)
        .ok()
        .filter(|_| output.status.success())
        .ok_or_else(unreadable)?;
    let is_default = |s: &Stream| s.disposition.as_ref().is_some_and(|d| d.default != 0);
    let audio = probe
        .streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("audio"));
    let stream = audio
        .clone()
        .find(|s| is_default(s))
        .or_else(|| audio.clone().next())
        .ok_or_else(|| invalid_file("the file has no audio stream"))?;
    let duration = probe.format.and_then(|format| format.duration);
    let tag = stream
        .tags
        .as_ref()
        .and_then(|tags| tags.language.as_deref());
    Ok(Recording {
        stream: stream.index,
        language: tag.and_then(tag::believed),
        duration: duration
            .and_then(|seconds| seconds.parse().ok())
            .filter(|seconds: &f64| seconds.is_finite() && *seconds > 0.0),
    })
}

/// That ffmpeg can be run, before anything slow.
pub fn check_ffmpeg() -> Result<(), Error> {
    check("ffmpeg")
}

/// The same for ffprobe, where the file it would read is still to be fetched.
pub fn check_ffprobe() -> Result<(), Error> {
    check("ffprobe")
}

fn check(tool: &str) -> Result<(), Error> {
    let output =
        temp::output(Command::new(tool).arg("-version")).map_err(|error| failure(tool, &error))?;
    if !output.status.success() {
        return Err(Error::new(
            ErrorCode::MissingDependency,
            format!("{tool} does not run"),
            "Reinstall ffmpeg, for example with `brew reinstall ffmpeg`.",
        ));
    }
    Ok(())
}

/// Overlapping chunks of a recording, decoded as they are asked for.
pub struct Chunks {
    /// Gone once its output has ended.
    ffmpeg: Option<temp::Tool>,
    /// The end of the last chunk, to start the next one with.
    kept: Vec<f32>,
    /// Where `kept` starts, in samples.
    offset: usize,
}

impl Recording {
    /// The audio from `from` to `to`, in seconds of the file; `to` may be
    /// infinite.
    pub fn chunks(&self, path: &Path, from: f64, to: f64) -> Result<Chunks, Error> {
        let mut command = Command::new("ffmpeg");
        command.args(["-nostdin", "-v", "error"]);
        command.args(["-protocol_whitelist", "file,pipe"]);
        // Before the input, to skip there. Audio is still cut to the sample,
        // wherever the video's keyframes are.
        if from > 0.0 {
            command.args(["-ss", &from.to_string()]);
        }
        command.arg("-i").arg(input(path));
        if to.is_finite() {
            command.args(["-t", &(to - from).to_string()]);
        }
        command
            .args(["-map", &format!("0:{}", self.stream), "-ac", "1", "-ar"])
            .arg(inference::SAMPLE_RATE.to_string())
            // Silence where the stream has none yet, so that times stay the
            // file's own.
            .args(["-af", "aresample=async=1:first_pts=0"])
            .args(["-f", "f32le", "pipe:1"]);
        let ffmpeg = temp::spawn(&mut command).map_err(|error| failure("ffmpeg", &error))?;
        Ok(Chunks {
            ffmpeg: Some(ffmpeg),
            kept: Vec::new(),
            offset: 0,
        })
    }
}

impl Chunks {
    /// The next chunk and the sample it starts at.
    pub fn next_chunk(&mut self) -> Result<Option<(usize, Vec<f32>)>, Error> {
        let Some(ffmpeg) = &mut self.ffmpeg else {
            return Ok(None);
        };
        let wanted = (CHUNK - self.kept.len()) * 4;
        let mut bytes = Vec::with_capacity(wanted);
        ffmpeg
            .stdout()
            .take(wanted as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| failure("ffmpeg", &error))?;
        let ended = bytes.len() < wanted;
        if ended && let Some(ffmpeg) = self.ffmpeg.take() {
            let status = ffmpeg.wait().map_err(|error| failure("ffmpeg", &error))?;
            check_signal("ffmpeg", status)?;
            if !status.success() {
                return Err(unreadable());
            }
        }
        let new = bytes.as_chunks().0;
        if new.is_empty() {
            return Ok(None);
        }
        let mut chunk = std::mem::take(&mut self.kept);
        chunk.extend(new.iter().map(|&sample| f32::from_le_bytes(sample)));
        let start = self.offset;
        if !ended {
            self.kept = chunk[chunk.len() - OVERLAP..].to_vec();
            self.offset += chunk.len() - OVERLAP;
        }
        Ok(Some((start, chunk)))
    }
}

/// A signal to the whole process group can stop a tool before it stops nocap.
/// That says nothing about the file, so it must be an I/O error, which is not
/// passed on to requests waiting for this one. ffmpeg catches signals and
/// exits with 255.
fn check_signal(tool: &str, status: ExitStatus) -> Result<(), Error> {
    if matches!(status.code(), None | Some(255)) {
        return Err(Error::new(
            ErrorCode::IoError,
            format!("{tool} was stopped by a signal"),
            "Run the request again.",
        ));
    }
    Ok(())
}

/// `file:` keeps a name from being read as a URL or an option; with the
/// protocol whitelist, a playlist file cannot reach the network either.
fn input(path: &Path) -> OsString {
    let mut input = OsString::from("file:");
    input.push(path);
    input
}

fn failure(tool: &str, error: &io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::NotFound => Error::new(
            ErrorCode::MissingDependency,
            format!("{tool} is not installed or not on PATH"),
            "Install ffmpeg, for example with `brew install ffmpeg`.",
        ),
        _ => Error::new(
            ErrorCode::IoError,
            error.to_string(),
            format!("Check that {tool} can be run."),
        ),
    }
}

fn unreadable() -> Error {
    invalid_file("ffmpeg could not read any audio from the file")
}

pub fn invalid_file(message: &str) -> Error {
    Error::new(
        ErrorCode::InvalidInput,
        message,
        "Pass an audio or video file that `ffmpeg -i FILE` can read.",
    )
}
