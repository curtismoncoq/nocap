//! Rendering results and failures.

use std::fmt::Write;

use crate::Error;
use crate::transcript::{Transcript, paragraphs};

pub fn markdown(transcript: &Transcript, raw: bool, timestamps: bool) -> String {
    let mut out = String::new();
    let title = transcript.title.as_deref().unwrap_or(&transcript.video_id);
    let _ = writeln!(out, "# {}\n", one_line(title));

    let fields = [
        ("Channel", transcript.channel.as_deref().map(one_line)),
        ("Published", transcript.published.clone()),
        ("Duration", transcript.duration.map(|s| clock(s as u64))),
        ("Language", transcript.language.clone()),
        ("Source", Some(transcript.source.as_str().to_owned())),
        ("URL", Some(transcript.url.clone())),
        ("Linked time", transcript.linked_time.map(clock)),
    ];
    for (name, value) in fields {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            let _ = writeln!(out, "- {name}: {value}");
        }
    }

    let _ = writeln!(out, "\n## Transcript");
    let timed = |start: f64, text: String| {
        if timestamps {
            format!("[{}] {text}", clock(start as u64))
        } else {
            text
        }
    };
    let text = if raw {
        let segments: Vec<String> = transcript
            .raw_segments
            .iter()
            .map(|segment| timed(segment.start, printable(&segment.text)))
            .collect();
        segments.join("\n")
    } else {
        let paragraphs: Vec<String> = paragraphs(&transcript.segments)
            .into_iter()
            .map(|paragraph| timed(paragraph.start, one_line(&paragraph.text)))
            .collect();
        paragraphs.join("\n\n")
    };
    let _ = writeln!(out, "\n{text}");
    out
}

pub fn error(error: &Error) -> String {
    format!(
        "error[{}]: {}\nhint: {}\n",
        error.code.as_str(),
        error.message,
        error.hint
    )
}

/// Metadata and captions are untrusted: collapse whitespace so they cannot
/// forge lines of output, and drop control characters such as terminal escapes.
fn one_line(text: &str) -> String {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| word.chars().filter(|c| !c.is_control()).collect())
        .collect();
    words.join(" ")
}

/// Original text keeps its spacing and lines, but no terminal escapes.
fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}
