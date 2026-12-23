//! The version 1 JSON documents.

use serde::Serialize;

use crate::Error;
use crate::transcript::Transcript;

#[derive(Serialize)]
struct Document<'a> {
    version: u32,
    kind: &'a str,
    video_id: &'a str,
    url: &'a str,
    title: Option<&'a str>,
    channel: Option<&'a str>,
    published: Option<&'a str>,
    duration: Option<f64>,
    linked_time: Option<u64>,
    language: Option<&'a str>,
    source: &'a str,
    model: Option<&'a str>,
    chapters: &'a [Chapter],
    segments: Vec<Segment<'a>>,
    truncated: bool,
    continuation_time: Option<f64>,
}

#[derive(Serialize)]
struct Chapter {
    title: String,
    start: f64,
    end: f64,
}

#[derive(Serialize)]
struct Segment<'a> {
    start: f64,
    end: f64,
    text: &'a str,
}

#[derive(Serialize)]
struct Failure<'a> {
    error: Details<'a>,
}

#[derive(Serialize)]
struct Details<'a> {
    code: &'a str,
    message: &'a str,
    hint: &'a str,
    retryable: bool,
}

/// `raw` selects the original caption text over the cleaned one.
pub fn transcript(transcript: &Transcript, raw: bool) -> String {
    let segments = if raw {
        &transcript.raw_segments
    } else {
        &transcript.segments
    };
    line(&Document {
        version: 1,
        kind: "transcript",
        video_id: &transcript.video_id,
        url: &transcript.url,
        title: transcript.title.as_deref(),
        channel: transcript.channel.as_deref(),
        published: transcript.published.as_deref(),
        duration: transcript.duration,
        linked_time: transcript.linked_time,
        language: transcript.language.as_deref(),
        source: transcript.source.as_str(),
        // Captions involve no model; chapters and truncation do not exist yet.
        model: None,
        chapters: &[],
        segments: segments
            .iter()
            .map(|segment| Segment {
                start: segment.start,
                end: segment.end,
                text: &segment.text,
            })
            .collect(),
        truncated: false,
        continuation_time: None,
    })
}

pub fn error(error: &Error) -> String {
    line(&Failure {
        error: Details {
            code: error.code.as_str(),
            message: &error.message,
            hint: &error.hint,
            retryable: error.code.retryable(),
        },
    })
}

fn line(document: &impl Serialize) -> String {
    let mut out = serde_json::to_string(document).expect("documents have only string keys");
    out.push('\n');
    out
}
