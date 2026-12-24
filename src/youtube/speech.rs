//! Transcribing a video's audio where captions cannot or may not serve.
//!
//! The audio is downloaded whole, even for a short selection. yt-dlp can cut
//! one out (`--download-sections`) only by having ffmpeg read the signed link,
//! with its own requests, errors and cut points, so the times of the result
//! would not be exactly the video's. Audio is small; ffmpeg decodes only the
//! selected part of the file.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use super::{
    Findings, Metadata, about, automatic_tracks, fetch_metadata, info, io_error, original_language,
    primary, spoken,
};
use super::{Languages, Track, TrackKind, extraction_failed, write_info, yt_dlp_after};
use crate::access::Session;
use crate::config::Config;
use crate::input::Video;
use crate::section::Selection;
use crate::transcript::Transcript;
use crate::{
    Error, ErrorCode, audio, cache, choose, failure, inference, language, limit, local, progress,
    temp, transcriptions,
};

/// Whether audio may or must be transcribed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inference {
    /// Only where the captions wanted are absent or have no text.
    Auto,
    /// Without looking at captions, and however long the audio is.
    Forced,
    Forbidden,
}

/// How to transcribe, should it come to that.
pub struct Options<'a> {
    pub inference: Inference,
    /// An ID or alias.
    pub model: Option<&'a str>,
    /// Only this part is transcribed.
    pub selection: &'a Selection,
    pub config: &'a Config,
}

/// An extracted video whose speech is to be transcribed.
pub(super) struct Pending {
    pub session: Session,
    pub workdir: temp::Dir,
    /// yt-dlp's metadata.
    pub json: serde_json::Value,
    pub metadata: Metadata,
    /// The selected track, if the video says which one that is.
    pub audio: Option<Track>,
    /// To be cached along with the transcription, unless neither may be.
    pub findings: Option<Findings>,
}

/// The part of the video a request asks for, as far as that is known before
/// its chapters and length are.
pub(super) fn part(video: &Video, options: &Options) -> String {
    let Selection {
        start,
        end,
        chapter,
        from_url_time,
        ..
    } = *options.selection;
    let linked = video.linked_time.filter(|_| from_url_time);
    format!(
        "{:?} {start:?} {end:?} {chapter:?} {linked:?}",
        options.inference
    )
}

/// Whether transcribing the audio can replace the captions that `error` says
/// are not there. Only call this for captions that were not withheld.
pub(super) fn can_stand_in(
    error: &Error,
    metadata: &Metadata,
    audio: Option<&Track>,
    languages: &Languages,
) -> bool {
    let requested = languages.captions.as_deref();
    let absent = match error.code {
        ErrorCode::NoCaptions => true,
        // Without a request it means the original language cannot be told,
        // among captions that do exist.
        ErrorCode::LanguageUnavailable => requested.is_some(),
        _ => false,
    };
    absent && requested.is_none_or(|requested| may_speak(metadata, audio, requested))
}

/// The language the selected audio is known to be in.
pub(super) fn speech_language(metadata: &Metadata, audio: Option<&Track>) -> Option<String> {
    let own = audio.and_then(|track| track.language.clone());
    let language = match audio.map(|track| track.kind) {
        // The video's language is that of its original speech.
        None | Some(TrackKind::Original) => own.or_else(|| {
            let recognised = automatic_tracks(metadata);
            let original = original_language(metadata, &recognised).ok()??;
            Some(spoken(original).to_owned())
        }),
        Some(_) => own,
    };
    // These tags name no language.
    language.filter(|code| !["und", "mul", "mis", "zxx"].contains(&primary(code).as_str()))
}

/// Unless the selected audio is known to be in another language.
pub(super) fn may_speak(metadata: &Metadata, audio: Option<&Track>, requested: &str) -> bool {
    speech_language(metadata, audio).is_none_or(|speech| {
        match (language::code(&speech), language::code(requested)) {
            (Some(speech), Some(requested)) => speech == requested,
            _ => primary(&speech) == primary(requested),
        }
    })
}

