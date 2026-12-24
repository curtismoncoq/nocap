//! Transcribing a YouTube video: forced, as a fallback, forbidden or refused.
//! yt-dlp, ffmpeg, ffprobe and inference are substitutes. The overrides exist
//! only in debug builds.
#![cfg(debug_assertions)]

mod support;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::{Run, Sandbox};

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
const NANO: &str = "cohere-transcribe-2.0-nano";

/// An audio-only format. `original` marks it as the video's own audio.
fn format(id: &str, language: Option<&str>, abr: f64, original: bool) -> Value {
    json!({
        "format_id": id, "vcodec": "none", "acodec": "opus", "abr": abr,
        "language": language, "protocol": "https",
        "language_preference": if original { 10 } else { -1 },
    })
}

/// A four second video in English with one audio track and no captions.
fn video() -> Value {
    json!({
        "title": "How Tides Work", "channel": "Coastal Science", "upload_date": "20240307",
        "duration": 4, "language": "en",
        "chapters": [
            { "start_time": 0, "end_time": 2, "title": "The moon" },
            { "start_time": 2, "end_time": 4, "title": "The sun" },
        ],
        "formats": [
            format("600", Some("en"), 35.0, true),
            format("251", Some("en"), 130.0, true),
            format("249-drc", Some("en"), 50.0, true),
            format("249", Some("en"), 51.0, true),
            { "format_id": "18", "vcodec": "avc1", "acodec": "mp4a", "language": "en" },
        ],
    })
}

/// `video()` with these fields replaced.
fn with(fields: Value) -> Value {
    let mut video = video();
    for (name, value) in fields.as_object().unwrap() {
        video[name] = value.clone();
    }
    video
}

/// Original English audio with a French dub.
fn dubbed() -> Value {
    with(json!({
        "language": "en-US",
        "formats": [
            format("251-4", Some("fr"), 50.0, false),
            format("251-23", Some("en-US"), 50.0, true),
        ],
    }))
}

/// Weights, tools, and audio for each of the video's formats.
fn sandbox(video: &Value) -> Sandbox {
    let sandbox = Sandbox::new();
    for tool in ["ffmpeg", "ffprobe"] {
        symlink(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/support/fake-{tool}")),
            sandbox.path(&format!("bin/{tool}")),
        )
        .unwrap();
    }
    let snapshot = sandbox.path(
        "hf/hub/models--handy-computer--cohere-transcribe-2.0-nano-gguf/snapshots/1111111111111111111111111111111111111111",
    );
    fs::create_dir_all(&snapshot).unwrap();
    fs::write(
        snapshot.join("cohere-transcribe-2.0-nano-Q8_0.gguf"),
        "tiny nano weights",
    )
    .unwrap();
    sandbox.fake("info.json", &video.to_string());
    let audio = 0.25f32.to_le_bytes().repeat(4 * 16000);
    for format in video["formats"].as_array().into_iter().flatten() {
        let id = format["format_id"].as_str().unwrap();
        fs::write(sandbox.path(&format!("fake/media.{id}")), &audio).unwrap();
    }
    sandbox.fake(
        "engine.json",
        r#"{"language": "en", "text": "Heard words.",
            "pieces": [{"start": 0.5, "end": 1.5, "text": "Heard words.", "words": []}]}"#,
    );
    sandbox
}

fn command(sandbox: &Sandbox) -> Command {
    let mut command = sandbox.command();
    command
        .env(
            "NOCAP_TEST_CATALOG",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/models/catalog.json"),
        )
        .env("NOCAP_TEST_INFERENCE", sandbox.path("fake/engine.json"));
    command
}

