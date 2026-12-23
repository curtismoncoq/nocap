//! Which audio track is meant, and which caption tracks transcribe its speech.

use super::info::{self, Track, TrackKind};
use super::{
    Metadata, automatic_track, automatic_tracks, captions_withheld, human_track, is_track_code,
    no_captions, original_language, primary, spoken,
};
use crate::{Error, ErrorCode};

/// What the user asked for; by default the original speech.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Languages {
    /// Language of the captions, or of the speech when transcribing.
    pub captions: Option<String>,
    /// Audio track to take the speech from.
    pub audio: Option<String>,
}

/// Caption tracks to read, the first that has text winning.
pub(super) struct Plan {
    pub candidates: Vec<Candidate>,
    /// Why there are no captions, should none of them have text.
    pub exhausted: Error,
}

pub(super) struct Candidate {
    /// The `id` is the one `--info` prints.
    pub track: Track,
    /// yt-dlp's name for the track.
    pub key: String,
    /// What to call the language of its text.
    pub language: String,
}

/// Whether `code` answers a request: the same code, or the same language when
/// either of the two names no variant.
fn matches(code: &str, request: &str) -> bool {
    let bare = |code: &str| code.eq_ignore_ascii_case(&primary(code));
    code.eq_ignore_ascii_case(request)
        || (primary(code) == primary(request) && (bare(code) || bare(request)))
}

/// The requested audio track, or else the original one if it can be told.
pub(super) fn audio(
    tracks: Vec<Track>,
    original: Option<&str>,
    requested: Option<&str>,
) -> Result<Option<Track>, Error> {
    let Some(request) = requested else {
        let marked = tracks.iter().find(|t| t.kind == TrackKind::Original);
        let spoken = || {
            let original = original?;
            tracks
                .iter()
                .filter(|t| t.kind == TrackKind::Unknown)
                .filter(|t| {
                    t.id.as_deref()
                        .is_some_and(|id| primary(id) == primary(original))
                })
                .max_by_key(|t| t.id.as_deref() == Some(original))
        };
        return Ok(marked.or_else(spoken).cloned());
    };

    let exact = tracks.iter().find(|t| {
        t.id.as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case(request))
    });
    if let Some(track) = exact {
        return Ok(Some(track.clone()));
    }
    let found: Vec<&Track> = tracks
        .iter()
        .filter(|t| t.kind != TrackKind::AudioDescription)
        .filter(|t| {
            // A video's one unlabelled track speaks the video's language.
            let language = match t.kind {
                TrackKind::Original => t.language.as_deref().or(original),
                _ => t.language.as_deref(),
            };
            language.is_some_and(|code| matches(code, request))
        })
        .collect();
    let original = found.iter().find(|t| t.kind == TrackKind::Original);
    match (original, &found[..]) {
        (Some(track), _) | (None, [track]) => Ok(Some((*track).clone())),
        (None, []) => Err(unavailable(
            format!("this video has no {request} audio track"),
            available("audio", &tracks),
        )),
        (None, _) => Err(unavailable(
            format!("several audio tracks match {request}"),
            available("audio", found),
        )),
    }
}

/// `audio` is what [`audio`] selected; `withheld` says captions were left out
/// for lack of a PO token.
pub(super) fn captions(
    metadata: &Metadata,
    tracks: &[Track],
    audio: Option<&Track>,
    requested: Option<&str>,
    withheld: bool,
) -> Result<Plan, Error> {
    let recognised = automatic_tracks(metadata);
    let language = metadata.language.as_deref();
    let dub = audio.filter(|track| match track.kind {
        TrackKind::Original => false,
        // Unmarked tracks: the one in the video's language is the original.
        TrackKind::Unknown => track
            .language
            .as_deref()
            .zip(language)
            .is_none_or(|(a, b)| primary(a) != primary(b)),
        _ => true,
    });
    if let Some(dub) = dub {
        return dubbed(dub, tracks, language, &recognised, requested);
    }
    match requested {
        Some(request) => in_language(metadata, &recognised, request, withheld),
        None => original(metadata, &recognised),
    }
}

/// Human captions in the original language, then recognised speech.
fn original(metadata: &Metadata, recognised: &[&str]) -> Result<Plan, Error> {
    let original = original_language(metadata, recognised)?;
    let mut candidates = Vec::new();
    match human_track(metadata, original) {
        Ok(code) => candidates.push(candidate(TrackKind::Manual, code)),
        Err(error) if error.code == ErrorCode::NoCaptions => {}
        Err(error) => return Err(error),
    }
    if let Some(key) = original.and_then(|original| automatic_track(recognised, original)) {
        candidates.push(candidate(TrackKind::Automatic, key.to_owned()));
    }
    Ok(Plan {
        candidates,
        exhausted: no_captions(),
    })
}