pub(super) fn transcribe(
    video: &Video,
    pending: Pending,
    languages: &Languages,
    options: &Options,
    cache: Option<&cache::Video>,
) -> Result<(Transcript, bool), Error> {
    let Pending {
        session,
        workdir,
        json,
        metadata,
        audio,
        findings,
    } = pending;
    if options.inference == Inference::Forced
        && let Some(requested) = languages.captions.as_deref()
        && !may_speak(&metadata, audio.as_ref(), requested)
    {
        return Err(Error::new(
            ErrorCode::LanguageUnavailable,
            format!("the selected audio is not in {requested}, and nocap never translates"),
            "Leave out --lang, or choose another track with --audio-lang.",
        ));
    }
    // Everything cheap is checked before a model or audio is downloaded.
    inference::check_platform()?;
    let track = audio.ok_or_else(|| {
        if info::offered_audio(&json).is_ok_and(|tracks| tracks.is_empty()) {
            no_audio()
        } else {
            Error::new(
                ErrorCode::LanguageUnavailable,
                "cannot tell which audio track is the original",
                "Choose one with --audio-lang; `nocap --info` lists them.",
            )
        }
    })?;
    let format = info::audio_format(&json, &track).ok_or_else(no_audio)?;
    audio::check_ffmpeg()?;
    audio::check_ffprobe()?;

    let speech = speech_language(&metadata, Some(&track));
    let transcript = about(video, metadata);
    let window = options
        .selection
        .window(&transcript.chapters, video.linked_time)?;
    if transcript.duration.is_some_and(|end| window.start >= end) {
        return Err(local::past_the_end());
    }
    limit::check(
        transcript.duration,
        window,
        options.config.transcription.max_duration,
        options.inference == Inference::Forced,
    )?;
    if options.inference == Inference::Auto {
        progress::step("No usable captions; transcribing the audio");
    }
    progress::step("Verifying model weights");
    let chosen = choose::select(
        &choose::Request {
            model: options.model,
            hint: languages.captions.as_deref(),
            audio_language: speech.as_deref(),
        },
        options.config,
    )?;
    // The model first: a link to audio expires, and weights are kept.
    let weights = chosen.weights()?;

    progress::step("Fetching audio");
    let file = download(video, &session, workdir.path(), json, &track, format)?;
    // The file is nocap's own, not an input to complain about.
    let unreadable = |error: Error| match error.code {
        ErrorCode::InvalidInput => extraction_failed("the downloaded audio is unreadable"),
        _ => error,
    };
    let recording = audio::probe(&file).map_err(unreadable)?;
    // The metadata may not have said how long it is.
    if recording.duration.is_some_and(|end| window.start >= end) {
        return Err(local::past_the_end());
    }
    let heard = local::hear(
        &recording,
        &file,
        window,
        &weights,
        chosen.hint.as_deref(),
        options.config.transcription.jobs,
    )
    .map_err(unreadable)?;

    let transcript = Transcript {
        duration: transcript.duration.or(heard.duration),
        language: heard.language,
        audio_track: Some(track),
        model: Some(chosen.model.id.clone()),
        raw_segments: heard.segments.clone(),
        segments: heard.segments,
        ..transcript
    };
    let saved = cache.zip(findings).is_some_and(|(cache, findings)| {
        let hint = chosen.hint.as_deref();
        // Without the findings, nothing shows that it may answer.
        transcriptions::save(cache, &chosen.model, hint, window, None, &transcript)
            && findings.save(cache)
    });
    Ok((transcript, saved))
}

/// The audio of `track`, whose `format` is listed in `json`, as a file in `dir`.
fn download(
    video: &Video,
    session: &Session,
    dir: &Path,
    mut json: serde_json::Value,
    track: &Track,
    mut format: String,
) -> Result<PathBuf, Error> {
    let mut retries = 0;
    for attempt in 0.. {
        // A directory each, so that none continues another's partial file.
        let dir = dir.join(format!("audio-{attempt}"));
        fs::create_dir(&dir).map_err(io_error)?;
        let info = write_info(&dir, &json)?;
        let args = [
            OsStr::new("--load-info-json"),
            info.as_os_str(),
            OsStr::new("--format"),
            OsStr::new(&format),
            // Otherwise a missing fragment is skipped without a word.
            OsStr::new("--abort-on-unavailable-fragments"),
            // ffmpeg reads it as it comes.
            OsStr::new("--fixup"),
            OsStr::new("never"),
            OsStr::new("--no-progress"),
            OsStr::new("--paths"),
            dir.as_os_str(),
            OsStr::new("--output"),
            OsStr::new("audio.media"),
        ];
        match yt_dlp_after(&mut retries, session, args) {
            Ok(_) => {
                let file = dir.join("audio.media");
                return if file.is_file() {
                    Ok(file)
                } else {
                    Err(extraction_failed("yt-dlp did not write the audio"))
                };
            }
            Err(error) if !session.audio_refused.get() => return Err(error),
            Err(_) if retries == failure::RETRIES => break,
            Err(_) => {}
        }
        thread::sleep(failure::backoff(retries));
        retries += 1;
        (json, _) = fetch_metadata(session, &video.canonical_url())?;
        format = info::audio_format(&json, track).ok_or_else(no_audio)?;
        progress::step("Fetching audio");
    }
    Err(Error::new(
        ErrorCode::ExtractionFailed,
        "YouTube refused the audio download",
        "Try again in a few minutes. If it keeps failing, update yt-dlp.",
    ))
}

fn no_audio() -> Error {
    extraction_failed("yt-dlp listed no audio to download")
}