fn run(sandbox: &Sandbox, args: &[&str]) -> Run {
    let output = command(sandbox).args(args).output().unwrap();
    Run {
        code: output.status.code().expect("nocap was killed by a signal"),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

fn quietly(sandbox: &Sandbox, args: &[&str]) -> Run {
    run(sandbox, &[&["--quiet", "--json"], args, &[URL]].concat())
}

fn document(sandbox: &Sandbox, args: &[&str]) -> Value {
    let run = quietly(sandbox, args);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
    serde_json::from_str(&run.stdout).unwrap()
}

/// The formats whose audio was asked for.
fn downloads(sandbox: &Sandbox) -> Vec<String> {
    sandbox
        .calls()
        .iter()
        .filter_map(|call| {
            let at = call.iter().position(|arg| arg == "--format")?;
            Some(call[at + 1].clone())
        })
        .collect()
}

fn hint(sandbox: &Sandbox) -> Option<String> {
    fs::read_to_string(sandbox.path("fake/engine.json.hint")).ok()
}

fn assert_failed(sandbox: &Sandbox, args: &[&str], status: i32, code: &str) -> String {
    let run = quietly(sandbox, args);
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (status, ""),
        "{args:?}: {}",
        run.stderr
    );
    let error: Value = serde_json::from_str(&run.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{args:?}: {}", run.stderr);
    error["error"].to_string()
}

fn temporary_files(sandbox: &Sandbox) -> usize {
    fs::read_dir(sandbox.path("tmp")).unwrap().count()
}

#[test]
fn a_video_without_captions_is_transcribed() {
    let sandbox = sandbox(&video());

    let document = document(&sandbox, &[]);

    assert_eq!(
        document,
        json!({
            "version": 1, "kind": "transcript", "video_id": "dQw4w9WgXcQ", "url": URL,
            "title": "How Tides Work", "channel": "Coastal Science",
            "published": "2024-03-07", "duration": 4.0, "linked_time": null,
            "language": "en", "source": "local_transcription", "model": NANO,
            "caption_track": null, "audio_track": { "id": "en", "type": "original" },
            "chapters": [
                { "title": "The moon", "start": 0.0, "end": 2.0 },
                { "title": "The sun", "start": 2.0, "end": 4.0 },
            ],
            "segments": [{ "start": 0.5, "end": 1.5, "text": "Heard words." }],
            "truncated": false, "continuation_time": null,
        })
    );
    // The smallest adequate format, neither the poorest nor a compressed copy.
    assert_eq!(downloads(&sandbox), ["249"]);
    assert_eq!(temporary_files(&sandbox), 0);
}

/// The names of the cached captions and video records.
fn cached(sandbox: &Sandbox) -> Vec<String> {
    let videos = fs::read_dir(sandbox.path("cache/nocap/transcripts"));
    videos
        .into_iter()
        .flatten()
        .flat_map(|video| fs::read_dir(video.unwrap().path()).unwrap())
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".json") && !name.starts_with("transcription."))
        .collect()
}

#[test]
fn captions_with_no_text_are_transcribed() {
    let sandbox = sandbox(&with(json!({ "subtitles": { "en": [] } })));
    sandbox.fake("captions.en.json3", r#"{"events": []}"#);

    assert_eq!(document(&sandbox, &[])["source"], "local_transcription");
}

#[test]
fn captions_only_forbids_inference() {
    for video in [video(), with(json!({ "subtitles": { "en": [] } }))] {
        let sandbox = sandbox(&video);
        sandbox.fake("captions.en.json3", r#"{"events": []}"#);

        let error = assert_failed(&sandbox, &["--captions-only"], 3, "NO_CAPTIONS");

        assert!(!error.contains("not supported"), "{error}");
        assert_eq!(downloads(&sandbox), Vec::<String>::new());
    }
    let sandbox = sandbox(&video());
    assert_failed(
        &sandbox,
        &["--captions-only", "--lang", "en"],
        3,
        "LANGUAGE_UNAVAILABLE",
    );
}

#[test]
fn transcribe_and_captions_only_contradict_each_other() {
    let sandbox = sandbox(&video());

    assert_failed(
        &sandbox,
        &["--transcribe", "--captions-only"],
        2,
        "INVALID_INPUT",
    );
    let file = run(&sandbox, &["--quiet", "--captions-only", "bin/ffmpeg"]);

    assert_eq!(file.code, 2, "{}", file.stderr);
    assert!(sandbox.calls().is_empty());
}

#[test]
fn transcribe_skips_captions_and_their_cache() {
    let sandbox = sandbox(&with(json!({ "subtitles": { "en": [] } })));
    sandbox.fake(
        "captions.en.json3",
        r#"{"events": [{"tStartMs": 0, "dDurationMs": 1000, "segs": [{"utf8": "Written."}]}]}"#,
    );
    assert_eq!(document(&sandbox, &[])["source"], "manual_captions");
    let before = cached(&sandbox);

    let forced = document(&sandbox, &["--transcribe"]);

    assert_eq!(forced["source"], "local_transcription");
    assert_eq!(cached(&sandbox), before);
    assert_eq!(document(&sandbox, &[])["source"], "manual_captions");
    let fetched = sandbox.calls();
    assert_eq!(
        fetched
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "--sub-langs"))
            .count(),
        1
    );
}

