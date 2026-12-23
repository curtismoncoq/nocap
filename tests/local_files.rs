//! Local recordings, with substitutes for ffmpeg and for inference. The
//! overrides exist only in debug builds.
#![cfg(debug_assertions)]

mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use support::{Run, Sandbox};

const NANO: &str = "cohere-transcribe-2.0-nano";
/// What the fixture catalog says its tiny weights are.
const WEIGHTS: &str = "tiny nano weights";
/// Two seconds of 16 kHz mono `f32`, which the substitute ffmpeg passes on.
static AUDIO: [u8; 2 * 16000 * 4] = loud();

/// A constant level of 0.25, far from silent.
const fn loud<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    let mut at = 0;
    while at < N {
        (bytes[at + 2], bytes[at + 3]) = (0x80, 0x3e);
        at += 4;
    }
    bytes
}

/// A recording, its model's weights, ffmpeg and what the engine will say.
fn sandbox(engine: Value) -> Sandbox {
    let sandbox = Sandbox::new();
    for tool in ["ffmpeg", "ffprobe"] {
        symlink(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/support")
                .join(format!("fake-{tool}")),
            sandbox.path("bin").join(tool),
        )
        .unwrap();
    }
    let snapshot = sandbox.path(
        "hf/hub/models--handy-computer--cohere-transcribe-2.0-nano-gguf/snapshots/1111111111111111111111111111111111111111",
    );
    fs::create_dir_all(&snapshot).unwrap();
    fs::write(
        snapshot.join("cohere-transcribe-2.0-nano-Q8_0.gguf"),
        WEIGHTS,
    )
    .unwrap();
    fs::write(sandbox.path("work/team call.m4a"), AUDIO).unwrap();
    sandbox.fake("engine.json", &engine.to_string());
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

const ARGS: [&str; 4] = ["--quiet", "--model", NANO, "team call.m4a"];

fn transcribe(sandbox: &Sandbox, extra: &[&str]) -> Run {
    run(sandbox, &[extra, &ARGS].concat())
}

fn segments(sandbox: &Sandbox) -> Value {
    let run = transcribe(sandbox, &["--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    serde_json::from_str::<Value>(&run.stdout).unwrap()["segments"].clone()
}

/// The samples the engine was given, if it was loaded and run at all.
fn heard(sandbox: &Sandbox) -> Option<String> {
    fs::read_to_string(sandbox.path("fake/engine.json.heard")).ok()
}

fn piece(start: f64, end: f64, text: &str, words: &[(f64, f64, &str)]) -> Value {
    let words: Vec<Value> = words
        .iter()
        .map(|(start, end, text)| json!({ "start": start, "end": end, "text": text }))
        .collect();
    json!({ "start": start, "end": end, "text": text, "words": words })
}

fn said(pieces: &[Value]) -> Value {
    let text: Vec<&str> = pieces.iter().map(|p| p["text"].as_str().unwrap()).collect();
    json!({ "text": text.join(" "), "pieces": pieces })
}

fn greeting() -> Value {
    said(&[piece(0.0, 1.5, "Hello there.", &[])])
}

#[test]
fn renders_a_recording_as_markdown() {
    let sandbox = sandbox(json!({
        "language": "en",
        "text": "Hello there.",
        "pieces": [piece(0.0, 1.5, "Hello there.", &[])],
    }));

    let run = transcribe(&sandbox, &[]);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert_eq!(
        run.stdout,
        format!(
            "# team call.m4a\n\n- Duration: 0:02\n- Language: en\n\
             - Source: local_transcription\n- Model: {NANO}\n\n## Transcript\n\nHello there.\n"
        )
    );
    assert_eq!(heard(&sandbox).unwrap(), "32000");
    let argv = fs::read_to_string(sandbox.path("fake/ffmpeg.argv")).unwrap();
    let argv: Vec<&str> = argv.split_terminator('\0').collect();
    let has = |pair: [&str; 2]| argv.windows(2).any(|window| window == pair);
    assert!(has(["-i", "file:team call.m4a"]), "{argv:?}");
    assert!(has(["-ar", "16000"]) && has(["-ac", "1"]) && has(["-f", "f32le"]));
    assert!(sandbox.calls().is_empty());
}

#[test]
fn json_has_nulls_for_what_a_file_does_not_have() {
    let sandbox = sandbox(greeting());

    let run = run(
        &sandbox,
        &["--json", "--model", "cohere-2-nano", "team call.m4a"],
    );

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert_eq!(
        serde_json::from_str::<Value>(&run.stdout).unwrap(),
        json!({
            "version": 1, "kind": "transcript", "video_id": null, "url": null,
            "title": "team call.m4a", "channel": null, "published": null,
            "duration": 2.0, "linked_time": null, "language": null,
            "source": "local_transcription", "model": NANO, "caption_track": null,
            "audio_track": null, "chapters": [],
            "segments": [{ "start": 0.0, "end": 1.5, "text": "Hello there." }],
            "truncated": false, "continuation_time": null,
        })
    );
}

#[test]
fn a_file_named_like_a_video_id_is_the_file() {
    let sandbox = sandbox(greeting());
    fs::write(sandbox.path("work/dQw4w9WgXcQ"), AUDIO).unwrap();

    let run = run(&sandbox, &["--quiet", "--model", NANO, "dQw4w9WgXcQ"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.starts_with("# dQw4w9WgXcQ\n"));
    assert!(sandbox.calls().is_empty());
}

#[test]
fn groups_timed_words_into_sentences_keeping_the_original_text() {
    let sandbox = sandbox(said(&[piece(
        0.0,
        35.0,
        "\"Hi,\" she said. It costs $5 – really! And then",
        &[
            (0.5, 0.8, "\"Hi,\""),
            (0.9, 1.0, "she"),
            (1.0, 1.4, "said."),
            (2.0, 2.2, "It"),
            (2.2, 2.5, "costs"),
            (2.5, 2.9, "$5"),
            // The dash has no row of its own.
            (3.0, 3.6, "really!"),
            (4.0, 4.2, "And"),
            (4.2, 4.5, "then"),
        ],
    )]));

    assert_eq!(
        segments(&sandbox),
        json!([
            { "start": 0.5, "end": 1.4, "text": "\"Hi,\" she said." },
            { "start": 2.0, "end": 3.6, "text": "It costs $5 – really!" },
            { "start": 4.0, "end": 4.5, "text": "And then" },
        ])
    );
}

#[test]
fn a_pause_ends_a_segment_and_text_without_spaces_stays_that_way() {
    let sandbox = sandbox(said(&[piece(
        0.0,
        9.0,
        "你好。再见",
        &[
            (0.0, 0.2, "你"),
            (0.2, 0.4, "好"),
            (0.5, 0.7, "再"),
            (5.0, 5.2, "见"),
        ],
    )]));

    assert_eq!(
        segments(&sandbox),
        json!([
            { "start": 0.0, "end": 0.4, "text": "你好。" },
            { "start": 0.5, "end": 0.7, "text": "再" },
            { "start": 5.0, "end": 5.2, "text": "见" },
        ])
    );
}

#[test]
fn never_loses_speech_that_has_no_word_times() {
    let sandbox = sandbox(said(&[
        piece(0.0, 35.0, "No words at all here.", &[]),
        piece(
            35.0,
            70.0,
            "Some words are missing.",
            &[(36.0, 36.5, "Some")],
        ),
        piece(70.0, 90.0, "Start is missing.", &[(72.0, 73.0, "missing.")]),
        piece(90.0, 99.0, "Other words.", &[(91.0, 92.0, "Another")]),
    ]));

    assert_eq!(
        segments(&sandbox),
        json!([
            { "start": 0.0, "end": 35.0, "text": "No words at all here." },
            { "start": 35.0, "end": 70.0, "text": "Some words are missing." },
            { "start": 70.0, "end": 90.0, "text": "Start is missing." },
            { "start": 90.0, "end": 99.0, "text": "Other words." },
        ])
    );
}

#[test]
fn text_without_any_segment_covers_the_whole_recording() {
    let sandbox = sandbox(json!({ "text": " Just text. ", "pieces": [] }));

    assert_eq!(
        segments(&sandbox),
        json!([{ "start": 0.0, "end": 2.0, "text": "Just text." }])
    );
}

#[test]
fn raw_and_timestamps_apply_to_local_transcripts() {
    let sandbox = sandbox(said(&[
        piece(0.0, 0.5, "One.", &[]),
        piece(9.0, 9.5, "Two.", &[]),
    ]));

    let timed = transcribe(&sandbox, &["--timestamps"]);
    let raw = transcribe(&sandbox, &["--raw"]);

    assert!(timed.stdout.ends_with("\n[0:00] One.\n\n[0:09] Two.\n"));
    assert!(raw.stdout.ends_with("\nOne.\nTwo.\n"), "{}", raw.stdout);
}

#[test]
fn an_engine_failure_is_never_a_partial_success() {
    let sandbox = sandbox(json!({ "error": "output truncated before end-of-stream" }));

    let run = transcribe(&sandbox, &["--json"]);

    assert_eq!((run.code, run.stdout.as_str()), (6, ""));
    let error: Value = serde_json::from_str(&run.stderr).unwrap();
    assert_eq!(error["error"]["code"], "TRANSCRIPTION_FAILED");
}

#[test]
fn reports_what_is_missing_before_loading_anything() {
    fn check(args: &[&str], breaking: fn(&Sandbox), code: i32, error: &str, says: &str) {
        let sandbox = sandbox(greeting());
        breaking(&sandbox);

        let run = run(&sandbox, &[&["--quiet"], args].concat());

        assert_eq!((run.code, run.stdout.as_str()), (code, ""), "{error}");
        assert!(
            run.stderr.starts_with(&format!("error[{error}]: ")),
            "{}",
            run.stderr
        );
        assert!(run.stderr.contains(says), "{says}: {}", run.stderr);
        assert_eq!(heard(&sandbox), None, "{error}");
    }
    let with_model = ["--model", NANO, "team call.m4a"];

    check(
        &["--model", "nope", "team call.m4a"],
        |_| {},
        2,
        "INVALID_INPUT",
        "nope",
    );
    check(
        &["--model", NANO, "."],
        |_| {},
        2,
        "INVALID_INPUT",
        "not a file",
    );
    check(
        &with_model,
        |sandbox| {
            fs::remove_dir_all(sandbox.path("hf")).unwrap();
            fs::create_dir(sandbox.path("config/nocap")).unwrap();
            fs::write(
                sandbox.path("config/nocap/config.toml"),
                "[models]\nauto_download = false\n",
            )
            .unwrap();
        },
        5,
        "MODEL_UNAVAILABLE",
        "nocap models pull cohere-transcribe-2.0-nano",
    );
    check(
        &with_model,
        |sandbox| fs::remove_file(sandbox.path("bin/ffmpeg")).unwrap(),
        5,
        "MISSING_DEPENDENCY",
        "ffmpeg",
    );
    check(
        &with_model,
        |sandbox| fs::write(sandbox.path("work/team call.m4a"), "not audio").unwrap(),
        2,
        "INVALID_INPUT",
        "audio",
    );
    check(
        &with_model,
        |sandbox| fs::write(sandbox.path("work/team call.m4a"), "").unwrap(),
        2,
        "INVALID_INPUT",
        "audio",
    );
}

#[test]
fn files_cannot_be_inspected() {
    for flag in ["--info", "--chapters"] {
        let sandbox = sandbox(greeting());

        let run = run(&sandbox, &[flag, "team call.m4a"]);

        assert_eq!(run.code, 2, "{flag}");
        assert!(sandbox.calls().is_empty());
    }
}

#[test]
fn leaves_no_temporary_files_and_keeps_nothing_about_the_recording() {
    let sandbox = sandbox(greeting());

    let run = transcribe(&sandbox, &[]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(fs::read_dir(sandbox.path("tmp")).unwrap().count(), 0);
    assert_eq!(fs::read(sandbox.path("work/team call.m4a")).unwrap(), AUDIO);
    // Only the digest record of the weights.
    let cached: Vec<_> = fs::read_dir(sandbox.path("cache/nocap"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(cached, ["verified"]);
}

fn hint(sandbox: &Sandbox) -> Option<String> {
    fs::read_to_string(sandbox.path("fake/engine.json.hint")).ok()
}

#[test]
fn lang_hints_the_engine_with_the_code_the_model_advertises() {
    for (given, hinted) in [
        (None, None),
        (Some("fr"), Some("fr")),
        (Some("en-US"), Some("en")),
    ] {
        let sandbox = sandbox(greeting());
        let flags: Vec<&str> = given.iter().flat_map(|code| ["--lang", code]).collect();

        let run = transcribe(&sandbox, &flags);

        assert_eq!(run.code, 0, "{}", run.stderr);
        assert_eq!(hint(&sandbox).as_deref(), hinted, "{given:?}");
    }
}

#[test]
fn rejects_what_a_file_cannot_honour_before_loading_anything() {
    for (flags, says) in [
        (&["--lang", "de"][..], "one of en, fr"),
        (&["--lang", "english"], "one of en, fr"),
        (&["--audio-lang", "en"], "--audio-lang"),
        (&["--chapter", "1"], "--chapter"),
        (&["--from-url-time"], "--from-url-time"),
        (&["--cookies", "c.txt"], "--cookies"),
        (&["--cookies-from-browser", "firefox"], "--cookies"),
        (&["--start", "1", "--end", "1"], "ends before it starts"),
        (&["--start", "2"], "after the recording ends"),
        (&["--refresh"], "--refresh"),
    ] {
        let sandbox = sandbox(greeting());

        let run = transcribe(&sandbox, flags);

        assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{flags:?}");
        assert!(
            run.stderr.starts_with("error[INVALID_INPUT]: ") && run.stderr.contains(says),
            "{flags:?}: {}",
            run.stderr
        );
        assert_eq!(heard(&sandbox), None, "{flags:?}");
    }
}

#[test]
fn max_chars_limits_a_local_transcript_after_inference() {
    let sandbox = sandbox(said(&[
        piece(0.0, 0.5, "One.", &[]),
        piece(9.0, 9.5, "Two.", &[]),
    ]));

    let markdown = transcribe(&sandbox, &["--max-chars", "5"]);
    let json = transcribe(&sandbox, &["--max-chars", "5", "--json"]);

    assert!(
        markdown
            .stdout
            .ends_with("\nOne.\n\n> Truncated by --max-chars. Continue with `--start 9`, keeping options such as --lang, --raw and --max-chars.\n"),
        "{}",
        markdown.stdout
    );
    let json: Value = serde_json::from_str(&json.stdout).unwrap();
    assert_eq!(
        json["segments"],
        json!([{ "start": 0.0, "end": 0.5, "text": "One." }])
    );
    assert_eq!(json["truncated"], true);
    assert_eq!(json["continuation_time"], 9.0);
    assert_eq!(heard(&sandbox).unwrap(), "32000");
}

#[test]
fn configured_output_applies_to_files_and_configured_cookies_do_not() {
    let sandbox = sandbox(greeting());
    fs::create_dir(sandbox.path("config/nocap")).unwrap();
    fs::write(
        sandbox.path("config/nocap/config.toml"),
        "[output]\nformat = \"json\"\n[auth]\ncookies = \"missing.txt\"\n",
    )
    .unwrap();

    let run = transcribe(&sandbox, &[]);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let json: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(json["source"], "local_transcription");
}

#[test]
fn model_is_not_ignored_for_a_youtube_link() {
    let sandbox = sandbox(greeting());

    let run = run(&sandbox, &["--model", NANO, "dQw4w9WgXcQ"]);

    assert_eq!((run.code, run.stdout.as_str()), (2, ""));
    assert!(
        run.stderr.contains("--model is only for local files"),
        "{}",
        run.stderr
    );
    assert!(sandbox.calls().is_empty());
}

#[test]
fn an_unrunnable_ffprobe_is_a_missing_dependency() {
    let sandbox = sandbox(greeting());
    fs::remove_file(sandbox.path("bin/ffprobe")).unwrap();

    let run = transcribe(&sandbox, &[]);

    assert_eq!(run.code, 5, "{}", run.stderr);
    assert!(run.stderr.contains("ffprobe"), "{}", run.stderr);
    assert_eq!(heard(&sandbox), None);
}

#[test]
fn files_are_neither_read_from_nor_written_to_the_transcript_cache() {
    let sandbox = sandbox(greeting());
    for flags in [&[][..], &["--no-cache"]] {
        sandbox.fake("engine.json", &greeting().to_string());
        assert_eq!(transcribe(&sandbox, flags).code, 0, "{flags:?}");
        sandbox.fake("engine.json", &json!({ "text": "Again." }).to_string());

        let again = transcribe(&sandbox, flags);

        assert!(again.stdout.ends_with("\nAgain.\n"), "{}", again.stdout);
        assert!(!sandbox.path("cache/nocap/transcripts").exists());
    }
}
