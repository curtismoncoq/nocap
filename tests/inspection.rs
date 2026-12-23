//! `--info` and `--chapters`: inspecting a video without downloading it.

mod support;

use serde_json::{Value, json};
use support::Sandbox;

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

fn document(sandbox: &Sandbox, args: &[&str]) -> Value {
    let run = sandbox.run(&[args, &["--json", URL]].concat());
    assert_eq!(run.stderr, "");
    assert_eq!(run.code, 0);
    assert_eq!(run.stdout.lines().count(), 1);
    serde_json::from_str(&run.stdout).expect(&run.stdout)
}

fn chapters() -> Value {
    json!([
        {"title": "The moon", "start": 0.0, "end": 95.0},
        {"title": "The sun", "start": 95.0, "end": 213.0},
    ])
}

#[test]
fn info_reports_metadata_chapters_and_tracks_by_type() {
    let sandbox = Sandbox::with_fixture("dubbed");

    assert_eq!(
        document(&sandbox, &["--info"]),
        json!({
            "version": 1,
            "kind": "info",
            "video_id": "dQw4w9WgXcQ",
            "url": URL,
            "title": "How Tides Work",
            "channel": "Coastal Science",
            "published": "2024-03-07",
            "duration": 213.0,
            "linked_time": null,
            "language": "en-US",
            "chapters": chapters(),
            "caption_tracks": [
                {"id": "en", "language": "en", "type": "manual"},
                {"id": "fr", "language": "fr", "type": "manual"},
                {"id": "en", "language": "en", "type": "automatic"},
                {"id": "de", "language": "de", "type": "machine_translation"},
                {"id": "fr", "language": "fr", "type": "machine_translation"},
            ],
            "captions_withheld": false,
            "audio_tracks": [
                {"id": "en-US", "language": "en-US", "type": "original"},
                {"id": "de", "language": "de", "type": "dubbed"},
                {"id": "fr", "language": "fr", "type": "dubbed"},
                {"id": "en-desc", "language": "en", "type": "audio_description"},
            ],
        })
    );
}

#[test]
fn a_single_unmarked_audio_track_is_the_original() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake(
        "info.json",
        r#"{"formats": [{"vcodec": "none", "language": null, "language_preference": -1}]}"#,
    );

    let info = document(&sandbox, &["--info"]);

    assert_eq!(
        info["audio_tracks"],
        json!([{"id": null, "language": null, "type": "original"}])
    );
    assert_eq!(info["language"], Value::Null);
    assert_eq!(info["chapters"], json!([]));
    assert_eq!(info["caption_tracks"], json!([]));
}

#[test]
fn audio_tracks_are_not_guessed_when_none_is_marked_original() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake(
        "info.json",
        r#"{"formats": [{"vcodec": "none", "language": "fr"}, {"vcodec": "none", "language": "de"}]}"#,
    );

    assert_eq!(
        document(&sandbox, &["--info"])["audio_tracks"],
        json!([
            {"id": "de", "language": "de", "type": "unknown"},
            {"id": "fr", "language": "fr", "type": "unknown"},
        ])
    );
}

#[test]
fn info_markdown_counts_machine_translations_instead_of_listing_them() {
    let sandbox = Sandbox::with_fixture("dubbed");

    let run = sandbox.run(&["--quiet", "--info", &format!("{URL}&t=90")]);

    assert_eq!(run.stderr, "");
    assert_eq!(run.code, 0);
    assert_eq!(
        run.stdout,
        "\
# How Tides Work

- Channel: Coastal Science
- Published: 2024-03-07
- Duration: 3:33
- Language: en-US
- URL: https://www.youtube.com/watch?v=dQw4w9WgXcQ
- Linked time: 1:30

## Chapters

1. 0:00-1:35 The moon
2. 1:35-3:33 The sun

## Caption tracks

- manual: en, fr
- automatic: en
- machine_translation: 2 languages, listed by `--info --json`

## Audio tracks

- original: en-US
- dubbed: de, fr
- audio_description: en-desc
"
    );
}