#[test]
fn chapter_and_range_select_what_is_heard_and_keep_original_times() {
    let sandbox = sandbox(&video());

    let chapter = document(&sandbox, &["--chapter", "1"]);
    let outside = document(&sandbox, &["--start", "3"]);

    assert_eq!(
        chapter["segments"],
        json!([{ "start": 0.5, "end": 1.5, "text": "Heard words." }])
    );
    assert_eq!(chapter["chapters"].as_array().unwrap().len(), 2);
    assert_eq!(outside["segments"], json!([]));
}

#[test]
fn renders_a_transcription_under_its_chapters() {
    let sandbox = sandbox(&video());

    let run = run(&sandbox, &["--quiet", "--timestamps", URL]);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert_eq!(
        run.stdout,
        "# How Tides Work\n\n- Channel: Coastal Science\n- Published: 2024-03-07\n\
         - Duration: 0:04\n- Language: en\n- Source: local_transcription\n\
         - Model: cohere-transcribe-2.0-nano\n\
         - URL: https://www.youtube.com/watch?v=dQw4w9WgXcQ\n\n## The moon\n\n\
         [0:00] Heard words.\n"
    );
}

#[test]
fn announces_the_fallback() {
    let sandbox = sandbox(&video());

    let run = run(&sandbox, &[URL]);

    assert!(
        ["No usable captions", "Fetching audio", "Loading the model"]
            .iter()
            .all(|step| run.stderr.contains(step)),
        "{}",
        run.stderr
    );
}

/// (video, flags, the hint the engine gets)
#[test]
fn lang_without_a_caption_track_hints_at_speech_that_may_be_in_it() {
    let german_subtitles = with(json!({ "subtitles": { "de": [] } }));
    let unknown = with(json!({ "language": null }));
    let unlabelled =
        with(json!({ "language": null, "formats": [format("251", None, 50.0, false)] }));
    for (video, flags, hinted) in [
        (video(), &["--lang", "en"][..], "en"),
        (video(), &["--lang", "en-GB"], "en"),
        (german_subtitles, &["--lang", "en"], "en"),
        (unknown, &["--lang", "en"], "en"),
        (unlabelled, &["--lang", "fr"], "fr"),
        (dubbed(), &["--audio-lang", "fr", "--lang", "fr"], "fr"),
        (
            dubbed(),
            &["--audio-lang", "en-US", "--lang", "en-GB"],
            "en",
        ),
        (video(), &["--transcribe", "--lang", "en"], "en"),
    ] {
        let sandbox = sandbox(&video);

        // The fixture catalog ranks no model for French.
        let document = document(&sandbox, &[&["--model", NANO], flags].concat());

        assert_eq!(document["source"], "local_transcription", "{flags:?}");
        assert_eq!(hint(&sandbox).as_deref(), Some(hinted), "{flags:?}");
    }
}

