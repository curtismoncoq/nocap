//! Rendering results and failures.

use std::fmt::Write;

use crate::Error;
use crate::section::{Section, Window};
use crate::transcript::{Chapter, Segment, Transcript, paragraphs};
use crate::youtube::{Info, Track, TrackKind};

/// `raw` says the section holds original caption text.
pub fn markdown(
    transcript: &Transcript,
    window: Window,
    section: &Section,
    raw: bool,
    timestamps: bool,
) -> String {
    let title = transcript
        .title
        .as_deref()
        .or(transcript.video_id.as_deref())
        .unwrap_or_default();
    let fields = [
        ("Channel", transcript.channel.clone()),
        ("Published", transcript.published.clone()),
        ("Duration", transcript.duration.map(|s| clock(s as u64))),
        ("Language", language(transcript)),
        ("Source", Some(transcript.source.as_str().to_owned())),
        ("Model", transcript.model.clone()),
        ("URL", transcript.url.clone()),
        ("Linked time", transcript.linked_time.map(clock)),
    ];
    let mut out = header(title, fields);

    let timed = |start: f64, text: String| {
        if timestamps {
            format!("[{}] {text}", clock(start as u64))
        } else {
            text
        }
    };
    // Text running into the window belongs to the chapter the window opens in.
    let chapter = |segment: &Segment| {
        let at = segment.start.max(window.start);
        transcript.chapters.iter().rposition(|c| c.start <= at)
    };
    for group in section.segments.chunk_by(|a, b| chapter(a) == chapter(b)) {
        let heading = match chapter(&group[0]) {
            Some(index) => match one_line(&transcript.chapters[index].title) {
                title if title.is_empty() => format!("Chapter {}", index + 1),
                title => title,
            },
            None => "Transcript".to_owned(),
        };
        let text = if raw {
            let segments: Vec<String> = group
                .iter()
                .map(|segment| timed(segment.start, printable(&segment.text)))
                .collect();
            segments.join("\n")
        } else {
            let paragraphs: Vec<String> = paragraphs(group)
                .into_iter()
                .map(|paragraph| timed(paragraph.start, one_line(&paragraph.text)))
                .collect();
            paragraphs.join("\n\n")
        };
        let _ = writeln!(out, "\n## {heading}\n\n{text}");
    }
    // Only a recording can have none: captions without text are an error.
    if section.segments.is_empty() {
        out.push_str("\n## Transcript\n\nNo speech was detected.\n");
    }
    if let Some(start) = section.continuation_time {
        let end = if window.end.is_finite() {
            format!(" --end {}", window.end)
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "\n> Truncated by --max-chars. Continue with `--start {start}{end}`, keeping options such as --lang, --raw and --max-chars."
        );
    }
    out
}

/// A translation says so, lest it pass for what was spoken.
fn language(transcript: &Transcript) -> Option<String> {
    let language = transcript.language.as_deref()?;
    let translated = transcript
        .caption_track
        .as_ref()
        .is_some_and(|track| track.kind == TrackKind::MachineTranslation);
    Some(match language.split_once("-t-") {
        Some((_, from)) if translated => {
            format!("{language} (machine translation from {from})")
        }
        _ => language.to_owned(),
    })
}

pub fn info(info: &Info) -> String {
    let mut out = chapters(info);
    let _ = writeln!(out, "\n## Caption tracks\n");
    if info.captions_withheld {
        out.push_str("YouTube withheld captions that need a PO token, so some may be missing.\n");
    }
    tracks(&mut out, &info.caption_tracks);
    let _ = writeln!(out, "\n## Audio tracks\n");
    tracks(&mut out, &info.audio_tracks);
    out
}

pub fn chapters(info: &Info) -> String {
    let title = info.title.as_deref().unwrap_or(&info.video_id);
    let fields = [
        ("Channel", info.channel.clone()),
        ("Published", info.published.clone()),
        ("Duration", info.duration.map(|s| clock(s as u64))),
        ("Language", info.language.clone()),
        ("URL", Some(info.url.clone())),
        ("Linked time", info.linked_time.map(clock)),
    ];
    let mut out = header(title, fields);
    let _ = writeln!(out, "\n## Chapters\n");
    if info.chapters.is_empty() {
        out.push_str("None.\n");
    }
    for (number, Chapter { title, start, end }) in (1..).zip(&info.chapters) {
        let _ = writeln!(
            out,
            "{number}. {}-{} {}",
            clock(*start as u64),
            clock(*end as u64),
            one_line(title)
        );
    }
    out
}

/// One line per type. Machine translations can number in the hundreds, so
/// they are only counted.
fn tracks(out: &mut String, tracks: &[Track]) {
    if tracks.is_empty() {
        out.push_str("None.\n");
    }
    for group in tracks.chunk_by(|a, b| a.kind == b.kind) {
        let kind = group[0].kind;
        let listed = if kind == TrackKind::MachineTranslation {
            format!("{} languages, listed by `--info --json`", group.len())
        } else {
            let ids: Vec<String> = group
                .iter()
                .map(|track| one_line(track.id.as_deref().unwrap_or("unnamed")))
                .collect();
            ids.join(", ")
        };
        let _ = writeln!(out, "- {}: {listed}", kind.as_str());
    }
}

/// The title and whichever metadata is known.
fn header<const N: usize>(title: &str, fields: [(&str, Option<String>); N]) -> String {
    let mut out = format!("# {}\n\n", one_line(title));
    for (name, value) in fields {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            let _ = writeln!(out, "- {name}: {}", one_line(&value));
        }
    }
    out
}

/// Messages can quote untrusted metadata.
pub fn error(error: &Error) -> String {
    format!(
        "error[{}]: {}\nhint: {}\n",
        error.code.as_str(),
        printable(&error.message),
        printable(&error.hint)
    )
}

/// Metadata and captions are untrusted: collapse whitespace so they cannot
/// forge lines of output, and drop control characters such as terminal escapes.
pub(crate) fn one_line(text: &str) -> String {
    let words: Vec<String> = without_escapes(text)
        .split_whitespace()
        .map(|word| word.chars().filter(|c| !c.is_control()).collect())
        .collect();
    words.join(" ")
}

/// Without whole terminal escape sequences, so that dropping control
/// characters afterwards leaves none of their parameters behind.
fn without_escapes(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        // The second character of `ESC x`, also spelled as one C1 character.
        let introducer = match c {
            '\u{1b}' => chars.next(),
            '\u{9b}' => Some('['),
            '\u{9d}' => Some(']'),
            _ => {
                out.push(c);
                continue;
            }
        };
        match introducer {
            // A control sequence ends at its first letter or symbol.
            Some('[') => {
                chars.find(|c| matches!(c, '@'..='~'));
            }
            // An operating system command ends at BEL or ST.
            Some(']') => {
                let end = chars.find(|c| matches!(c, '\u{7}' | '\u{1b}' | '\u{9c}'));
                if end == Some('\u{1b}') {
                    chars.next();
                }
            }
            _ => {}
        }
    }
    out
}

/// Original text keeps its spacing and lines, but no terminal escapes.
fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

pub(crate) fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}
