//! The version 1 JSON documents.

use serde::Serialize;

use crate::Error;
use crate::transcript::{Chapter, Transcript};
use crate::youtube::{Info, Track};

#[derive(Serialize)]
struct Document<'a> {
    version: u32,
    kind: &'a str,
    video_id: Option<&'a str>,
    url: Option<&'a str>,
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

/// The `info` and `chapters` kinds: common metadata and no segments.
#[derive(Serialize)]
struct Inspection<'a> {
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
    chapters: &'a [Chapter],
    #[serde(skip_serializing_if = "Option::is_none")]
    caption_tracks: Option<&'a [Track]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    captions_withheld: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_tracks: Option<&'a [Track]>,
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
        video_id: transcript.video_id.as_deref(),
        url: transcript.url.as_deref(),
        title: transcript.title.as_deref(),
        channel: transcript.channel.as_deref(),
        published: transcript.published.as_deref(),
        duration: transcript.duration,
        linked_time: transcript.linked_time,
        language: transcript.language.as_deref(),
        source: transcript.source.as_str(),
        model: transcript.model.as_deref(),
        // Truncation does not exist yet.
        chapters: &transcript.chapters,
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

pub fn info(info: &Info) -> String {
    inspection(
        "info",
        info,
        Some(&info.caption_tracks),
        Some(info.captions_withheld),
        Some(&info.audio_tracks),
    )
}

pub fn chapters(info: &Info) -> String {
    inspection("chapters", info, None, None, None)
}

fn inspection(
    kind: &str,
    info: &Info,
    caption_tracks: Option<&[Track]>,
    captions_withheld: Option<bool>,
    audio_tracks: Option<&[Track]>,
) -> String {
    line(&Inspection {
        version: 1,
        kind,
        video_id: &info.video_id,
        url: &info.url,
        title: info.title.as_deref(),
        channel: info.channel.as_deref(),
        published: info.published.as_deref(),
        duration: info.duration,
        linked_time: info.linked_time,
        language: info.language.as_deref(),
        chapters: &info.chapters,
        caption_tracks,
        captions_withheld,
        audio_tracks,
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
