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
use super::{Format, Inference, Metadata, Options, Track, TrackKind, is_track_code, speech};
use crate::input::Video;
use crate::transcript::Transcript;
use crate::transcriptions::{self, Wanted};
use crate::{Error, cache};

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

/// What the cache knows of the captions a request reads.
enum Captions {
    Cached(Box<Transcript>),
    /// The video has none to give, for this reason.
    Absent(Error),
    /// Only extraction can tell.
    Unknown,
}

/// What selection makes of the cached record of a video.
struct Known {
    offer: Offer,
    metadata: Metadata,
    audio: Option<Track>,
}

impl Known {
    fn read(cache: &cache::Video, languages: &Languages) -> Option<Self> {
        let offer: Offer = cache.read(FILE)?;
        let metadata = offer.metadata();
        let audio = select::audio(
            offer.audio.clone(),
            metadata.language.as_deref(),
            languages.audio.as_deref(),
        )
        .ok()?;
        Some(Self {
            offer,
            metadata,
            audio,
        })
    }

    fn captions(&self, cache: &cache::Video, video: &Video, languages: &Languages) -> Captions {
        let plan = match select::captions(
            &self.metadata,
            &self.offer.audio,
            self.audio.as_ref(),
            languages.captions.as_deref(),
            false,
        ) {
            Ok(plan) => plan,
            Err(error) => return Captions::Absent(error),
        };
        for candidate in plan.candidates {
            // Extraction refuses to pass over a human track that was withheld.
            if self.offer.withheld && candidate.track.kind != TrackKind::Manual {
                return Captions::Unknown;
            }
            match cache.transcript(candidate.track.kind, &candidate.key) {
                None => return Captions::Unknown,
                Some(None) => {}
                Some(Some(mut transcript)) => {
                    transcript.audio_track = self.audio.clone();
                    transcript.linked_time = video.linked_time;
                    return Captions::Cached(Box::new(transcript));
                }
            }
        }
        Captions::Absent(plan.exhausted)
    }
}

/// The captions a fresh extraction would give, if they are cached. Anything
/// selection would refuse is left for extraction to report.
pub(super) fn cached(
    cache: &cache::Video,
    video: &Video,
    languages: &Languages,
) -> Option<Transcript> {
    match Known::read(cache, languages)?.captions(cache, video, languages) {
        Captions::Cached(transcript) => Some(*transcript),
        _ => None,
    }
}

/// What the cache can answer a request with that may transcribe: the captions,
/// or a transcription where they are known to be absent or are not wanted.
pub(super) fn answer(
    cache: &cache::Video,
    video: &Video,
    languages: &Languages,
    options: &Options,
) -> Option<Transcript> {
    let known = Known::read(cache, languages)?;
    let (metadata, audio) = (&known.metadata, known.audio.as_ref());
    if options.inference == Inference::Forced {
        let requested = languages.captions.as_deref();
        if requested.is_some_and(|requested| !speech::may_speak(metadata, audio, requested)) {
            return None;
        }
    } else {
        match known.captions(cache, video, languages) {
            Captions::Cached(transcript) => return Some(*transcript),
            // Captions left out may exist, so they are not absent ones.
            Captions::Absent(error)
                if !known.offer.withheld
                    && speech::can_stand_in(&error, metadata, audio, languages) => {}
            _ => return None,
        }
    }
    let spoken = speech::speech_language(metadata, audio);
    let wanted = Wanted {
        model: options.model,
        language: languages.captions.as_deref(),
        config: options.config,
    };
    let mut transcript = transcriptions::find(cache, &wanted, |transcript, file| {
        if file.is_some() || audio.is_none() || transcript.audio_track.as_ref() != audio {
            return None;
        }
        let window = options
            .selection
            .window(&transcript.chapters, video.linked_time)
            .ok()?;
        Some(transcriptions::Source {
            window,
            language: spoken.clone(),
        })
    })?;
    transcript.linked_time = video.linked_time;
    Some(transcript)
}
