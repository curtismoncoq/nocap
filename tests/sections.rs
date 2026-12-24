//! Time windows, chapters, linked times and `--max-chars`.

mod support;

use serde_json::{Value, json};
use support::{Run, Sandbox};

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

/// A video with these `(start_ms, duration_ms, text)` cues and chapters.
fn video(cues: &[(u64, u64, &str)], chapters: &[(&str, f64, f64)]) -> Sandbox {
    let sandbox = Sandbox::new();
    let chapters: Vec<Value> = chapters
        .iter()
        .map(|(title, start, end)| json!({"title": title, "start_time": start, "end_time": end}))
        .collect();
    let info = json!({"language": "en", "subtitles": {"en": []}, "chapters": chapters});
    sandbox.fake("info.json", &info.to_string());
    let events: Vec<Value> = cues
        .iter()
        .map(|(start, duration, text)| {
            json!({"tStartMs": start, "dDurationMs": duration, "segs": [{"utf8": text}]})
        })
        .collect();
    let track = json!({"wireMagic": "pb3", "events": events});
    sandbox.fake("captions.en.json3", &track.to_string());
    sandbox
}

/// Four ten-second cues in two chapters.
fn talk() -> Sandbox {
    video(
        &[
            (0, 10_000, "zero."),
            (10_000, 10_000, "ten."),
            (20_000, 10_000, "twenty."),
            (30_000, 10_000, "thirty."),
        ],
        &[("Opening", 0.0, 20.0), ("Closing", 20.0, 40.0)],
    )
}

fn document(sandbox: &Sandbox, args: &[&str]) -> Value {
    let run = sandbox.run(&[&["--json"], args, &[URL]].concat());
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
    serde_json::from_str(&run.stdout).unwrap()
}

