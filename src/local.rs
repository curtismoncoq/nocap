//! Transcribing a recording on this machine. Nothing about it is cached.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::{Command, Output};

use crate::config::Config;
use crate::transcript::{Source, Transcript};
use crate::{Error, ErrorCode, choose, inference, progress, tag, temp};

/// `model` is an ID or alias, and `language` says what is spoken. Without them
/// [`choose`] picks a model, which detects the language itself.
pub fn transcribe(
    path: &Path,
    model: Option<&str>,
    language: Option<&str>,
    config: &Config,
) -> Result<Transcript, Error> {
    // Everything cheap is checked before anything is decoded or downloaded.
    inference::check_platform()?;
    if !path.is_file() {
        return Err(invalid_file("the input is not a file"));
    }
    ffmpeg(Command::new("ffmpeg").arg("-version"))?;
    let tagged = match language {
        Some(_) => None,
        None => tag::language(path),
    };
    progress::step("Verifying model weights");
    let request = choose::Request {
        model,
        hint: language,
        audio_language: tagged.as_deref(),
    };
    let chosen = choose::select(&request, config)?;

    progress::step("Reading audio");
    let audio = decode(path)?;
    // May download, so it comes after every check.
    let weights = chosen.weights()?;
    progress::step("Loading the model");
    let mut engine = inference::Engine::load(&weights)?;
    progress::step("Transcribing");
    let recognition = engine.transcribe(&audio, chosen.hint.as_deref())?;

    Ok(Transcript {
        video_id: None,
        url: None,
        title: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        channel: None,
        published: None,
        duration: Some(inference::seconds(audio.len())),
        linked_time: None,
        language: recognition.language,
        source: Source::LocalTranscription,
        model: Some(chosen.model.id),
        caption_track: None,
        audio_track: None,
        chapters: Vec::new(),
        raw_segments: recognition.segments.clone(),
        segments: recognition.segments,
    })
}

/// The first audio stream as the samples the engine takes.
fn decode(path: &Path) -> Result<Vec<f32>, Error> {
    // `file:` keeps a name from being read as a URL or an option, and the
    // whitelist keeps a playlist file from reaching the network.
    let mut input = OsString::from("file:");
    input.push(path);
    let mut command = Command::new("ffmpeg");
    command
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
        ])
        .arg("-i")
        .arg(input)
        .args(["-map", "0:a:0", "-ac", "1", "-ar"])
        .arg(inference::SAMPLE_RATE.to_string())
        // The samples go to a pipe, so there is no temporary audio to remove.
        .args(["-f", "f32le", "pipe:1"]);
    let output = ffmpeg(&mut command)?;
    let audio: Vec<f32> = output
        .stdout
        .as_chunks()
        .0
        .iter()
        .map(|&sample| f32::from_le_bytes(sample))
        .collect();
    if !output.status.success() || audio.is_empty() {
        return Err(invalid_file(
            "ffmpeg could not read any audio from the file",
        ));
    }
    Ok(audio)
}

fn ffmpeg(command: &mut Command) -> Result<Output, Error> {
    temp::output(command).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Error::new(
            ErrorCode::MissingDependency,
            "ffmpeg is not installed or not on PATH",
            "Install ffmpeg, for example with `brew install ffmpeg`.",
        ),
        _ => Error::new(
            ErrorCode::IoError,
            error.to_string(),
            "Check that ffmpeg can be run.",
        ),
    })
}

fn invalid_file(message: &str) -> Error {
    Error::new(
        ErrorCode::InvalidInput,
        message,
        "Pass an audio file that `ffmpeg -i FILE` can read.",
    )
}
