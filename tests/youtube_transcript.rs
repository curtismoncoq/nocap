//! Retrieving a YouTube transcript.

mod support;

use support::Sandbox;

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

const MARKDOWN: &str = "\
# How Tides Work

- Channel: Coastal Science
- Published: 2024-03-07
- Duration: 3:33
- Language: en
- Source: manual_captions
- URL: https://www.youtube.com/watch?v=dQw4w9WgXcQ

## Transcript

The moon pulls on the ocean, and the sun helps a little. That is why tides rise twice a day.
";

#[test]
fn prints_attributable_markdown_from_human_captions() {
    let sandbox = Sandbox::with_fixture("talk");

    let run = sandbox.run(&["--quiet", URL]);

    assert_eq!(run.stderr, "");
    assert_eq!(run.stdout, MARKDOWN);
    assert_eq!(run.code, 0);
}

#[test]
fn runs_yt_dlp_isolated_from_user_settings_and_without_media() {
    let sandbox = Sandbox::with_fixture("talk");

    assert_eq!(sandbox.run(&[URL]).code, 0);

    let calls = sandbox.calls();
    assert_eq!(calls.len(), 2);
    for call in &calls {
        for flag in [
            "--ignore-config",
            "--no-plugin-dirs",
            "--no-cache-dir",
            "--no-cookies",
            "--no-cookies-from-browser",
            "--no-playlist",
        ] {
            assert!(call.iter().any(|arg| arg == flag), "{flag} in {call:?}");
        }
    }
    assert_eq!(calls[0].last().unwrap(), URL);
    assert!(calls[1].iter().any(|arg| arg == "--skip-download"));
}

#[test]
fn removes_temporary_files() {
    let sandbox = Sandbox::with_fixture("talk");

    assert_eq!(sandbox.run(&[URL]).code, 0);

    assert_eq!(std::fs::read_dir(sandbox.path("tmp")).unwrap().count(), 0);
}

#[test]
fn omits_unknown_metadata_and_finds_the_original_language_from_automatic_captions() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake(
        "info.json",
        r#"{"subtitles": {"de": [], "en-GB": []}, "automatic_captions": {"en-orig": [{"ext": "json3"}]}}"#,
    );
    std::fs::rename(
        sandbox.path("fake/captions.en.json3"),
        sandbox.path("fake/captions.en-GB.json3"),
    )
    .unwrap();

    let run = sandbox.run(&["--quiet", "dQw4w9WgXcQ"]);

    assert_eq!(run.stderr, "");
    assert!(
        run.stdout.starts_with(
            "# dQw4w9WgXcQ\n\n- Language: en-GB\n- Source: manual_captions\n\
             - URL: https://www.youtube.com/watch?v=dQw4w9WgXcQ\n\n## Transcript\n"
        ),
        "{}",
        run.stdout
    );
}

#[test]
fn metadata_and_captions_cannot_forge_lines_or_emit_escapes() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake(
        "info.json",
        r#"{"title": "Tides\n- Source: forged\u001b[2J", "language": "en", "subtitles": {"en": []}}"#,
    );

    let run = sandbox.run(&[URL]);

    assert!(run.stdout.starts_with("# Tides - Source: forged[2J\n"));
    assert!(!run.stdout.contains('\u{1b}'));
}

fn assert_failure(sandbox: &Sandbox, args: &[&str], code: i32, error: &str) {
    let run = sandbox.run(&[&["--quiet"], args].concat());
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.starts_with(&format!("error[{error}]: ")),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("\nhint: "), "{}", run.stderr);
    assert_eq!(run.code, code);
}

#[test]
fn fails_when_there_are_no_usable_captions() {
    let sandbox = Sandbox::with_fixture("talk");
    for info in [
        r#"{"language": "en"}"#,
        r#"{"language": "en", "subtitles": {"live_chat": []}}"#,
        // A translation is not a substitute for the original.
        r#"{"language": "en", "subtitles": {"de": []}}"#,
    ] {
        sandbox.fake("info.json", info);
        assert_failure(&sandbox, &["--captions-only", URL], 3, "NO_CAPTIONS");
    }
}

#[test]
fn fails_when_the_caption_track_has_no_text() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("captions.en.json3", r#"{"events": []}"#);
    sandbox.fake("auto.en-orig.json3", r#"{"events": []}"#);

    assert_failure(&sandbox, &["--captions-only", URL], 3, "NO_CAPTIONS");
}

#[test]
fn does_not_guess_between_tracks_when_the_original_language_is_unknown() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("info.json", r#"{"subtitles": {"de": [], "fr": []}}"#);

    assert_failure(&sandbox, &[URL], 3, "LANGUAGE_UNAVAILABLE");
}

#[test]
fn rejects_ongoing_and_upcoming_streams_before_fetching_captions() {
    for status in ["is_live", "is_upcoming"] {
        let sandbox = Sandbox::with_fixture("talk");
        sandbox.fake("info.json", &format!(r#"{{"live_status": "{status}"}}"#));

        assert_failure(&sandbox, &[URL], 2, "INVALID_INPUT");
        assert_eq!(sandbox.calls().len(), 1);
    }
}

#[test]
fn reports_extraction_failure_without_repeating_private_urls() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake(
        "stderr",
        "ERROR: https://example.invalid/signed?token=secret\n",
    );
    sandbox.fake("exit", "1");

    assert_failure(&sandbox, &[URL], 4, "EXTRACTION_FAILED");
    assert!(!sandbox.run(&[URL]).stderr.contains("secret"));
}

#[test]
fn reports_a_missing_yt_dlp() {
    let sandbox = Sandbox::new();
    std::fs::remove_file(sandbox.path("bin/yt-dlp")).unwrap();

    assert_failure(&sandbox, &[URL], 5, "MISSING_DEPENDENCY");
}
