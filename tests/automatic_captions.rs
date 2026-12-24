//! Falling back to automatic captions and cleaning caption text.

mod support;

use support::{Run, Sandbox};

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

/// Everything after the transcript heading.
fn transcript(run: &Run) -> &str {
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{}", run.stdout);
    run.stdout.split_once("## Transcript\n\n").unwrap().1
}

fn subtitle_calls(sandbox: &Sandbox) -> Vec<Vec<String>> {
    sandbox.calls().into_iter().skip(1).collect()
}

/// A json3 track of `(start_ms, duration_ms, text)` cues.
fn track(cues: &[(u64, u64, &str)]) -> String {
    let events: Vec<_> = cues
        .iter()
        .map(|(start, duration, text)| {
            serde_json::json!({"tStartMs": start, "dDurationMs": duration, "segs": [{"utf8": text}]})
        })
        .collect();
    serde_json::json!({"wireMagic": "pb3", "events": events}).to_string()
}

#[test]
fn reads_rolling_automatic_captions_keeping_every_spoken_repetition() {
    let sandbox = Sandbox::with_fixture("rolling");

    let run = sandbox.run(&["--quiet", URL]);

    assert!(
        run.stdout
            .contains("- Language: en\n- Source: automatic_captions\n"),
        "{}",
        run.stdout
    );
    // The pause before "green" starts a new paragraph.
    assert_eq!(transcript(&run), "no no no no no no no\n\ngreen light\n");
    let calls = subtitle_calls(&sandbox);
    assert_eq!(calls.len(), 1);
    assert!(calls[0].iter().any(|arg| arg == "--write-auto-subs"));
    assert!(!calls[0].iter().any(|arg| arg == "--write-subs"));
}

#[test]
fn prefers_human_captions_over_automatic_ones() {
    let sandbox = Sandbox::with_fixture("talk");

    let run = sandbox.run(&["--quiet", URL]);

    assert!(run.stdout.contains("- Source: manual_captions\n"));
    assert_eq!(subtitle_calls(&sandbox).len(), 1);
}

#[test]
fn falls_back_to_automatic_captions_when_the_human_track_is_empty() {
    for empty in [
        r#"{"wireMagic": "pb3", "events": []}"#.to_owned(),
        r#"{"wireMagic": "pb3"}"#.to_owned(),
        track(&[(0, 1000, " \n "), (1000, 1000, "&nbsp;")]),
    ] {
        let sandbox = Sandbox::with_fixture("talk");
        sandbox.fake("captions.en.json3", &empty);
        sandbox.fake("auto.en-orig.json3", &track(&[(0, 1000, "heard words")]));

        let run = sandbox.run(&["--quiet", URL]);

        assert!(
            run.stdout.contains("- Source: automatic_captions\n"),
            "{empty}"
        );
        assert_eq!(transcript(&run), "heard words\n");
        assert_eq!(subtitle_calls(&sandbox).len(), 2);
    }
}

#[test]
fn does_not_fall_back_when_the_human_track_cannot_be_extracted() {
    for broken in [
        "",
        "<html>blocked</html>",
        r#"{"events": [{"tStartMs": "#,
        r#"{"events": [{"tStartMs": -5, "segs": []}]}"#,
        r#"{"events": {}}"#,
        r#"{"error": "denied"}"#,
    ] {
        let sandbox = Sandbox::with_fixture("talk");
        sandbox.fake("captions.en.json3", broken);
        sandbox.fake("auto.en-orig.json3", &track(&[(0, 1000, "heard words")]));

        let run = sandbox.run(&["--quiet", URL]);

        assert_eq!((run.code, run.stdout.as_str()), (4, ""), "{broken}");
        assert!(
            run.stderr.starts_with("error[EXTRACTION_FAILED]: "),
            "{}",
            run.stderr
        );
        assert_eq!(subtitle_calls(&sandbox).len(), 1, "{broken}");
    }
}

