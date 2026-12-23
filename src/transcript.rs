//! The transcript model and text processing.

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    /// Seconds from the start of the original video.
    pub start: f64,
    pub end: f64,
    /// Text as the source provided it.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub video_id: String,
    pub url: String,
    pub title: Option<String>,
    pub channel: Option<String>,
    /// Publication date as `YYYY-MM-DD`.
    pub published: Option<String>,
    /// Seconds.
    pub duration: Option<f64>,
    pub linked_time: Option<u64>,
    pub language: Option<String>,
    pub source: Source,
    pub segments: Vec<Segment>,
}
