//! What a video offers, from metadata alone: chapters, caption and audio tracks.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{
    Metadata, automatic_track, automatic_tracks, fetch_metadata, is_track_code, iso_date,
    original_language, primary, readable_automatic, spoken,
};
use crate::Error;
use crate::access::{Credentials, Session};
use crate::input::Video;
use crate::transcript::Chapter;

#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub video_id: String,
    pub url: String,
    pub title: Option<String>,
    pub channel: Option<String>,
    /// Publication date as `YYYY-MM-DD`.
    pub published: Option<String>,
    /// Seconds.
    pub duration: Option<f64>,
    pub linked_time: Option<u64>,
    /// The original language, if the video says.
    pub language: Option<String>,
    pub chapters: Vec<Chapter>,
    pub caption_tracks: Vec<Track>,
    /// Captions were left out for lack of a PO token, so a track missing from
    /// `caption_tracks` may still exist.
    pub captions_withheld: bool,
    pub audio_tracks: Vec<Track>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    /// The language code that selects this track.
    pub id: Option<String>,
    pub language: Option<String>,
    #[serde(rename = "type")]
    pub kind: TrackKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Manual,
    Automatic,
    MachineTranslation,
    Original,
    Dubbed,
    AudioDescription,
    /// One of several audio tracks, none of them marked as the original.
    Unknown,
}

impl TrackKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Automatic => "automatic",
            Self::MachineTranslation => "machine_translation",
            Self::Original => "original",
            Self::Dubbed => "dubbed",
            Self::AudioDescription => "audio_description",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Deserialize)]
pub(super) struct RawChapter {
    #[serde(default)]
    title: String,
    start_time: f64,
    end_time: f64,
}

pub(super) fn chapters(raw: Option<Vec<RawChapter>>) -> Vec<Chapter> {
    raw.into_iter()
        .flatten()
        .map(|chapter| Chapter {
            title: chapter.title,
            start: chapter.start_time,
            end: chapter.end_time,
        })
        .collect()
}

#[derive(Deserialize)]
struct Offered {
    formats: Option<Vec<Format>>,
}

#[derive(Deserialize)]
struct Format {
    format_id: Option<String>,
    abr: Option<f64>,
    protocol: Option<String>,
    vcodec: Option<String>,
    acodec: Option<String>,
    language: Option<String>,
    language_preference: Option<i64>,
    format_note: Option<String>,
}

/// The audio tracks in yt-dlp's metadata.
pub(super) fn offered_audio(json: &serde_json::Value) -> Result<Vec<Track>, Error> {
    let offered = Offered::deserialize(json)
        .map_err(|_| super::extraction_failed("yt-dlp returned unreadable metadata"))?;
    Ok(audio_tracks(offered.formats))
}

/// Everything about a video that costs one metadata request.
pub fn inspect(video: &Video, credentials: &Credentials) -> Result<Info, Error> {
    let session = Session::open(credentials)?;
    let url = video.canonical_url();
    let (json, metadata) = fetch_metadata(&session, &url)?;
    let audio_tracks = offered_audio(&json)?;
    // A plain run fails when it cannot tell; inspection just does not say.
    let original = original_language(&metadata, &automatic_tracks(&metadata))
        .ok()
        .flatten();

    Ok(Info {
        video_id: video.id.clone(),
        url,
        language: original.map(str::to_owned),
        caption_tracks: caption_tracks(&metadata, original),
        captions_withheld: session.captions_withheld.get(),
        audio_tracks,
        published: metadata.upload_date.as_deref().and_then(iso_date),
        title: metadata.title,
        channel: metadata.channel.or(metadata.uploader),
        duration: metadata.duration,
        linked_time: video.linked_time,
        chapters: chapters(metadata.chapters),
    })
}