#[test]
fn does_not_fall_back_when_yt_dlp_writes_no_track() {
    let sandbox = Sandbox::with_fixture("talk");
    std::fs::remove_file(sandbox.path("fake/captions.en.json3")).unwrap();
    sandbox.fake("auto.en-orig.json3", &track(&[(0, 1000, "heard words")]));

    let run = sandbox.run(&["--quiet", URL]);

    assert_eq!(run.code, 4);
    assert_eq!(subtitle_calls(&sandbox).len(), 1);
}

#[test]
fn reports_malformed_automatic_captions_as_an_extraction_failure() {
    let sandbox = Sandbox::with_fixture("rolling");
    sandbox.fake("auto.en-orig.json3", "not json");

    let run = sandbox.run(&["--quiet", URL]);

    assert_eq!((run.code, run.stdout.as_str()), (4, ""));
}

#[test]
fn an_empty_automatic_track_is_missing_captions() {
    let sandbox = Sandbox::with_fixture("rolling");
    sandbox.fake("auto.en-orig.json3", &track(&[]));

    let run = sandbox.run(&["--quiet", "--captions-only", URL]);

    assert_eq!((run.code, run.stdout.as_str()), (3, ""));
    assert!(run.stderr.starts_with("error[NO_CAPTIONS]: "));
}

#[test]
fn never_uses_machine_translations_or_other_languages() {
    const TRANSLATED: &str =
        r#"[{"ext": "json3", "url": "https://example.invalid/t?lang=en&tlang=xx"}]"#;
    const ORIGINAL: &str = r#"[{"ext": "json3", "url": "https://example.invalid/t?lang=en"}]"#;
    for info in [
        // Translations into the original language, or with nothing to prove otherwise.
        format!(r#"{{"language": "de", "automatic_captions": {{"de": {TRANSLATED}}}}}"#),
        r#"{"language": "de", "automatic_captions": {"de": []}}"#.to_owned(),
        r#"{"language": "de", "automatic_captions": {"de": [{"ext": "json3"}]}}"#.to_owned(),
        // Speech recognised in another language, such as a dub.
        format!(
            r#"{{"language": "de", "automatic_captions": {{"en-orig": {ORIGINAL}, "en": {ORIGINAL}}}}}"#
        ),
        format!(r#"{{"automatic_captions": {{"fr": {TRANSLATED}}}}}"#),
    ] {
        let sandbox = Sandbox::with_fixture("rolling");
        sandbox.fake("info.json", &info);

        let run = sandbox.run(&["--quiet", "--captions-only", URL]);

        assert_eq!(run.code, 3, "{info}");
        assert_eq!(subtitle_calls(&sandbox).len(), 0, "{info}");
    }
}

#[test]
fn ignores_hls_copies_of_human_subtitles_listed_as_automatic() {
    let hls =
        r#"{"ext": "vtt", "protocol": "m3u8_native", "url": "https://example.invalid/s.m3u8"}"#;
    let translated = r#"{"ext": "json3", "url": "https://example.invalid/t?lang=en&tlang=de"}"#;
    for tracks in [
        format!(r#""de": [{hls}]"#),
        format!(r#""de": [{hls}, {translated}]"#),
        format!(r#""de-orig": [{hls}]"#),
    ] {
        let sandbox = Sandbox::with_fixture("rolling");
        sandbox.fake(
            "info.json",
            &format!(r#"{{"language": "de", "automatic_captions": {{{tracks}}}}}"#),
        );

        let run = sandbox.run(&["--quiet", "--captions-only", URL]);

        assert_eq!(run.code, 3, "{tracks}");
        assert_eq!(subtitle_calls(&sandbox).len(), 0, "{tracks}");
    }
}

#[test]
fn reads_the_json3_entry_listed_after_an_hls_one() {
    let sandbox = Sandbox::with_fixture("rolling");
    sandbox.fake(
        "info.json",
        r#"{"language": "en", "automatic_captions": {"en": [
            {"ext": "vtt", "protocol": "m3u8_native", "url": "https://example.invalid/s.m3u8"},
            {"ext": "json3", "url": "https://example.invalid/t?lang=en"}]}}"#,
    );
    sandbox.fake("auto.en.json3", &track(&[(0, 1000, "words")]));

    let run = sandbox.run(&["--quiet", URL]);

    assert_eq!(transcript(&run), "words\n");
}

#[test]
fn accepts_an_untranslated_track_without_the_orig_label() {
    for language in [r#""language": "yue","#, ""] {
        let sandbox = Sandbox::with_fixture("rolling");
        sandbox.fake(
            "info.json",
            &format!(
                r#"{{{language} "automatic_captions": {{
                    "de": [{{"ext": "json3", "url": "https://example.invalid/t?lang=yue&tlang=de"}}],
                    "yue": [{{"ext": "json3", "url": "https://example.invalid/t?lang=yue"}}]}}}}"#
            ),
        );
        sandbox.fake("auto.yue.json3", &track(&[(0, 1000, "words")]));

        let run = sandbox.run(&["--quiet", URL]);

        assert!(run.stdout.contains("- Language: yue\n"), "{}", run.stdout);
    }
}

