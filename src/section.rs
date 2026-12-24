//! Narrowing a complete transcript: a time window, then a character limit.
//! These steps only choose from what was retrieved.

use unicode_segmentation::UnicodeSegmentation;

use crate::transcript::{Chapter, Segment};
use crate::{Error, ErrorCode};

/// What the caller asked to see.
#[derive(Debug, Clone, Copy, Default)]
pub struct Selection {
    /// Seconds, see [`parse_time`].
    pub start: Option<f64>,
    pub end: Option<f64>,
    /// Numbered from 1. Stands in for `start`, `end` and `from_url_time`.
    pub chapter: Option<usize>,
    pub from_url_time: bool,
    /// Characters of transcript text.
    pub max_chars: Option<usize>,
}

/// Seconds of the original video, start inclusive and end exclusive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub start: f64,
    /// Infinite when open.
    pub end: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    /// With their original times. A segment longer than the limit is split
    /// into pieces that keep them.
    pub segments: Vec<Segment>,
    pub truncated: bool,
    /// The `start` that returns what was left out.
    pub continuation_time: Option<f64>,
}

impl Window {
    /// Speech running into the window counts, even if it began before.
    pub(crate) fn overlaps(&self, segment: &Segment) -> bool {
        segment.start < self.end && (segment.start >= self.start || segment.end > self.start)
    }
}

impl Selection {
    /// What can be rejected before anything is retrieved.
    pub fn check(&self, linked_time: Option<u64>) -> Result<(), Error> {
        if self.from_url_time && linked_time.is_none() {
            return Err(invalid(
                "the link has no time to start from",
                "Leave out --from-url-time, or pass --start.",
            ));
        }
        if self.chapter.is_none() {
            self.window(&[], linked_time)?;
        }
        Ok(())
    }

    pub fn window(&self, chapters: &[Chapter], linked_time: Option<u64>) -> Result<Window, Error> {
        if let Some(number) = self.chapter {
            let chapter = number
                .checked_sub(1)
                .and_then(|index| chapters.get(index))
                .ok_or_else(|| {
                    let message = match chapters.len() {
                        0 => "this video has no chapters".to_owned(),
                        count => format!("there is no chapter {number}; the video has {count}"),
                    };
                    invalid(message, "Run with --chapters to list them.")
                })?;
            return Ok(Window {
                start: chapter.start,
                end: chapter.end,
            });
        }
        let linked = linked_time.filter(|_| self.from_url_time);
        let window = Window {
            start: self.start.or(linked.map(|s| s as f64)).unwrap_or(0.0),
            end: self.end.unwrap_or(f64::INFINITY),
        };
        if window.end <= window.start {
            return Err(invalid(
                "the selection ends before it starts",
                "Pass an --end later than the start.",
            ));
        }
        Ok(window)
    }
}

/// Seconds, `MM:SS` or `HH:MM:SS`; the seconds may have decimals.
pub fn parse_time(time: &str) -> Result<f64, String> {
    let error = || "expected seconds, MM:SS or HH:MM:SS".to_owned();
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<&str> = time.split(':').collect();
    if parts.len() > 3 {
        return Err(error());
    }
    let mut total = 0.0;
    for (index, part) in parts.iter().enumerate() {
        let (whole, fraction) = part.split_once('.').unwrap_or((part, "0"));
        let last = index + 1 == parts.len();
        if !digits(whole) || !digits(fraction) || (!last && part.contains('.')) {
            return Err(error());
        }
        let value: f64 = part.parse().map_err(|_| error())?;
        if index > 0 && value >= 60.0 {
            return Err(error());
        }
        total = total * 60.0 + value;
    }
    total.is_finite().then_some(total).ok_or_else(error)
}

/// Segments that start together, which one start time cannot tell apart.
struct Unit<'a> {
    start: f64,
    end: f64,
    chars: usize,
    segments: Vec<&'a Segment>,
}