#[test]
fn speech_known_to_be_in_another_language_is_never_transcribed() {
    let empty_translation = with(json!({ "automatic_captions": {
        "fr": [{ "ext": "json3", "url": "https://example.invalid/t?lang=en&tlang=fr" }],
    } }));
    let german = with(json!({ "subtitles": { "de": [] } }));
    for (video, flags, code) in [
        (video(), &["--lang", "fr"][..], "LANGUAGE_UNAVAILABLE"),
        (empty_translation, &["--lang", "fr"], "NO_CAPTIONS"),
        (german, &["--lang", "de"], "NO_CAPTIONS"),
        (dubbed(), &["--lang", "fr"], "LANGUAGE_UNAVAILABLE"),
        (
            dubbed(),
            &["--audio-lang", "fr", "--lang", "en"],
            "LANGUAGE_UNAVAILABLE",
        ),
        (
            video(),
            &["--transcribe", "--lang", "fr"],
            "LANGUAGE_UNAVAILABLE",
        ),
    ] {
        let sandbox = sandbox(&video);
        sandbox.fake("captions.de.json3", r#"{"events": []}"#);
        sandbox.fake("auto.fr.json3", r#"{"events": []}"#);

        assert_failed(&sandbox, flags, 3, code);

        assert_eq!(downloads(&sandbox), Vec::<String>::new(), "{flags:?}");
    }
}

/// "Me at the zoo": no language in the metadata and two human tracks.
#[test]
fn an_ambiguous_original_language_is_not_transcribed_unasked() {
    let zoo = with(json!({
        "language": null,
        "subtitles": { "de": [], "en": [] },
        "formats": [format("251", None, 50.0, false)],
    }));
    let sandbox = sandbox(&zoo);

    let error = assert_failed(&sandbox, &[], 3, "LANGUAGE_UNAVAILABLE");

    assert!(
        error.contains("--lang") && error.contains("--transcribe"),
        "{error}"
    );
    assert_eq!(downloads(&sandbox), Vec::<String>::new());
    let forced = document(&sandbox, &["--transcribe", "--model", NANO]);
    assert_eq!(
        forced["audio_track"],
        json!({ "id": null, "type": "original" })
    );
}

#[test]
fn takes_the_original_audio_or_exactly_the_requested_dub() {
    for (flags, format) in [
        (&[][..], "251-23"),
        (&["--audio-lang", "fr"], "251-4"),
        (&["--audio-lang", "en-US"], "251-23"),
    ] {
        let sandbox = sandbox(&dubbed());

        let document = document(&sandbox, &[&["--model", NANO], flags].concat());

        assert_eq!(downloads(&sandbox), [format], "{flags:?}");
        assert!(document["audio_track"]["id"].is_string());
    }
}

#[test]
fn does_not_guess_which_audio_track_is_the_original() {
    let unmarked = with(json!({ "language": null, "formats": [
        format("251-1", Some("fr"), 50.0, false),
        format("251-2", Some("de"), 50.0, false),
    ] }));
    for flags in [&[][..], &["--transcribe"], &["--lang", "fr"]] {
        let sandbox = sandbox(&unmarked);

        let error = assert_failed(&sandbox, flags, 3, "LANGUAGE_UNAVAILABLE");

        assert!(error.contains("--audio-lang"), "{error}");
        assert_eq!(downloads(&sandbox), Vec::<String>::new());
    }
}

#[test]
fn a_video_without_an_audio_format_is_an_extraction_failure() {
    let sandbox = sandbox(&with(json!({ "formats": [] })));

    assert_failed(&sandbox, &[], 4, "EXTRACTION_FAILED");
}

/// Failures of extraction or of a caption download say nothing about whether
/// there are captions.
#[test]
fn never_falls_back_after_a_failed_or_blocked_extraction() {
    let failures = [
        ("Private video. Sign in", 3, "AUTH_REQUIRED"),
        ("Sign in to confirm you're not a bot", 3, "AUTH_REQUIRED"),
        ("Video unavailable", 3, "VIDEO_UNAVAILABLE"),
        ("HTTP Error 429: Too Many Requests", 4, "RATE_LIMITED"),
        ("Your IP is likely being blocked", 4, "RATE_LIMITED"),
        ("HTTP Error 502: Bad Gateway", 4, "NETWORK_ERROR"),
        ("HTTP Error 403: Forbidden", 4, "EXTRACTION_FAILED"),
        ("This live event will begin in 2 hours", 2, "INVALID_INPUT"),
    ];
    let captioned = with(json!({ "subtitles": { "en": [] } }));
    // The metadata request fails, then the caption download.
    for first in [1, 2] {
        for (stderr, status, code) in failures {
            let sandbox = sandbox(&captioned);
            for attempt in first..first + 3 {
                sandbox.fail_attempt(attempt, &format!("ERROR: x: {stderr}\n"));
            }

            assert_failed(&sandbox, &[], status, code);

            assert_eq!(downloads(&sandbox), Vec::<String>::new(), "{stderr}");
        }
    }
}

#[test]
fn never_falls_back_on_captions_it_cannot_read_or_was_not_given() {
    let captioned = with(json!({ "subtitles": { "en": [] } }));
    let withheld = "WARNING: [youtube] x: There are missing subtitles languages because a PO token \
                    was not provided.\n";
    // Not written, and not a caption document.
    for contents in [None, Some("{}"), Some("<html>")] {
        let sandbox = sandbox(&captioned);
        if let Some(contents) = contents {
            sandbox.fake("captions.en.json3", contents);
        }
        assert_failed(&sandbox, &[], 4, "EXTRACTION_FAILED");
        assert_eq!(downloads(&sandbox), Vec::<String>::new());
    }
    for (video, flags, status, code) in [
        (video(), &[][..], 4, "EXTRACTION_FAILED"),
        (video(), &["--lang", "en"], 4, "EXTRACTION_FAILED"),
        (dubbed(), &["--audio-lang", "fr"], 4, "EXTRACTION_FAILED"),
        (dubbed(), &["--lang", "fr"], 4, "EXTRACTION_FAILED"),
        (captioned, &[], 4, "EXTRACTION_FAILED"),
    ] {
        let sandbox = sandbox(&video);
        sandbox.fake("captions.en.json3", r#"{"events": []}"#);
        sandbox.fake("attempt.1.stderr", withheld);

        assert_failed(&sandbox, flags, status, code);

        assert_eq!(downloads(&sandbox), Vec::<String>::new(), "{flags:?}");
    }
}

#[test]
fn nothing_is_downloaded_when_a_check_fails() {
    let long = with(json!({ "duration": 7201 }));
    let endless = with(json!({ "duration": null }));
    for (video, flags, status, code) in [
        (long.clone(), &[][..], 6, "DURATION_LIMIT"),
        (endless, &[], 6, "DURATION_LIMIT"),
        (video(), &["--start", "5"], 2, "INVALID_INPUT"),
        (video(), &["--chapter", "3"], 2, "INVALID_INPUT"),
        (video(), &["--model", "nonesuch"], 2, "INVALID_INPUT"),
        (
            video(),
            &["--transcribe", "--model", "whisper-large-v3-turbo"],
            5,
            "MODEL_UNAVAILABLE",
        ),
    ] {
        let sandbox = sandbox(&video);
        fs::create_dir_all(sandbox.path("config/nocap")).unwrap();
        fs::write(
            sandbox.path("config/nocap/config.toml"),
            "[models]\nauto_download = false\n",
        )
        .unwrap();

        assert_failed(&sandbox, flags, status, code);

        assert_eq!(downloads(&sandbox), Vec::<String>::new(), "{flags:?}");
    }
    for tool in ["ffmpeg", "ffprobe"] {
        let sandbox = sandbox(&video());
        fs::remove_file(sandbox.path(&format!("bin/{tool}"))).unwrap();
        // Before the model, which could not be downloaded either.
        fs::remove_dir_all(sandbox.path("hf/hub")).unwrap();

        let error = assert_failed(&sandbox, &[], 5, "MISSING_DEPENDENCY");

        assert!(error.contains(tool), "{error}");
        assert_eq!(downloads(&sandbox), Vec::<String>::new());
    }
    // A shorter part or --transcribe permits a long video.
    for flags in [&["--end", "3"][..], &["--transcribe"]] {
        let sandbox = sandbox(&long);
        assert_eq!(document(&sandbox, flags)["source"], "local_transcription");
    }
}

#[test]
fn a_failed_model_download_leaves_the_audio_alone() {
    let sandbox = sandbox(&video());
    fs::remove_dir_all(sandbox.path("hf/hub")).unwrap();

    let run = quietly(&sandbox, &[]);

    assert_ne!(run.code, 0);
    assert_eq!(downloads(&sandbox), Vec::<String>::new());
    assert_eq!(temporary_files(&sandbox), 0);
}

#[test]
fn audio_download_failures_are_classified_retried_and_private() {
    for (stderr, status, code, calls) in [
        ("HTTP Error 404: Not Found", 4, "EXTRACTION_FAILED", 2),
        ("HTTP Error 429: Too Many Requests", 4, "RATE_LIMITED", 4),
    ] {
        let sandbox = sandbox(&video());
        for attempt in 2..=4 {
            sandbox.fail_attempt(
                attempt,
                &format!(
                    "ERROR: unable to download video data: {stderr} https://signed.invalid/secret\n"
                ),
            );
        }

        let error = assert_failed(&sandbox, &[], status, code);

        assert!(!error.contains("secret"), "{error}");
        assert_eq!(sandbox.calls().len(), calls, "{code}");
        assert_eq!(temporary_files(&sandbox), 0);
    }
}

/// YouTube now and then hands out a link that it then refuses for good.
#[test]
fn a_refused_audio_link_is_replaced_by_a_new_one() {
    const REFUSED: &str = "ERROR: unable to download video data: HTTP Error 403: Forbidden \
                           https://signed.invalid/secret\n";
    // Every even call is a download, after the metadata it reads.
    for refusals in [1, 2] {
        let sandbox = sandbox(&dubbed());
        for n in 1..=refusals {
            sandbox.fail_attempt(2 * n, REFUSED);
        }

        let transcript = document(
            &sandbox,
            &["--transcribe", "--audio-lang", "fr", "--model", NANO],
        );

        assert_eq!(transcript["audio_track"]["id"], "fr");
        assert_eq!(downloads(&sandbox), vec!["251-4"; refusals + 1]);
        assert_eq!(sandbox.calls().len(), 2 * (refusals + 1));
        assert_eq!(temporary_files(&sandbox), 0);
    }

    let sandbox = sandbox(&video());
    for n in 1..=4 {
        sandbox.fail_attempt(2 * n, REFUSED);
    }

    let error = assert_failed(&sandbox, &[], 4, "EXTRACTION_FAILED");

    assert!(error.contains("refused the audio download"), "{error}");
    assert!(!error.contains("secret"), "{error}");
    assert_eq!(sandbox.calls().len(), 6);
    assert_eq!(temporary_files(&sandbox), 0);
}

#[test]
fn new_links_and_repeated_downloads_share_two_retries() {
    let sandbox = sandbox(&video());
    let failure = |cause| format!("ERROR: unable to download video data: HTTP Error {cause}\n");
    sandbox.fail_attempt(2, &failure("503: Service Unavailable"));
    sandbox.fail_attempt(3, &failure("503: Service Unavailable"));
    sandbox.fail_attempt(4, &failure("403: Forbidden"));

    assert_failed(&sandbox, &[], 4, "EXTRACTION_FAILED");

    assert_eq!(sandbox.calls().len(), 4);
}

#[test]
fn audio_tools_that_do_not_run_stop_the_request_before_any_download() {
    for tool in ["ffmpeg", "ffprobe"] {
        let sandbox = sandbox(&video());
        fs::remove_file(sandbox.path(&format!("bin/{tool}"))).unwrap();
        symlink("/usr/bin/false", sandbox.path(&format!("bin/{tool}"))).unwrap();

        let error = assert_failed(&sandbox, &[], 5, "MISSING_DEPENDENCY");

        assert!(error.contains(&format!("{tool} does not run")), "{error}");
        assert_eq!(downloads(&sandbox), Vec::<String>::new());
    }
}

#[test]
fn a_start_past_the_end_of_audio_of_unknown_length_is_an_invalid_input() {
    let sandbox = sandbox(&with(json!({ "duration": null })));

    // The audio is four seconds long.
    let error = assert_failed(
        &sandbox,
        &["--transcribe", "--start", "5"],
        2,
        "INVALID_INPUT",
    );

    assert!(error.contains("after the recording ends"), "{error}");
}

#[test]
fn an_audio_language_cannot_put_escapes_in_an_error() {
    let mut video = dubbed();
    video["formats"][0]["language"] = "fr-\u{1b}[2J".into();
    let sandbox = sandbox(&video);

    let run = run(
        &sandbox,
        &["--quiet", "--audio-lang", "fr", "--lang", "en", URL],
    );

    assert!(run.stderr.contains("not a transcript"), "{}", run.stderr);
    assert!(!run.stderr.contains('\u{1b}'), "{:?}", run.stderr);
}

#[test]
fn the_audio_download_uses_the_session_and_stays_whole() {
    let sandbox = sandbox(&video());
    fs::write(
        sandbox.path("work/cookies.txt"),
        "# Netscape HTTP Cookie File\n",
    )
    .unwrap();

    document(
        &sandbox,
        &["--cookies", "cookies.txt", "--start", "1", "--end", "3"],
    );

    let calls = sandbox.calls();
    let download = calls.last().unwrap();
    for flag in [
        "--cookies",
        "--ignore-config",
        "--abort-on-unavailable-fragments",
        "--load-info-json",
    ] {
        assert!(
            download.iter().any(|arg| arg == flag),
            "{flag} in {download:?}"
        );
    }
    assert!(!download.iter().any(|arg| arg == "--download-sections"));
    assert_eq!(temporary_files(&sandbox), 0);
}

#[test]
fn a_missing_or_unreadable_download_is_an_extraction_failure() {
    for contents in [None, Some("not audio")] {
        let sandbox = sandbox(&video());
        fs::remove_file(sandbox.path("fake/media.249")).unwrap();
        if let Some(contents) = contents {
            sandbox.fake("media.249", contents);
        }

        assert_failed(&sandbox, &[], 4, "EXTRACTION_FAILED");

        assert_eq!(temporary_files(&sandbox), 0);
    }
}

#[test]
fn removes_the_audio_when_inference_fails() {
    let sandbox = sandbox(&video());
    sandbox.fake("engine.json", r#"{"error": "out of memory"}"#);

    assert_failed(&sandbox, &[], 6, "TRANSCRIPTION_FAILED");

    assert_eq!(temporary_files(&sandbox), 0);
}

/// Scripts in place of the media tools, which leave a mark when run.
fn watch_media_tools(sandbox: &Sandbox) {
    for tool in ["ffmpeg", "ffprobe"] {
        let path = sandbox.path(&format!("bin/{tool}"));
        fs::remove_file(&path).unwrap();
        fs::write(&path, "#!/bin/sh\n: >\"$NOCAP_FAKE_DIR/media-tool-ran\"\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn reading_captions_touches_no_audio_model_or_engine() {
    let sandbox = sandbox(&with(json!({ "subtitles": { "en": [] } })));
    sandbox.fake(
        "captions.en.json3",
        r#"{"events": [{"tStartMs": 0, "dDurationMs": 1000, "segs": [{"utf8": "Written."}]}]}"#,
    );
    watch_media_tools(&sandbox);
    // Any model choice would have to download, from a Hub that is not there.
    fs::remove_dir_all(sandbox.path("hf/hub")).unwrap();

    // Extracted, then from the cache.
    for flags in [&[][..], &[], &["--lang", "en"], &["--captions-only"]] {
        assert_eq!(document(&sandbox, flags)["source"], "manual_captions");
    }

    assert_eq!(downloads(&sandbox), Vec::<String>::new());
    assert!(!sandbox.path("fake/media-tool-ran").exists());
    assert!(!sandbox.path("fake/engine.json.loaded").exists());
    assert!(!sandbox.path("hf/hub").exists());
}

#[test]
fn a_model_that_captions_made_unnecessary_is_mentioned() {
    let sandbox = sandbox(&with(json!({ "subtitles": { "en": [] } })));
    sandbox.fake(
        "captions.en.json3",
        r#"{"events": [{"tStartMs": 0, "dDurationMs": 1000, "segs": [{"utf8": "Written."}]}]}"#,
    );

    for _extracted_then_cached in 0..2 {
        let plain = run(&sandbox, &["--quiet", "--model", NANO, URL]);
        let structured = quietly(&sandbox, &["--model", NANO]);

        assert_eq!((plain.code, structured.code), (0, 0), "{}", plain.stderr);
        assert!(
            plain.stderr.starts_with("note: --model was not used")
                && plain.stderr.contains("--transcribe"),
            "{}",
            plain.stderr
        );
        let notice: Value = serde_json::from_str(&structured.stderr).unwrap();
        assert!(
            notice["notice"]["message"]
                .as_str()
                .unwrap()
                .contains("--model")
        );
    }
    let used = document(&sandbox, &["--transcribe", "--model", NANO]);
    assert_eq!(used["model"], NANO);
}

/// Sends SIGTERM once `ready`, and waits for nocap to end.
fn interrupt(sandbox: &Sandbox, ready: &str) {
    let mut child = command(sandbox)
        .arg(URL)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sandbox.path(ready).exists() {
        assert!(Instant::now() < deadline, "timed out waiting for {ready}");
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(temporary_files(sandbox), 1);
    let kill = Command::new("/bin/kill")
        .arg(child.id().to_string())
        .status()
        .unwrap();
    assert!(kill.success());
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "nocap did not stop");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_signal_removes_the_audio_being_downloaded_or_transcribed() {
    let downloading = sandbox(&video());
    downloading.fake("hang.2", "");
    interrupt(&downloading, "fake/calls/2/argv");
    assert_eq!(temporary_files(&downloading), 0);

    let transcribing = sandbox(&video());
    transcribing.fake("engine.json", r#"{"hang": true}"#);
    interrupt(&transcribing, "fake/engine.json.heard");
    assert_eq!(temporary_files(&transcribing), 0);
}

/// A waiting request is handed the failure of the one ahead of it, which must
/// not be how a missing caption reaches a run that may transcribe.
#[test]
fn a_captions_only_run_does_not_pass_its_failure_to_one_that_may_transcribe() {
    let sandbox = sandbox(&video());
    sandbox.fake("hang.1", "");
    let spawn = |args: &[&str]| {
        command(&sandbox)
            .args(args)
            .arg(URL)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let wait = |ready: &mut dyn FnMut() -> bool| {
        while !ready() {
            assert!(Instant::now() < deadline, "timed out");
            thread::sleep(Duration::from_millis(5));
        }
    };

    let mut forbidding = spawn(&["--captions-only"]);
    wait(&mut || sandbox.path("fake/calls/1/argv").exists());
    let mut plain = spawn(&[]);
    wait(&mut || plain.try_wait().unwrap().is_some());

    assert!(plain.wait().unwrap().success());
    fs::remove_file(sandbox.path("fake/hang.1")).unwrap();
    assert_eq!(forbidding.wait().unwrap().code(), Some(3));
}

/// The rest of what can go wrong before or while captions are chosen.
#[test]
fn never_falls_back_when_the_request_itself_cannot_be_met() {
    let ambiguous_speech = with(
        json!({ "language": null, "formats": [], "automatic_captions": {
        "en-orig": [{ "ext": "json3" }], "de-orig": [{ "ext": "json3" }],
    } }),
    );
    for (video, flags, status, code) in [
        (
            video(),
            &["--audio-lang", "it"][..],
            3,
            "LANGUAGE_UNAVAILABLE",
        ),
        (ambiguous_speech, &[], 3, "LANGUAGE_UNAVAILABLE"),
        (video(), &["--cookies", "nonesuch"], 2, "INVALID_INPUT"),
        (
            with(json!({ "live_status": "is_live" })),
            &[],
            2,
            "INVALID_INPUT",
        ),
        (
            with(json!({ "duration": "soon" })),
            &[],
            4,
            "EXTRACTION_FAILED",
        ),
    ] {
        let sandbox = sandbox(&video);

        assert_failed(&sandbox, flags, status, code);

        assert_eq!(downloads(&sandbox), Vec::<String>::new(), "{flags:?}");
    }
    let sandbox = sandbox(&video());
    fs::remove_file(sandbox.path("bin/yt-dlp")).unwrap();
    assert_failed(&sandbox, &[], 5, "MISSING_DEPENDENCY");
}