/// Human tracks, then original automatic captions, then machine translations.
/// In the original language, the only automatic track listed is the one a
/// plain run would read.
pub(super) fn caption_tracks(metadata: &Metadata, original: Option<&str>) -> Vec<Track> {
    let track = |code: &str, kind| Track {
        id: Some(code.to_owned()),
        language: Some(code.to_owned()),
        kind,
    };
    let manual = metadata
        .subtitles
        .iter()
        .flat_map(BTreeMap::keys)
        .filter(|code| is_track_code(code))
        .map(|code| track(code, TrackKind::Manual));

    let recognised = automatic_tracks(metadata);
    let chosen = original
        .and_then(|original| automatic_track(&recognised, original))
        .map(spoken);
    let originals: BTreeSet<&str> = recognised
        .into_iter()
        .map(spoken)
        .filter(|code| {
            original.is_none_or(|original| primary(code) != primary(original))
                || chosen == Some(*code)
        })
        .collect();
    let translations: BTreeSet<&str> = readable_automatic(metadata)
        .filter(|(_, translated)| *translated)
        .map(|(code, _)| code)
        .collect();

    manual
        .chain(
            originals
                .into_iter()
                .map(|c| track(c, TrackKind::Automatic)),
        )
        .chain(
            translations
                .into_iter()
                .map(|c| track(c, TrackKind::MachineTranslation)),
        )
        .collect()
}

impl Format {
    fn is_audio_only(&self) -> bool {
        self.vcodec.as_deref() == Some("none") && self.acodec.as_deref() != Some("none")
    }

    fn is_original(&self) -> bool {
        self.language_preference == Some(10) || self.noted("original")
    }

    fn noted(&self, word: &str) -> bool {
        self.format_note
            .as_deref()
            .is_some_and(|note| note.contains(word))
    }

    /// The order to prefer formats of one track in: enough bitrate for speech
    /// recognition, not dynamically compressed, one download rather than
    /// fragments, and then the smallest. Below that bitrate, the largest.
    fn cost(&self) -> (bool, bool, bool, f64) {
        /// Kilobits per second. YouTube's usual low formats are about 50.
        const ADEQUATE: f64 = 40.0;
        let poor = self.abr.is_some_and(|abr| abr < ADEQUATE);
        let compressed = self.noted("DRC")
            || self
                .format_id
                .as_deref()
                .is_some_and(|id| id.ends_with("-drc"));
        let fragmented = self
            .protocol
            .as_deref()
            .is_some_and(|protocol| protocol.starts_with("m3u8"));
        let bitrate = self.abr.unwrap_or(f64::INFINITY);
        (
            poor,
            compressed,
            fragmented,
            if poor { -bitrate } else { bitrate },
        )
    }
}

/// The yt-dlp format to download for one of [`offered_audio`]'s tracks.
pub(super) fn audio_format(json: &serde_json::Value, track: &Track) -> Option<String> {
    let mut formats = Offered::deserialize(json).ok()?.formats.unwrap_or_default();
    // Exactly the track's language: `en` and `en-US` are different tracks.
    formats.retain(|format| {
        format.is_audio_only()
            && format.language == track.id
            // yt-dlp reads the ID as a selection expression.
            && format.format_id.as_deref().is_some_and(is_track_code)
    });
    if track.kind == TrackKind::Original && formats.iter().any(Format::is_original) {
        formats.retain(Format::is_original);
    }
    formats
        .into_iter()
        .min_by(|a, b| {
            let (a, b) = (a.cost(), b.cost());
            (a.0, a.1, a.2)
                .cmp(&(b.0, b.1, b.2))
                .then(a.3.total_cmp(&b.3))
        })?
        .format_id
}

/// One track per language of the audio-only formats, grouped by type.
fn audio_tracks(formats: Option<Vec<Format>>) -> Vec<Track> {
    // Whether any format of the language is marked as the original.
    let mut languages: BTreeMap<Option<String>, bool> = BTreeMap::new();
    for format in formats.into_iter().flatten() {
        if !format.is_audio_only() {
            continue;
        }
        let original = format.is_original();
        *languages.entry(format.language).or_default() |= original;
    }

    let described =
        |code: &Option<String>| code.as_deref()?.strip_suffix("-desc").map(String::from);
    let marked = languages.values().any(|original| *original);
    let spoken = languages
        .keys()
        .filter(|code| described(code).is_none())
        .count();
    let mut tracks: Vec<Track> = languages
        .into_iter()
        .map(|(id, original)| {
            let (language, kind) = match described(&id) {
                Some(language) => (Some(language), TrackKind::AudioDescription),
                None => {
                    let kind = if original || spoken == 1 {
                        TrackKind::Original
                    } else if marked {
                        TrackKind::Dubbed
                    } else {
                        TrackKind::Unknown
                    };
                    (id.clone(), kind)
                }
            };
            Track { id, language, kind }
        })
        .collect();
    tracks.sort_by_key(|track| track.kind);
    tracks
}
