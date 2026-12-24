//! The transcript model and text processing.

use serde::{Deserialize, Serialize};

use crate::youtube::Track;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    /// Seconds from the start of the original video.
    pub start: f64,
    pub end: f64,
    /// Text as the source provided it.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub title: String,
    /// Seconds from the start of the original video.
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    ManualCaptions,
    AutomaticCaptions,
    LocalTranscription,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ManualCaptions => "manual_captions",
            Self::AutomaticCaptions => "automatic_captions",
            Self::LocalTranscription => "local_transcription",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    /// Absent for local files, like the other YouTube metadata.
    pub video_id: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
    pub channel: Option<String>,
    /// Publication date as `YYYY-MM-DD`.
    pub published: Option<String>,
    /// Seconds.
    pub duration: Option<f64>,
    /// Belongs to the request, so it is not cached.
    #[serde(skip)]
    pub linked_time: Option<u64>,
    pub language: Option<String>,
    pub source: Source,
    /// The captions read, under the `id` that `--info` prints. `None` when the
    /// text is not from captions.
    pub caption_track: Option<Track>,
    /// The audio whose speech this is: the requested track, or the original.
    /// `None` when the video does not say which that is.
    pub audio_track: Option<Track>,
    /// The ID of the speech model, for local transcription.
    pub model: Option<String>,
    pub chapters: Vec<Chapter>,
    /// Cleaned text, see [`crate::cleanup`].
    pub segments: Vec<Segment>,
    /// The same captions with their original text and timing.
    pub raw_segments: Vec<Segment>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Paragraph {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Silence, in seconds, that starts a new paragraph.
const PAUSE: f64 = 2.0;
/// A paragraph at least this long ends with its next sentence.
const LONG: usize = 500;
/// Captions without punctuation are cut here.
const TOO_LONG: usize = 1000;

/// Groups cleaned segments by their pauses and punctuation.
pub fn paragraphs(segments: &[Segment]) -> Vec<Paragraph> {
    let mut paragraphs: Vec<Paragraph> = Vec::new();
    for segment in segments {
        match paragraphs.last_mut() {
            Some(open) if !closes(open, segment.start) => {
                open.end = open.end.max(segment.end);
                open.text.push(' ');
                open.text.push_str(&segment.text);
            }
            _ => paragraphs.push(Paragraph {
                start: segment.start,
                end: segment.end,
                text: segment.text.clone(),
            }),
        }
    }
    paragraphs
}

fn closes(paragraph: &Paragraph, next_start: f64) -> bool {
    let length = paragraph.text.chars().count();
    let sentence = ends_sentence(&paragraph.text);
    next_start - paragraph.end >= PAUSE || length >= TOO_LONG || (sentence && length >= LONG)
}

pub(crate) fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(['"', '\'', ')', ']', '”', '’'])
        .ends_with(['.', '!', '?', '…', '。', '！', '？'])
}
