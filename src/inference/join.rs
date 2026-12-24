//! Joining the results of chunks that overlap, without losing or repeating
//! words.
//!
//! Both chunks heard the overlap. The same words are found in both, by text
//! and by time, and the transcript switches from one chunk to the other at one
//! of them. So a word cut off at a chunk's edge is taken from the chunk that
//! heard all of it, and a word the speaker repeated stays repeated: the two
//! repetitions are at different times.

use std::collections::BTreeMap;

use super::{Output, Piece, Recognition, locate, segments};

/// How far apart, in seconds, two chunks may time the same word.
const TOLERANCE: f64 = 1.0;
/// The same for words whose time is only estimated from their piece.
const ROUGH_TOLERANCE: f64 = 5.0;

/// The results of successive chunks of one recording.
#[derive(Default)]
pub struct Joined {
    pieces: Vec<Piece>,
    /// Where the last chunk with speech ended.
    end: f64,
    /// Characters of text by detected language.
    languages: BTreeMap<String, usize>,
}

/// A word of a piece, or one character where there are no spaces.
struct Token {
    piece: usize,
    /// Byte offset in the piece's text.
    at: usize,
    start: f64,
    end: f64,
    /// Lowercase letters and digits.
    key: String,
    /// Timed by the engine rather than estimated.
    exact: bool,
}

impl Token {
    fn middle(&self) -> f64 {
        (self.start + self.end) / 2.0
    }
}

impl Joined {
    /// `output` is of the audio from `start` to `end`, in seconds of the
    /// recording. Chunks come in order.
    pub fn add(&mut self, mut output: Output, start: f64, end: f64) {
        if output.pieces.is_empty() {
            return;
        }
        for piece in &mut output.pieces {
            let words = piece.words.iter_mut();
            for segment in words.chain([&mut piece.segment]) {
                segment.start += start;
                segment.end += start;
            }
        }
        if let Some(language) = output.language {
            let pieces = output.pieces.iter();
            let chars: usize = pieces.map(|p| p.segment.text.chars().count()).sum();
            *self.languages.entry(language).or_default() += chars;
        }
        if start < self.end {
            reconcile(&mut self.pieces, &mut output.pieces, start, self.end);
        }
        self.pieces.append(&mut output.pieces);
        self.end = end;
    }

    /// The language is the one most of the text was detected as.
    pub fn finish(self) -> Recognition {
        Recognition {
            language: self
                .languages
                .into_iter()
                .max_by_key(|&(_, chars)| chars)
                .map(|(language, _)| language),
            segments: segments(self.pieces),
        }
    }
}

/// Removes from `left` and `right` what the other one says between `from` and
/// `to`, the audio they share.
fn reconcile(left: &mut Vec<Piece>, right: &mut Vec<Piece>, from: f64, to: f64) {
    // Only the end of `left` can reach into the shared audio.
    let first = left
        .iter()
        .rposition(|piece| piece.segment.end <= from - ROUGH_TOLERANCE)
        .map_or(0, |index| index + 1);
    let mut tail = left.split_off(first);
    let (ours, theirs) = (tokens(&tail), tokens(right));
    let middle = (from + to) / 2.0;
    let (keep, skip) = match seam(&ours, &theirs, middle) {
        Some((ours, theirs)) => (ours + 1, theirs + 1),
        // Nothing matches. Unless only one side heard anything there, each
        // gets one half.
        None if ours.iter().any(|t| t.middle() >= from)
            && theirs.iter().any(|t| t.middle() < to) =>
        {
            (
                ours.partition_point(|t| t.middle() < middle),
                theirs.partition_point(|t| t.middle() < middle),
            )
        }
        None => (ours.len(), 0),
    };
    truncate(&mut tail, &ours, keep);
    advance(right, &theirs, skip);
    left.append(&mut tail);
}

