//! Cleaning caption cues into readable segments without rewording them.

use crate::transcript::Segment;

/// One timed cue as the caption track provided it.
pub struct Cue {
    pub segment: Segment,
    /// When the last word starts, if the track times individual words.
    pub last_word: Option<f64>,
}

/// Seconds allowed for the last word of a word-timed cue to be spoken.
const WORD_LENGTH: f64 = 1.0;

/// Invisible padding in styled captions. Zero-width joiners are not padding:
/// they change how letters and emoji are written.
const ZERO_WIDTH: [char; 3] = ['\u{200b}', '\u{2060}', '\u{feff}'];

/// Decodes entities, normalizes whitespace and reconciles rolling overlap.
///
/// Automatic captions are `rolling`: a line stays on screen while the next one
/// is spoken, so its display time says nothing about when its speech ended.
pub fn normalize(cues: &[Cue], rolling: bool) -> Vec<Segment> {
    let mut segments: Vec<Segment> = Vec::new();
    let mut previous: Option<(Vec<String>, f64)> = None;
    // The cues shown over exactly the same time as the current one.
    let mut layers: Vec<Vec<String>> = Vec::new();
    let mut shown_at = None;
    for cue in cues {
        let Segment { start, end, .. } = cue.segment;
        let lines: Vec<String> = html_escape::decode_html_entities(&cue.segment.text)
            .replace(ZERO_WIDTH, "")
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|line| !line.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        // Styled captions draw a line several times, for example its outline.
        // Speech that is really repeated has times of its own.
        if shown_at != Some((start, end)) {
            shown_at = Some((start, end));
            layers.clear();
        }
        if layers.contains(&lines) {
            continue;
        }
        layers.push(lines.clone());

        let carried = match &previous {
            Some((shown, shown_until)) if start < *shown_until => carried_over(shown, &lines),
            _ => 0,
        };
        if let Some(last) = segments.last_mut()
            && (rolling || carried > 0)
            && start > last.start
        {
            last.end = last.end.min(start);
        }

        segments.push(Segment {
            start,
            end: match cue.last_word {
                Some(last_word) if rolling => end.min(last_word + WORD_LENGTH),
                _ => end,
            },
            text: lines[carried..].join(" "),
        });
        previous = Some((lines, end));
    }
    segments
}

/// How many leading lines of a cue only repeat the lines that scrolled up from
/// the one still on screen. Words are never matched within a line: a speaker
/// repeating themselves looks exactly like that.
fn carried_over(shown: &[String], lines: &[String]) -> usize {
    // The same cue again is a repetition, not a scroll.
    if shown == lines {
        return 0;
    }
    // A scrolled cue adds at least one line of its own.
    (1..lines.len())
        .rev()
        .find(|&count| shown.ends_with(&lines[..count]))
        .unwrap_or(0)
}