#[test]
fn does_not_guess_between_several_recognised_languages() {
    let sandbox = Sandbox::with_fixture("rolling");
    sandbox.fake(
        "info.json",
        r#"{"automatic_captions": {
        "en-orig": [{"ext": "json3"}], "es-orig": [{"ext": "json3"}]}}"#,
    );

    let run = sandbox.run(&["--quiet", URL]);

    assert_eq!(run.code, 3);
    assert!(
        run.stderr.starts_with("error[LANGUAGE_UNAVAILABLE]: "),
        "{}",
        run.stderr
    );
    assert_eq!(subtitle_calls(&sandbox).len(), 0);
}

fn human(cues: &[(u64, u64, &str)], args: &[&str]) -> String {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("captions.en.json3", &track(cues));
    let run = sandbox.run(&[&["--quiet"], args].concat());
    transcript(&run).to_owned()
}

#[test]
fn removes_lines_carried_over_by_rolling_cues() {
    // Each cue scrolls the previous line up and adds one, while both are on screen.
    let cues = [
        (0, 4000, "the tide comes in"),
        (2000, 4000, "the tide comes in\nand goes out"),
        (4000, 4000, "and goes out\ntwice a day"),
    ];

    assert_eq!(
        human(&cues, &[URL]),
        "the tide comes in and goes out twice a day\n"
    );
}

#[test]
fn keeps_legitimately_repeated_wording() {
    for (cues, expected) in [
        // The same line said again, after the first left the screen.
        (
            vec![(0, 1000, "Row, row."), (1000, 1000, "Row, row.")],
            "Row, row. Row, row.",
        ),
        // And while it is still on screen.
        (vec![(0, 2000, "No."), (1000, 2000, "No.")], "No. No."),
        (
            vec![(0, 3000, "no\nno"), (1000, 3000, "no\nno")],
            "no no no no",
        ),
        // A later cue that opens with the previous cue's last line.
        (
            vec![(0, 1000, "we want\nmore"), (1000, 1000, "more\nand more")],
            "we want more more and more",
        ),
        // Words shared across an overlap are not whole carried-over lines.
        (
            vec![
                (0, 2000, "I said never"),
                (1000, 2000, "never say never\nagain"),
            ],
            "I said never never say never again",
        ),
    ] {
        assert_eq!(human(&cues, &[URL]), format!("{expected}\n"), "{cues:?}");
    }
}

#[test]
fn reads_each_line_of_layered_captions_once() {
    // Styled captions, seen on real videos: every cue comes twice, as text and
    // as its outline, padded with zero-width spaces.
    let cues = [
        (
            133,
            1801,
            "\u{200b}\u{200b} \u{200b}I've\u{200b} \n\u{200b}recreated it\u{200b}",
        ),
        (
            133,
            1801,
            "\u{200b}\u{200b} \u{200b}I've\u{200b} \n\u{200b}recreated it\u{200b}",
        ),
        (1934, 1000, "\u{200b}in real life\u{200b}"),
        (1934, 1000, "\u{200b}in real life\u{200b}"),
        // Two lines at the same time that differ are both speech.
        (3000, 1000, "- Yes."),
        (3000, 1000, "- No."),
    ];

    assert_eq!(
        human(&cues, &[URL]),
        "I've recreated it in real life - Yes. - No.\n"
    );
}