#[test]
fn lists_numbered_chapters() {
    let sandbox = Sandbox::with_fixture("dubbed");

    let run = sandbox.run(&["--quiet", "--chapters", URL]);

    assert_eq!(run.stderr, "");
    assert_eq!(
        run.stdout,
        "\
# How Tides Work

- Channel: Coastal Science
- Published: 2024-03-07
- Duration: 3:33
- Language: en-US
- URL: https://www.youtube.com/watch?v=dQw4w9WgXcQ

## Chapters

1. 0:00-1:35 The moon
2. 1:35-3:33 The sun
"
    );

    let listing = document(&sandbox, &["--chapters"]);
    assert_eq!(listing["kind"], "chapters");
    assert_eq!(listing["chapters"], chapters());
    for absent in ["segments", "caption_tracks", "audio_tracks", "source"] {
        assert_eq!(listing.get(absent), None, "{absent}");
    }
}

#[test]
fn a_video_without_chapters_or_tracks_says_so() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("info.json", r#"{"chapters": null}"#);

    let listed = sandbox.run(&["--quiet", "--chapters", URL]);
    assert!(
        listed.stdout.ends_with("## Chapters\n\nNone.\n"),
        "{listed:?}"
    );

    let info = sandbox.run(&["--quiet", "--info", URL]);
    assert!(
        info.stdout
            .ends_with("## Caption tracks\n\nNone.\n\n## Audio tracks\n\nNone.\n"),
        "{info:?}"
    );
}

#[test]
fn inspects_with_one_metadata_request_and_no_media() {
    for mode in ["--info", "--chapters"] {
        let sandbox = Sandbox::with_fixture("dubbed");

        assert_eq!(sandbox.run(&[mode, URL]).code, 0);

        let calls = sandbox.calls();
        assert_eq!(calls.len(), 1, "{mode}");
        // --dump-single-json makes yt-dlp simulate, so --write-subs writes
        // nothing. Nothing may undo that or ask for a download.
        assert!(calls[0].iter().any(|arg| arg == "--dump-single-json"));
        for download in [
            "--no-simulate",
            "--load-info-json",
            "--write-auto-subs",
            "--paths",
            "--output",
        ] {
            assert!(!calls[0].iter().any(|arg| arg == download), "{download}");
        }
        assert_eq!(std::fs::read_dir(sandbox.path("tmp")).unwrap().count(), 0);
    }
}

#[test]
fn rejects_ongoing_streams_and_conflicting_modes() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("info.json", r#"{"live_status": "is_live"}"#);

    for args in [
        &["--info", URL][..],
        &["--chapters", URL],
        &["--info", "--chapters", URL],
    ] {
        let run = sandbox.run(&[&["--quiet"], args].concat());
        assert_eq!(run.stdout, "");
        assert!(run.stderr.starts_with("error[INVALID_INPUT]: "), "{run:?}");
        assert_eq!(run.code, 2);
    }
}

#[test]
fn transcript_json_includes_chapters() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake(
        "info.json",
        r#"{"language": "en", "subtitles": {"en": []}, "chapters": [
            {"start_time": 0, "title": "The moon", "end_time": 95},
            {"start_time": 95, "title": "The sun", "end_time": 213}]}"#,
    );

    assert_eq!(document(&sandbox, &[])["chapters"], chapters());
}

const WITHHELD: &str = "WARNING: [youtube] x: There are missing subtitles languages because a PO \
                        token was not provided. Subtitles for these languages are missing: en.\n";