/// The segments overlapping the window, as many as fit in `max_chars`.
///
/// A page ends between segments, and the next one starts where the first
/// omitted segment does. Earlier segments still running then are repeated if
/// they fit beside it; a window that starts anywhere else is a new request, of
/// which nothing is left out: if several segments run into it and don't fit,
/// the next page starts before it. A segment longer than the limit is split, and its
/// continuation time lies proportionally far into it: a position, not a
/// claim about when a word was said.
pub fn cut(
    segments: &[Segment],
    window: Window,
    max_chars: Option<usize>,
) -> Result<Section, Error> {
    let max = max_chars.unwrap_or(usize::MAX);
    let units = units(segments);
    let inside = units.partition_point(|unit| unit.start < window.end);
    let first_new = units[..inside].partition_point(|unit| unit.start < window.start);
    // Where a split unit's text is spread for continuation times.
    let span = |index: usize| {
        let unit: &Unit = &units[index];
        let next = units.get(index + 1).map_or(f64::INFINITY, |u| u.start);
        let mut limit = next.min(window.end);
        if unit.end > unit.start {
            limit = limit.min(unit.end);
        }
        if !limit.is_finite() {
            limit = unit.start + 1.0;
        }
        limit - unit.start
    };

    // Characters of the first unit that an earlier page already showed.
    let mut skip = 0;
    let mut page: Vec<usize> = Vec::new();
    let resumed = first_new.checked_sub(1).filter(|&index| {
        units[index].chars > max && window.start < units[index].start + span(index)
    });
    if let Some(index) = resumed {
        let unit = &units[index];
        let fraction = (window.start - unit.start) / span(index);
        skip = (fraction * unit.chars as f64).round() as usize;
        page.push(index);
    } else {
        page.extend((0..first_new).filter(|&index| {
            let unit = &units[index];
            unit.segments.iter().any(|s| s.end > window.start)
        }));
        // Repeated text must not crowd out new text.
        let new = units[first_new..inside]
            .first()
            .filter(|unit| unit.start == window.start)
            .map(|unit| unit.chars);
        if let Some(new) = new {
            let mut repeated: usize = page.iter().map(|&index| units[index].chars).sum();
            while !page.is_empty() && repeated.saturating_add(new) > max {
                repeated -= units[page.remove(0)].chars;
            }
        }
    }
    page.extend(first_new..inside);

    let mut out = Vec::new();
    let mut used = 0;
    let mut continuation_time = None;
    for (position, &index) in page.iter().enumerate() {
        let unit = &units[index];
        let skip = if position == 0 { skip } else { 0 };
        let whole = skip == 0 && unit.chars <= max.saturating_sub(used);
        if whole {
            used += unit.chars;
            out.extend(
                unit.segments
                    .iter()
                    .filter(|s| s.start >= window.start || s.end > window.start)
                    .map(|&s| s.clone()),
            );
        } else if position == 0 {
            let (pieces, taken, more) = split(unit, skip, max);
            used = taken.1;
            out.extend(pieces);
            if more {
                let fraction = taken.0 as f64 / unit.chars as f64;
                continuation_time = Some(unit.start + span(index) * fraction);
                break;
            }
        } else {
            continuation_time = Some(unit.start);
            break;
        }
    }

    if out.is_empty() {
        return Err(invalid(
            "the selection contains no transcript text",
            "Choose a time range within the video's speech.",
        ));
    }
    Ok(Section {
        segments: out,
        truncated: continuation_time.is_some(),
        continuation_time,
    })
}

fn units(segments: &[Segment]) -> Vec<Unit<'_>> {
    let mut sorted: Vec<&Segment> = segments.iter().collect();
    sorted.sort_by(|a, b| a.start.total_cmp(&b.start));
    sorted
        .chunk_by(|a, b| a.start == b.start)
        .map(|group| Unit {
            start: group[0].start,
            end: group.iter().fold(group[0].start, |end, s| end.max(s.end)),
            chars: group.iter().map(|s| s.text.chars().count()).sum(),
            segments: group.to_vec(),
        })
        .collect()
}

/// Up to `max` characters of a unit after the first `skip`, cut only between
/// grapheme clusters. One longer than `max` is returned whole, to advance.
/// Also returns (the position reached, characters taken) and whether text is
/// left over.
fn split(unit: &Unit, skip: usize, max: usize) -> (Vec<Segment>, (usize, usize), bool) {
    let graphemes: Vec<(usize, &str)> = unit
        .segments
        .iter()
        .enumerate()
        .flat_map(|(index, s)| s.text.graphemes(true).map(move |g| (index, g)))
        .collect();
    let mut pieces: Vec<(usize, String)> = Vec::new();
    let (mut position, mut taken) = (0, 0);
    for (number, &(index, grapheme)) in graphemes.iter().enumerate() {
        let length = grapheme.chars().count();
        // A position past the last character still returns that character.
        if position < skip && number + 1 < graphemes.len() {
            position += length;
            continue;
        }
        if taken > 0 && taken + length > max {
            return (rebuild(unit, pieces), (position, taken), true);
        }
        match pieces.last_mut() {
            Some((last, text)) if *last == index => text.push_str(grapheme),
            _ => pieces.push((index, grapheme.to_owned())),
        }
        position += length;
        taken += length;
    }
    (rebuild(unit, pieces), (position, taken), false)
}

fn rebuild(unit: &Unit, pieces: Vec<(usize, String)>) -> Vec<Segment> {
    pieces
        .into_iter()
        .map(|(index, text)| Segment {
            start: unit.segments[index].start,
            end: unit.segments[index].end,
            text,
        })
        .collect()
}

fn invalid(message: impl Into<String>, hint: &str) -> Error {
    Error::new(ErrorCode::InvalidInput, message, hint)
}