fn segments(document: &Value) -> Vec<(f64, f64, String)> {
    document["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["start"].as_f64().unwrap(),
                s["end"].as_f64().unwrap(),
                s["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn texts(sandbox: &Sandbox, args: &[&str]) -> Vec<String> {
    segments(&document(sandbox, args))
        .into_iter()
        .map(|(_, _, text)| text)
        .collect()
}

/// Everything from the first section heading on.
fn body(run: &Run) -> &str {
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    &run.stdout[run.stdout.find("## ").expect(&run.stdout)..]
}

fn assert_invalid(sandbox: &Sandbox, args: &[&str]) -> String {
    let run = sandbox.run(&[&["--json"], args].concat());
    assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{args:?}");
    let error: Value = serde_json::from_str(&run.stderr).expect(&run.stderr);
    assert_eq!(error["error"]["code"], "INVALID_INPUT", "{args:?}");
    error["error"]["message"].as_str().unwrap().to_owned()
}

#[test]
fn start_is_inclusive_end_is_exclusive_and_times_stay_original() {
    let sandbox = talk();

    let window = document(&sandbox, &["--start", "10", "--end", "30"]);

    assert_eq!(
        segments(&window),
        [
            (10.0, 20.0, "ten.".to_owned()),
            (20.0, 30.0, "twenty.".to_owned())
        ]
    );
    assert_eq!(window["truncated"], false);
    assert_eq!(window["continuation_time"], Value::Null);
    // Segments overlapping either edge are included whole.
    assert_eq!(
        texts(&sandbox, &["--start", "9.999", "--end", "20.001"]),
        ["zero.", "ten.", "twenty."]
    );
}

#[test]
fn accepts_seconds_minutes_and_hours() {
    let sandbox = video(
        &[
            (59_000, 1000, "a"),
            (60_000, 1000, "b"),
            (3_723_000, 1000, "c"),
        ],
        &[],
    );

    for start in ["60", "1:00", "0:01:00"] {
        assert_eq!(texts(&sandbox, &["--start", start]), ["b", "c"], "{start}");
    }
    assert_eq!(texts(&sandbox, &["--start", "1:02:03"]), ["c"]);
    assert_eq!(texts(&sandbox, &["--end", "62:03"]), ["a", "b"]);
}

#[test]
fn rejects_invalid_times_and_reversed_windows_without_running_anything() {
    let sandbox = talk();

    for time in [
        "", "-1", "1:60", "1:60:00", "1::2", "1:2:3:4", "ten", "1e3", "inf", "1.5:00",
    ] {
        assert_invalid(&sandbox, &[&format!("--start={time}"), URL]);
    }
    assert_invalid(&sandbox, &["--start", "30", "--end", "30", URL]);
    assert_invalid(&sandbox, &["--end", "0", URL]);
    assert!(sandbox.calls().is_empty());
}

#[test]
fn selects_a_chapter_by_number() {
    let sandbox = talk();

    let run = sandbox.run(&["--quiet", "--chapter", "2", URL]);

    assert_eq!(body(&run), "## Closing\n\ntwenty. thirty.\n");
    assert_eq!(
        segments(&document(&sandbox, &["--chapter", "1"])),
        [
            (0.0, 10.0, "zero.".to_owned()),
            (10.0, 20.0, "ten.".to_owned())
        ]
    );
}

#[test]
fn full_transcripts_have_chapter_headings() {
    let sandbox = talk();

    let run = sandbox.run(&["--quiet", "--timestamps", URL]);

    assert_eq!(
        body(&run),
        "## Opening\n\n[0:00] zero. ten.\n\n## Closing\n\n[0:20] twenty. thirty.\n"
    );
    let raw = sandbox.run(&["--quiet", "--raw", URL]);
    assert_eq!(
        body(&raw),
        "## Opening\n\nzero.\nten.\n\n## Closing\n\ntwenty.\nthirty.\n"
    );
}

#[test]
fn text_overlapping_into_a_chapter_sits_under_its_heading() {
    let sandbox = video(
        &[(8000, 4000, "across"), (12_000, 1000, "inside")],
        &[("One", 0.0, 10.0), ("\n# Two", 10.0, 20.0)],
    );

    let run = sandbox.run(&["--quiet", "--chapter", "2", URL]);

    assert_eq!(body(&run), "## # Two\n\nacross inside\n");
}

#[test]
fn rejects_unknown_chapters() {
    let sandbox = talk();
    for chapter in ["0", "3", "one"] {
        assert_invalid(&sandbox, &["--chapter", chapter, URL]);
    }

    let chapterless = video(&[(0, 1000, "a")], &[]);
    let message = assert_invalid(&chapterless, &["--chapter", "1", URL]);
    assert!(message.contains("no chapters"), "{message}");
}

#[test]
fn starts_at_the_linked_time_only_on_request() {
    let sandbox = talk();
    let link = format!("{URL}&t=20");

    let full = sandbox.run(&["--quiet", &link]);
    assert!(full.stdout.contains("zero."));
    let linked = sandbox.run(&["--quiet", "--from-url-time", &link]);
    assert_eq!(body(&linked), "## Closing\n\ntwenty. thirty.\n");
    let bounded = sandbox.run(&["--quiet", "--from-url-time", "--end", "30", &link]);
    assert_eq!(body(&bounded), "## Closing\n\ntwenty.\n");

    assert_invalid(&sandbox, &["--from-url-time", URL]);
}

#[test]
fn rejects_conflicting_modes() {
    let sandbox = talk();

    for args in [
        &["--chapter", "1", "--start", "5"] as &[&str],
        &["--chapter", "1", "--end", "5"],
        &["--chapter", "1", "--from-url-time"],
        &["--chapter", "1", "--chapters"],
        &["--from-url-time", "--start", "5"],
        &["--info", "--start", "5"],
        &["--info", "--max-chars", "5"],
        &["--chapters", "--end", "5"],
        &["--max-chars", "0"],
    ] {
        assert_invalid(&sandbox, &[args, &[URL]].concat());
    }
    assert!(sandbox.calls().is_empty());
}

#[test]
fn rejects_empty_selections() {
    let sandbox = talk();

    assert_invalid(&sandbox, &["--start", "40", URL]);
}

/// Follows continuation times until the end, returning every page.
fn pages(sandbox: &Sandbox, args: &[&str], max: usize) -> Vec<Vec<(f64, f64, String)>> {
    let max = max.to_string();
    let mut pages = Vec::new();
    let mut start: Option<String> = None;
    loop {
        let mut page_args = [args, &["--max-chars", &max]].concat();
        if let Some(start) = &start {
            page_args.extend(["--start", start]);
        }
        let page = document(sandbox, &page_args);
        pages.push(segments(&page));
        assert!(pages.len() < 100, "no progress: {pages:?}");
        let next = &page["continuation_time"];
        assert_eq!(page["truncated"], !next.is_null());
        if next.is_null() {
            return pages;
        }
        let previous: f64 = start.map_or(-1.0, |s| s.parse().unwrap());
        assert!(next.as_f64().unwrap() > previous, "{pages:?}");
        start = Some(next.to_string());
    }
}

fn length(page: &[(f64, f64, String)]) -> usize {
    page.iter().map(|(_, _, text)| text.chars().count()).sum()
}

#[test]
fn truncates_between_segments_and_says_how_to_continue() {
    let sandbox = talk();

    let page = document(&sandbox, &["--max-chars", "12"]);

    assert_eq!(texts(&sandbox, &["--max-chars", "12"]), ["zero.", "ten."]);
    assert_eq!(page["truncated"], true);
    assert_eq!(page["continuation_time"], json!(20.0));
    let run = sandbox.run(&["--quiet", "--max-chars", "12", URL]);
    assert_eq!(
        body(&run),
        "## Opening\n\nzero. ten.\n\n> Truncated by --max-chars. Continue with `--start 20`, keeping options such as --lang, --raw and --max-chars.\n"
    );
    let chapter = sandbox.run(&["--quiet", "--chapter", "1", "--max-chars", "5", URL]);
    assert!(
        chapter
            .stdout
            .ends_with("Continue with `--start 10 --end 20`, keeping options such as --lang, --raw and --max-chars.\n"),
        "{}",
        chapter.stdout
    );
}

#[test]
fn a_limit_does_not_drop_text_running_into_the_window_unsaid() {
    let sandbox = video(&[(0, 10_000, "first"), (10_000, 10_000, "second")], &[]);

    let page = document(&sandbox, &["--start", "5", "--max-chars", "6"]);

    assert_eq!(segments(&page), [(0.0, 10.0, "first".to_owned())]);
    assert_eq!(page["truncated"], true);
    assert_eq!(page["continuation_time"], json!(10.0));
    let rest = document(&sandbox, &["--start", "10", "--max-chars", "6"]);
    assert_eq!(segments(&rest), [(10.0, 20.0, "second".to_owned())]);
    assert_eq!(rest["truncated"], false);
}

#[test]
fn captions_already_overlapping_at_the_start_are_all_paged_through() {
    let sandbox = video(
        &[
            (0, 10_000, "alpha"),
            (2_000, 8_000, "bravo"),
            (10_000, 5_000, "delta"),
        ],
        &[],
    );

    let mut shown = Vec::new();
    let mut start = json!(5);
    while !start.is_null() {
        let page = document(
            &sandbox,
            &["--start", &start.to_string(), "--max-chars", "5"],
        );
        shown.extend(segments(&page).into_iter().map(|(_, _, text)| text));
        assert!(shown.len() < 10, "no progress: {shown:?}");
        start = page["continuation_time"].clone();
    }

    assert_eq!(shown, ["alpha", "bravo", "delta"]);
}

#[test]
fn a_limit_that_fits_everything_is_not_truncation() {
    let sandbox = talk();

    let page = document(&sandbox, &["--max-chars", "23"]);

    assert_eq!(segments(&page).len(), 4);
    assert_eq!(page["truncated"], false);
    assert_eq!(page["continuation_time"], Value::Null);
}

#[test]
fn paging_returns_every_segment_of_the_full_transcript() {
    let sandbox = talk();
    let full = segments(&document(&sandbox, &[]));

    for max in [7, 12, 23] {
        assert_eq!(pages(&sandbox, &[], max).concat(), full, "{max}");
    }
}

#[test]
fn paging_splits_a_segment_longer_than_the_limit_without_losing_text() {
    let long = "abcdefghij klmnopqrst uvwxyz";
    let sandbox = video(
        &[(0, 1000, "one"), (1000, 7000, long), (8000, 1000, "two")],
        &[],
    );

    for max in [3, 10, 28] {
        let pages = pages(&sandbox, &[], max);

        assert!(pages.iter().all(|page| length(page) <= max), "{max}");
        let all: String = pages.concat().into_iter().map(|(_, _, t)| t).collect();
        assert_eq!(all, format!("one{long}two"), "{max}");
        // Pieces keep their segment's times.
        for (start, end, text) in pages.concat() {
            if long.contains(&text) && text != "one" {
                assert_eq!((start, end), (1000.0 / 1000.0, 8.0), "{text}");
            }
        }
    }
}

#[test]
fn paging_overlapping_segments_makes_progress_and_only_repeats_them() {
    // Every cue overlaps the next ones, as raw rolling captions do; two start
    // together and one outlasts several.
    let cues = [
        (0, 20_000, "alpha"),
        (1000, 3000, "bravo"),
        (2000, 3000, "charlie"),
        (2000, 3000, "delta"),
        (3000, 3000, "echo is much longer than the others"),
        (3000, 0, "zero length"),
        (4000, 3000, "foxtrot"),
    ];
    let sandbox = video(&cues, &[]);
    let full = segments(&document(&sandbox, &["--raw"]));

    for max in [1, 5, 12, 34, 40] {
        let pages = pages(&sandbox, &["--raw"], max);

        assert!(pages.iter().all(|page| length(page) <= max), "{max}");
        // Drop the overlapping segments repeated at the top of a page, then
        // join the pieces of split segments.
        let mut seen: Vec<(f64, f64, String)> = Vec::new();
        for page in &pages {
            let mut fresh = false;
            for (start, end, text) in page {
                let whole = cues.iter().any(|cue| cue.2 == text);
                if !fresh && whole && seen.iter().any(|s| s.2 == *text) {
                    continue;
                }
                fresh = true;
                seen.push((*start, *end, text.clone()));
            }
        }
        let joined =
            |s: &[(f64, f64, String)]| -> String { s.iter().map(|s| s.2.as_str()).collect() };
        assert_eq!(joined(&seen), joined(&full), "{max}: {pages:?}");
    }
}

#[test]
fn counts_characters_and_never_splits_one() {
    // e + combining accent, a family joined by zero-width joiners, a flag.
    let pieces = ["é", "e\u{301}", "👨\u{200d}👩\u{200d}👧", "🇫🇷", "漢"];
    let text = pieces.concat();
    let sandbox = video(&[(0, 60_000, &text)], &[]);

    // "é" and "e\u{301}" are 3 characters but 5 bytes.
    assert_eq!(texts(&sandbox, &["--max-chars", "3"]), ["é\u{65}\u{301}"]);
    for max in [1, 3, 7] {
        let parts: Vec<String> = pages(&sandbox, &[], max)
            .concat()
            .into_iter()
            .map(|(_, _, t)| t)
            .collect();

        assert_eq!(parts.concat(), text, "{max}");
        for part in parts {
            // Only a character longer than the whole limit may exceed it.
            assert!(
                part.chars().count() <= max || pieces.contains(&part.as_str()),
                "{max}: {part}"
            );
            let mut rest = part.as_str();
            while !rest.is_empty() {
                let piece = pieces.iter().find(|p| rest.starts_with(**p));
                rest = &rest[piece.expect("a character was split").len()..];
            }
        }
    }
}

#[test]
fn paging_a_window_stays_inside_it() {
    let long = "a segment running well past the end of the window";
    let sandbox = video(&[(0, 100_000, long), (100_000, 1000, "after")], &[]);

    let pages = pages(&sandbox, &["--end", "5"], 10);

    let all: String = pages.concat().into_iter().map(|(_, _, t)| t).collect();
    assert_eq!(all, long);
}

#[test]
fn a_character_longer_than_the_limit_is_returned_alone_and_passed() {
    let family = "👨\u{200d}👩\u{200d}👧";
    let sandbox = video(&[(0, 1000, family), (1000, 1000, "a")], &[]);

    let pages = pages(&sandbox, &[], 1);

    assert_eq!(
        pages.concat(),
        [(0.0, 1.0, family.to_owned()), (1.0, 2.0, "a".to_owned())]
    );
}

#[test]
fn a_range_of_requested_captions_is_limited_and_continues() {
    let sandbox = talk();
    sandbox.fake(
        "info.json",
        r#"{"language": "en", "subtitles": {"en": [], "fr": []}}"#,
    );
    let cue = |start: u64, text: &str| json!({"tStartMs": start, "dDurationMs": 10_000, "segs": [{"utf8": text}]});
    let track = json!({"wireMagic": "pb3", "events": [
        cue(0, "zéro."), cue(10_000, "dix."), cue(20_000, "vingt &amp; un."), cue(30_000, "trente."),
    ]});
    sandbox.fake("captions.fr.json3", &track.to_string());
    let range = [
        "--lang",
        "fr",
        "--start",
        "10",
        "--end",
        "30",
        "--max-chars",
    ];

    let page = document(&sandbox, &[&range[..], &["8"]].concat());
    assert_eq!(page["language"], "fr");
    assert_eq!(segments(&page), [(10.0, 20.0, "dix.".to_owned())]);
    assert_eq!(page["truncated"], true);
    assert_eq!(page["continuation_time"], 20.0);

    // The same on the original text and on the original audio.
    let raw = [
        &range[..],
        &["13", "--raw", "--audio-lang", "en", "--no-cache"],
    ]
    .concat();
    sandbox.fake(
        "info.json",
        r#"{"language": "en", "subtitles": {"en": [], "fr": []},
            "formats": [{"vcodec": "none", "language": "en"}]}"#,
    );
    assert_eq!(texts(&sandbox, &raw), ["dix."]);

    // Format and timestamps come from the configuration.
    std::fs::create_dir_all(sandbox.path("config/nocap")).unwrap();
    let config = sandbox.path("config/nocap/config.toml");
    std::fs::write(&config, "[output]\ntimestamps = true\n").unwrap();
    let run = sandbox.run(&[&["--quiet"], &range[..], &["8", URL]].concat());
    assert!(
        body(&run).ends_with(
            "[0:10] dix.\n\n> Truncated by --max-chars. Continue with `--start 20 --end 30`, keeping options such as --lang, --raw and --max-chars.\n"
        ),
        "{}",
        run.stdout
    );
    std::fs::write(&config, "[output]\nformat = 'json'\n").unwrap();
    let run = sandbox.run(&[&range[..], &["8", URL]].concat());
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert_eq!(serde_json::from_str::<Value>(&run.stdout).unwrap(), page);
}

#[test]
fn selection_flags_mix_with_neither_inspection_nor_subcommands() {
    let sandbox = talk();

    for flag in [
        &["--start", "1"][..],
        &["--end", "2"],
        &["--chapter", "1"],
        &["--from-url-time"],
        &["--max-chars", "5"],
    ] {
        for args in [
            [&["--info"], flag, &[URL]].concat(),
            [&["--chapters"], flag, &[URL]].concat(),
            [flag, &["setup"]].concat(),
            [&["setup"], flag].concat(),
            [flag, &["models", "list"]].concat(),
            [&["models", "list"], flag].concat(),
            [&["models", "recommend"], flag].concat(),
            [&["models", "pull", "cohere-2-nano"], flag].concat(),
            [&["models", "remove", "cohere-2-nano"], flag].concat(),
            [flag, &["cache", "list"]].concat(),
            [&["cache", "list"], flag].concat(),
            [&["cache", "clear"], flag].concat(),
        ] {
            assert_invalid(&sandbox, &args);
        }
    }
    assert!(sandbox.calls().is_empty());
}