/// Human captions, then recognised speech, then a translation asked for by its
/// exact code.
fn in_language(
    metadata: &Metadata,
    recognised: &[&str],
    request: &str,
    withheld: bool,
) -> Result<Plan, Error> {
    let original = original_language(metadata, recognised).ok().flatten();
    let listed = info::caption_tracks(metadata, original);
    let mut found: Vec<(&str, &Track)> = listed
        .iter()
        .filter_map(|track| Some((track.id.as_deref()?, track)))
        .filter(|(id, track)| match track.kind {
            TrackKind::MachineTranslation => id.eq_ignore_ascii_case(request),
            _ => matches(id, request),
        })
        .collect();
    found.sort_by_key(|(id, track)| {
        (
            track.kind,
            !id.eq_ignore_ascii_case(request),
            Some(*id) != original,
        )
    });
    let candidates: Vec<Candidate> = found
        .into_iter()
        .filter_map(|(id, track)| match track.kind {
            TrackKind::Manual => Some(candidate(track.kind, id.to_owned())),
            TrackKind::Automatic => {
                automatic_track(recognised, id).map(|key| candidate(track.kind, key.to_owned()))
            }
            _ => Some(Candidate {
                // Marked as BCP 47 marks transformed text (RFC 6497).
                language: format!("{id}-t-{}", translated_from(metadata, id)),
                ..candidate(track.kind, id.to_owned())
            }),
        })
        .collect();
    if candidates.is_empty() {
        return Err(if withheld {
            captions_withheld()
        } else {
            unavailable(
                format!("this video has no {request} captions"),
                available("captions", &listed),
            )
        });
    }
    Ok(Plan {
        candidates,
        exhausted: Error::new(
            ErrorCode::NoCaptions,
            format!("the {request} captions have no text"),
            "Run `nocap --info` for other caption languages.",
        ),
    })
}

/// Only speech recognised in a dub is a transcript of it. Subtitles and
/// translations in its language render the original speech in other words.
fn dubbed(
    dub: &Track,
    tracks: &[Track],
    language: Option<&str>,
    recognised: &[&str],
    requested: Option<&str>,
) -> Result<Plan, Error> {
    let name = dub.language.as_deref().unwrap_or("unnamed");
    if let Some(request) = requested.filter(|request| !matches(name, request)) {
        return Err(unavailable(
            format!("{request} captions are not a transcript of the {name} audio track"),
            "Drop `--audio-lang` to read them, or `--lang` to read the track's own speech."
                .to_owned(),
        ));
    }
    let marked = tracks
        .iter()
        .find(|t| t.kind == TrackKind::Original)
        .and_then(|t| t.language.as_deref());
    // Speech recognised in the original's language was recognised in it.
    let own = dub.kind != TrackKind::AudioDescription
        && [language, marked]
            .into_iter()
            .flatten()
            .all(|original| primary(original) != primary(name));
    let candidates = own
        .then(|| automatic_track(recognised, name))
        .flatten()
        .map(|key| candidate(TrackKind::Automatic, key.to_owned()));
    let missing = || {
        Error::new(
            ErrorCode::NoCaptions,
            format!("the {name} audio track has no captions of its own speech"),
            "Drop `--audio-lang` for the original captions. \
             Transcribing YouTube audio is not supported yet.",
        )
    };
    match candidates {
        Some(candidate) => Ok(Plan {
            candidates: vec![candidate],
            exhausted: missing(),
        }),
        None => Err(missing()),
    }
}

fn candidate(kind: TrackKind, key: String) -> Candidate {
    let id = spoken(&key).to_owned();
    Candidate {
        track: Track {
            id: Some(id.clone()),
            language: Some(id.clone()),
            kind,
        },
        language: id,
        key,
    }
}

/// The language a translated track was made from, as its link says.
fn translated_from(metadata: &Metadata, key: &str) -> String {
    metadata
        .automatic_captions
        .iter()
        .flatten()
        .filter(|(code, _)| *code == key)
        .flat_map(|(_, formats)| formats)
        .filter_map(|format| url::Url::parse(format.url.as_deref()?).ok())
        .find_map(|url| {
            url.query_pairs()
                .find(|(name, code)| name == "lang" && is_track_code(code))
                .map(|(_, code)| code.into_owned())
        })
        .unwrap_or_else(|| "und".to_owned())
}

fn unavailable(message: String, hint: String) -> Error {
    Error::new(ErrorCode::LanguageUnavailable, message, hint)
}

/// The IDs there are to choose from, by type. Translations are only counted
/// and long lists cut, as either can run into the hundreds.
fn available<'a>(what: &str, tracks: impl IntoIterator<Item = &'a Track>) -> String {
    const SHOWN: usize = 20;
    let tracks: Vec<&Track> = tracks.into_iter().collect();
    let groups: Vec<String> = tracks
        .chunk_by(|a, b| a.kind == b.kind)
        .map(|group| {
            let listed = if group[0].kind == TrackKind::MachineTranslation {
                format!("{} languages, listed by `--info --json`", group.len())
            } else {
                // Audio languages are untrusted text.
                let ids: Vec<String> = group
                    .iter()
                    .take(SHOWN)
                    .map(|track| {
                        let id = track.id.as_deref().unwrap_or("unnamed");
                        id.chars().filter(|c| !c.is_control()).collect()
                    })
                    .collect();
                match group.len().checked_sub(SHOWN) {
                    Some(more @ 1..) => format!("{} and {more} more", ids.join(", ")),
                    _ => ids.join(", "),
                }
            };
            format!("{}: {listed}", group[0].kind.as_str())
        })
        .collect();
    if groups.is_empty() {
        format!("No {what} tracks are listed for this video.")
    } else {
        format!("Available {what}: {}.", groups.join("; "))
    }
}