#[test]
fn end_times_carry_no_rounding_noise() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("captions.en.json3", &track(&[(31_129, 1668, "a")]));

    let run = sandbox.run(&["--json", URL]);

    assert!(run.stdout.contains(r#""end":32.797,"#), "{}", run.stdout);
}

#[test]
fn decodes_entities_and_normalizes_whitespace_without_changing_words() {
    let cues = [
        (
            0,
            1000,
            "  Tom &amp; Jerry&#39;s\u{a0}\u{a0}&quot;show&quot; ",
        ),
        (1000, 1000, "&gt;&gt; um, uh\t&#x2014; &amp;amp; [Music]"),
    ];

    assert_eq!(
        human(&cues, &[URL]),
        "Tom & Jerry's \"show\" >> um, uh \u{2014} &amp; [Music]\n"
    );
}

#[test]
fn breaks_paragraphs_at_pauses() {
    let cues = [(0, 1000, "one"), (2900, 1000, "two"), (5900, 1000, "three")];

    assert_eq!(human(&cues, &[URL]), "one two\n\nthree\n");
}

#[test]
fn breaks_long_paragraphs_at_the_end_of_a_sentence_or_eventually_anywhere() {
    let sentence = "word ".repeat(30) + "end.";
    let clause = "word ".repeat(30) + "and";
    let cues = |text| -> Vec<(u64, u64, &str)> { (0..8).map(|i| (i * 1000, 1000, text)).collect() };

    let punctuated = human(&cues(&sentence), &[URL]);
    let lengths: Vec<usize> = punctuated
        .trim_end()
        .split("\n\n")
        .map(|p| p.matches("end.").count())
        .collect();
    assert_eq!(lengths, [4, 4]);

    let unpunctuated = human(&cues(&clause), &[URL]);
    let lengths: Vec<usize> = unpunctuated
        .trim_end()
        .split("\n\n")
        .map(|p| p.matches("and").count())
        .collect();
    assert_eq!(lengths, [7, 1]);
}

#[test]
fn raw_prints_the_original_segment_text() {
    let cues = [
        (0, 4000, "Tom &amp;  Jerry"),
        (2000, 4000, "Tom &amp;  Jerry\nrun\u{1b}[2J"),
        (9000, 1000, "\n"),
    ];

    assert_eq!(
        human(&cues, &["--raw", URL]),
        "Tom &amp;  Jerry\nTom &amp;  Jerry\nrun[2J\n"
    );
}

/// Two paragraphs when cleaned, three segments as captured.
const PAUSED: [(u64, u64, &str); 3] = [
    (0, 1000, "Tom &amp;  Jerry"),
    (1000, 1000, "run\nfast"),
    (65_000, 1000, "again"),
];

#[test]
fn timestamps_mark_each_paragraph() {
    assert_eq!(
        human(&PAUSED, &["--timestamps", URL]),
        "[0:00] Tom & Jerry run fast\n\n[1:05] again\n"
    );
}

#[test]
fn raw_with_timestamps_marks_each_original_segment() {
    assert_eq!(
        human(&PAUSED, &["--raw", "--timestamps", URL]),
        "[0:00] Tom &amp;  Jerry\n[0:01] run\nfast\n[1:05] again\n"
    );
}

#[test]
fn json_segments_are_cleaned_unless_raw_is_requested() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("captions.en.json3", &track(&PAUSED));

    for (args, texts) in [
        (
            &["--json", URL] as &[&str],
            ["Tom & Jerry", "run fast", "again"],
        ),
        (
            &["--raw", "--json", URL],
            ["Tom &amp;  Jerry", "run\nfast", "again"],
        ),
    ] {
        let run = sandbox.run(args);

        assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
        let document: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
        assert_eq!(
            document["segments"],
            serde_json::json!([
                {"start": 0.0, "end": 1.0, "text": texts[0]},
                {"start": 1.0, "end": 2.0, "text": texts[1]},
                {"start": 65.0, "end": 66.0, "text": texts[2]},
            ]),
            "{args:?}"
        );
    }
}
