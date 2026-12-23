//! The transcript model and text processing.

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    /// Seconds from the start of the original video.
    pub start: f64,
    pub end: f64,
    /// Text as the source provided it.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Chapter {
    pub title: String,
    /// Seconds from the start of the original video.
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Paragraph {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// All segments as one paragraph.
pub fn paragraphs(segments: &[Segment]) -> Vec<Paragraph> {
    let (Some(first), Some(last)) = (segments.first(), segments.last()) else {
        return Vec::new();
    };
    let texts: Vec<&str> = segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect();
    vec![Paragraph {
        start: first.start,
        end: last.end,
        text: texts.join(" "),
    }]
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
    pub chapters: Vec<Chapter>,
    pub segments: Vec<Segment>,
}