/// The word, as its index on each side, to switch sides at: the one nearest
/// `middle` in the longest and closest-timed run of words both sides have.
fn seam(ours: &[Token], theirs: &[Token], middle: f64) -> Option<(usize, usize)> {
    // The score and length of the matching run ending at each pair.
    let mut previous = vec![(0.0, 0usize); theirs.len() + 1];
    let mut best: Option<(f64, usize, usize, usize)> = None;
    for (i, ours) in ours.iter().enumerate() {
        let mut current = vec![(0.0, 0); theirs.len() + 1];
        for (j, theirs) in theirs.iter().enumerate() {
            let exact = ours.exact && theirs.exact;
            let tolerance = if exact { TOLERANCE } else { ROUGH_TOLERANCE };
            let apart = (ours.middle() - theirs.middle()).abs();
            if ours.key != theirs.key || apart > tolerance {
                continue;
            }
            let (score, length) = previous[j];
            let (score, length) = (score + 1.0 - apart / tolerance, length + 1);
            current[j + 1] = (score, length);
            // One estimated time is too little to tell a common word apart.
            if (exact || length > 1) && best.is_none_or(|(most, ..)| score > most) {
                best = Some((score, length, i, j));
            }
        }
        previous = current;
    }
    let (_, length, i, j) = best?;
    (0..length)
        .map(|back| (i - back, j - back))
        .min_by(|&(a, _), &(b, _)| {
            let distance = |index: usize| (ours[index].middle() - middle).abs();
            distance(a).total_cmp(&distance(b))
        })
}

fn tokens(pieces: &[Piece]) -> Vec<Token> {
    let mut tokens = Vec::new();
    for (index, piece) in pieces.iter().enumerate() {
        let text = &piece.segment.text;
        match locate(text, &piece.words) {
            Some(words) => tokens.extend(words.into_iter().map(|(at, word)| Token {
                piece: index,
                at,
                start: word.start,
                end: word.end,
                key: key(&word.text),
                exact: true,
            })),
            None => estimate(index, piece, &mut tokens),
        }
    }
    // Punctuation on its own stays with the word before it.
    tokens.retain(|token| !token.key.is_empty());
    tokens
}

/// Tokens timed as if the piece were spoken at an even pace.
fn estimate(index: usize, piece: &Piece, tokens: &mut Vec<Token>) {
    let segment = &piece.segment;
    // Chinese and Japanese are written without spaces.
    let alone = |c: char| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}');
    let chars: Vec<(usize, char)> = segment.text.char_indices().collect();
    let pace = (segment.end - segment.start) / chars.len().max(1) as f64;
    let time = |position: usize| segment.start + pace * position as f64;
    let mut began = None;
    for position in 0..=chars.len() {
        let next = chars.get(position).map(|&(_, c)| c);
        let breaks = next.is_none_or(|c| c.is_whitespace() || alone(c))
            || position > 0 && alone(chars[position - 1].1);
        if breaks && let Some(first) = began.take() {
            let (at, _): (usize, char) = chars[first];
            let to = chars
                .get(position)
                .map_or(segment.text.len(), |&(to, _)| to);
            tokens.push(Token {
                piece: index,
                at,
                start: time(first),
                end: time(position),
                key: key(&segment.text[at..to]),
                exact: false,
            });
        }
        if began.is_none() && next.is_some_and(|c| !c.is_whitespace()) {
            began = Some(position);
        }
    }
}

fn key(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Keeps what comes before the token at `keep`.
fn truncate(pieces: &mut Vec<Piece>, tokens: &[Token], keep: usize) {
    let Some(dropped) = tokens.get(keep) else {
        return;
    };
    pieces.truncate(dropped.piece + 1);
    match keep.checked_sub(1).map(|last| &tokens[last]) {
        Some(last) if last.piece == dropped.piece => {
            let piece = &mut pieces[dropped.piece];
            let text = piece.segment.text[..dropped.at].trim_end().len();
            piece.segment.text.truncate(text);
            piece.segment.end = last.end;
            piece.words.retain(|word| word.start < dropped.start);
        }
        _ => {
            pieces.pop();
        }
    }
}

/// Keeps the token at `skip` and what follows it.
fn advance(pieces: &mut Vec<Piece>, tokens: &[Token], skip: usize) {
    let Some(last) = skip.checked_sub(1).map(|index| &tokens[index]) else {
        return;
    };
    match tokens.get(skip) {
        Some(first) => {
            if last.piece == first.piece {
                let piece = &mut pieces[first.piece];
                piece.segment.text.drain(..first.at);
                piece.segment.start = first.start;
                piece.words.retain(|word| word.start >= first.start);
            }
            pieces.drain(..first.piece);
        }
        None => {
            pieces.drain(..=last.piece);
        }
    }
}