fn withheld() -> Sandbox {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("info.json", r#"{"language": "en"}"#);
    sandbox.fake("attempt.1.stderr", WITHHELD);
    sandbox
}

#[test]
fn info_json_says_when_captions_were_withheld() {
    let info = document(&withheld(), &["--info"]);

    assert_eq!(info["captions_withheld"], json!(true));
    assert_eq!(info["caption_tracks"], json!([]));
}

#[test]
fn info_markdown_says_when_captions_were_withheld() {
    let run = withheld().run(&["--quiet", "--info", URL]);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert!(
        run.stdout.contains(
            "## Caption tracks\n\nYouTube withheld captions that need a PO token, \
             so some may be missing.\nNone.\n"
        ),
        "{}",
        run.stdout
    );
}

#[test]
fn the_automatic_track_listed_is_the_one_a_plain_run_reads() {
    let original = r#"[{"ext": "json3", "url": "https://example.invalid/t?lang=en"}]"#;
    let translated = r#"[{"ext": "json3", "url": "https://example.invalid/t?lang=en&tlang=fr"}]"#;
    // No language is stated, a label has nothing readable behind it, and the
    // original language has two variants.
    for language in [r#""language": "en-GB","#, ""] {
        let sandbox = Sandbox::with_fixture("rolling");
        sandbox.fake(
            "info.json",
            &format!(
                r#"{{{language} "automatic_captions": {{
                    "de-orig": [{{"ext": "vtt"}}],
                    "en-GB": {original}, "en-GB-orig": {original}, "en-US": {original},
                    "fr": {translated}}}}}"#
            ),
        );
        for track in ["en-GB-orig", "en-US"] {
            sandbox.fake(
                &format!("auto.{track}.json3"),
                &format!(r#"{{"events": [{{"segs": [{{"utf8": "{track}"}}]}}]}}"#),
            );
        }

        let info = document(&sandbox, &["--info"]);
        let transcript = document(&sandbox, &[]);

        assert_eq!(info["language"], "en-GB", "{language}");
        assert_eq!(transcript["language"], "en-GB", "{language}");
        assert_eq!(
            info["caption_tracks"],
            json!([
                {"id": "en-GB", "language": "en-GB", "type": "automatic"},
                {"id": "fr", "language": "fr", "type": "machine_translation"},
            ]),
            "{language}"
        );
    }
}

#[test]
fn inspection_retries_with_the_same_credentials() {
    for mode in ["--info", "--chapters"] {
        let sandbox = Sandbox::with_fixture("dubbed");
        sandbox.fail_attempt(1, "ERROR: x: HTTP Error 429: Too Many Requests\n");

        let run = sandbox.run(&["--quiet", "--cookies-from-browser", "firefox", mode, URL]);

        assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{mode}");
        let calls = sandbox.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], calls[1]);
        for arg in ["--ignore-config", "--print-traffic", "firefox"] {
            assert!(calls[0].iter().any(|a| a == arg), "{arg}");
        }
    }
}

#[test]
fn inspection_failures_are_classified_and_repeat_nothing() {
    for mode in ["--info", "--chapters"] {
        let sandbox = Sandbox::with_fixture("dubbed");
        sandbox.fake("attempt.1.stdout", "send: b'Cookie: SID=secret'\n");
        sandbox.fail_attempt(1, "ERROR: x: Private video secret\n");

        let run = sandbox.run(&["--json", mode, URL]);

        assert_eq!((run.code, run.stdout.as_str()), (3, ""), "{mode}");
        assert!(!run.stderr.contains("secret"), "{}", run.stderr);
        let error: Value = serde_json::from_str(&run.stderr).unwrap();
        assert_eq!(error["error"]["code"], "AUTH_REQUIRED");
    }
}

#[test]
fn inspection_rejects_transcript_flags_and_subcommands() {
    let sandbox = Sandbox::with_fixture("dubbed");

    for mode in ["--info", "--chapters"] {
        for args in [
            &[mode, "--raw", URL][..],
            &[mode, "--timestamps", URL],
            &[mode, "models", "list"],
            &["models", "list", mode],
            &[mode, "cache", "list"],
            &["cache", "clear", mode],
        ] {
            let run = sandbox.run(args);
            assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{args:?}");
            assert!(run.stderr.starts_with("error[INVALID_INPUT]: "), "{run:?}");
        }
    }
    assert!(sandbox.calls().is_empty());
}
