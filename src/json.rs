//! The version 1 JSON documents.

use serde::Serialize;

use crate::Error;
use crate::section::Section;
use crate::transcript::{Chapter, Transcript};
use crate::youtube::{Info, Track, TrackKind};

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
    caption_track: Option<TrackName<'a>>,
    audio_track: Option<TrackName<'a>>,
    chapters: &'a [Chapter],
    segments: Vec<Segment<'a>>,
    truncated: bool,
    continuation_time: Option<f64>,
}

/// A track as `--info` identifies it.
#[derive(Serialize)]
struct TrackName<'a> {
    id: Option<&'a str>,
    #[serde(rename = "type")]
    kind: TrackKind,
}

fn track_name(track: &Track) -> TrackName<'_> {
    TrackName {
        id: track.id.as_deref(),
        kind: track.kind,
    }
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

/// The metadata of the whole video and the segments of one section of it.
pub fn transcript(transcript: &Transcript, section: &Section) -> String {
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
        caption_track: transcript.caption_track.as_ref().map(track_name),
        audio_track: transcript.audio_track.as_ref().map(track_name),
        chapters: &transcript.chapters,
        segments: section
            .segments
            .iter()
            .map(|segment| Segment {
                start: segment.start,
                end: segment.end,
                text: &segment.text,
            })
            .collect(),
        truncated: section.truncated,
        continuation_time: section.continuation_time,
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

/// Something the caller should know about a successful run, for stderr.
pub fn notice(message: &str) -> String {
    line(&serde_json::json!({ "notice": { "message": message } }))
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
