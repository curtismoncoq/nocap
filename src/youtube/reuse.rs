//! Answering a request from the cache.
//!
//! Which track a request means depends on what the video offers, so that is
//! cached too and goes through the same selection as a fresh extraction. A
//! plain request and one naming a language therefore share an entry exactly
//! when they select the same track.

use std::collections::BTreeMap;

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use url::Url;

use super::select::{self, Languages};
use super::{Format, Metadata, Track, TrackKind, is_track_code};
use crate::cache;
use crate::input::Video;
use crate::transcript::Transcript;

const FILE: &str = "video.json";

/// What selection reads of a video's metadata, without its signed links.
#[derive(Serialize, Deserialize)]
pub(super) struct Offer {
    language: Option<String>,
    manual: Vec<String>,
    /// By code, the `json3` links cut down to the languages they name.
    automatic: BTreeMap<String, Vec<Option<String>>>,
    audio: Vec<Track>,
    /// Captions were left out for lack of a PO token.
    withheld: bool,
}

impl Offer {
    pub fn new(metadata: &Metadata, audio: &[Track], withheld: bool) -> Self {
        let unsigned = |link: &str| {
            let link = Url::parse(link).ok()?;
            let mut kept = Url::parse("https://cached.invalid/").ok()?;
            for (name, code) in link.query_pairs() {
                if matches!(&*name, "lang" | "tlang") && is_track_code(&code) {
                    kept.query_pairs_mut().append_pair(&name, &code);
                }
            }
            Some(kept.into())
        };
        Self {
            language: metadata.language.clone(),
            manual: metadata
                .subtitles
                .iter()
                .flat_map(BTreeMap::keys)
                .filter(|code| is_track_code(code))
                .cloned()
                .collect(),
            automatic: metadata
                .automatic_captions
                .iter()
                .flatten()
                .filter(|(code, _)| is_track_code(code))
                .map(|(code, formats)| {
                    let links = formats
                        .iter()
                        .filter(|format| format.ext.as_deref() == Some("json3"))
                        .map(|format| format.url.as_deref().and_then(unsigned))
                        .collect();
                    (code.clone(), links)
                })
                .collect(),
            audio: audio.to_vec(),
            withheld,
        }
    }

    /// Keep this, unless it says less than what is already kept.
    pub fn save(&self, cache: &cache::Video) -> bool {
        (self.withheld && cache.read::<Self>(FILE).is_some()) || cache.write(FILE, self)
    }

    fn metadata(&self) -> Metadata {
        let format = |url: &Option<String>| Format {
            ext: Some("json3".to_owned()),
            url: url.clone(),
        };
        Metadata {
            language: self.language.clone(),
            subtitles: Some(
                self.manual
                    .iter()
                    .map(|code| (code.clone(), IgnoredAny))
                    .collect(),
            ),
            automatic_captions: Some(
                self.automatic
                    .iter()
                    .map(|(code, links)| (code.clone(), links.iter().map(format).collect()))
                    .collect(),
            ),
            ..Metadata::default()
        }
    }
}

/// The transcript a fresh extraction would give, if it is cached. Anything
/// selection would refuse is left for extraction to report.
pub(super) fn cached(
    cache: &cache::Video,
    video: &Video,
    languages: &Languages,
) -> Option<Transcript> {
    let offer: Offer = cache.read(FILE)?;
    let metadata = offer.metadata();
    let audio = select::audio(
        offer.audio.clone(),
        metadata.language.as_deref(),
        languages.audio.as_deref(),
    )
    .ok()?;
    let plan = select::captions(
        &metadata,
        &offer.audio,
        audio.as_ref(),
        languages.captions.as_deref(),
        false,
    )
    .ok()?;
    for candidate in plan.candidates {
        // Extraction refuses to pass over a human track that was withheld.
        if offer.withheld && candidate.track.kind != TrackKind::Manual {
            return None;
        }
        if let Some(mut transcript) = cache.transcript(candidate.track.kind, &candidate.key)? {
            transcript.audio_track = audio;
            transcript.linked_time = video.linked_time;
            return Some(transcript);
        }
    }
    None
}
