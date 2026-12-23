//! Rendering results and failures.

use std::fmt::Write;

use crate::Error;
use crate::transcript::{Transcript, paragraphs};

pub fn markdown(transcript: &Transcript, timestamps: bool) -> String {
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
    for paragraph in paragraphs(&transcript.segments) {
        let text = one_line(&paragraph.text);
        if timestamps {
            let _ = writeln!(out, "\n[{}] {text}", clock(paragraph.start as u64));
        } else {
            let _ = writeln!(out, "\n{text}");
        }
    }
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

fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}
