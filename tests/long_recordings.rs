//! Long recordings, ranges, limits and silence, with substitutes for ffmpeg
//! and for inference. The overrides exist only in debug builds.
#![cfg(debug_assertions)]

mod support;

use std::env;
use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use support::{Run, Sandbox};

const NANO: &str = "cohere-transcribe-2.0-nano";

/// The model's weights and what the engine will say; no recording or tools yet.
fn sandbox(engine: Value) -> Sandbox {
    let sandbox = Sandbox::new();
    let snapshot = sandbox.path(
        "hf/hub/models--handy-computer--cohere-transcribe-2.0-nano-gguf/snapshots/1111111111111111111111111111111111111111",
    );
    fs::create_dir_all(&snapshot).unwrap();
    fs::write(
        snapshot.join("cohere-transcribe-2.0-nano-Q8_0.gguf"),
        "tiny nano weights",
    )
    .unwrap();
    sandbox.fake("engine.json", &engine.to_string());
    sandbox
}

fn substitute_tools(sandbox: &Sandbox) {
    for tool in ["ffmpeg", "ffprobe"] {
        symlink(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/support")
                .join(format!("fake-{tool}")),
            sandbox.path("bin").join(tool),
        )
        .unwrap();
    }
}

/// `talk.wav` with `seconds` of sound at `level`, as the substitute tools see
/// it.
fn recording(engine: Value, seconds: usize, level: f32) -> Sandbox {
    let sandbox = sandbox(engine);
    substitute_tools(&sandbox);
    let second = level.to_le_bytes().repeat(16000);
    let mut file = fs::File::create(sandbox.path("work/talk.wav")).unwrap();
    for _ in 0..seconds {
        file.write_all(&second).unwrap();
    }
    sandbox
}

fn run(sandbox: &Sandbox, args: &[&str]) -> Run {
    let output = command(sandbox).args(args).output().unwrap();
    Run {
        code: output.status.code().expect("nocap was killed by a signal"),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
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

fn transcribe(sandbox: &Sandbox, extra: &[&str]) -> Run {
    let args = ["--quiet", "--json", "--model", NANO, "talk.wav"];
    run(sandbox, &[extra, &args].concat())
}

fn document(sandbox: &Sandbox, extra: &[&str]) -> Value {
    let run = transcribe(sandbox, extra);
    assert_eq!(run.code, 0, "{}", run.stderr);
    serde_json::from_str(&run.stdout).unwrap()
}

/// The lengths, in seconds, of what each run of the engine was given.
fn heard(sandbox: &Sandbox) -> Vec<f64> {
    let heard = fs::read_to_string(sandbox.path("fake/engine.json.heard")).unwrap_or_default();
    heard
        .lines()
        .map(|samples| samples.parse::<f64>().unwrap() / 16000.0)
        .collect()
}

/// One piece of speech with a time for every word, relative to its chunk.
fn timed(words: &[(f64, &str)]) -> Value {
    let text: Vec<&str> = words.iter().map(|&(_, word)| word).collect();
    let list: Vec<Value> = words
        .iter()
        .map(|&(start, word)| json!({ "start": start, "end": start + 0.3, "text": word }))
        .collect();
    let (first, last) = (words[0].0, words[words.len() - 1].0 + 0.3);
    json!({ "pieces": [{ "start": first, "end": last, "text": text.join(" "), "words": list }] })
}

/// One piece of speech without word times.
fn untimed(start: f64, end: f64, text: &str) -> Value {
    json!({ "pieces": [{ "start": start, "end": end, "text": text, "words": [] }] })
}

fn text(document: &Value) -> String {
    let segments = document["segments"].as_array().unwrap();
    let texts: Vec<&str> = segments
        .iter()
        .map(|segment| segment["text"].as_str().unwrap())
        .collect();
    texts.join(" ")
}

#[test]
fn a_long_recording_is_heard_in_overlapping_chunks() {
    let sandbox = recording(
        json!({ "calls": [
            untimed(1.0, 2.0, "First."),
            untimed(30.0, 31.0, "Second."),
            untimed(20.0, 21.0, "Third."),
        ] }),
        250,
        0.25,
    );

    let document = document(&sandbox, &[]);

    assert_eq!(heard(&sandbox), [120.0, 120.0, 30.0]);
    assert_eq!(document["duration"], 250.0);
    assert_eq!(
        document["segments"],
        json!([
            { "start": 1.0, "end": 2.0, "text": "First." },
            { "start": 140.0, "end": 141.0, "text": "Second." },
            { "start": 240.0, "end": 241.0, "text": "Third." },
        ])
    );
}

/// The second chunk starts at 110 seconds, so the chunks share 110 to 120.
#[test]
fn words_across_a_seam_are_neither_lost_nor_repeated() {
    let sandbox = recording(
        json!({ "calls": [
            // The last word is cut off by the end of the chunk.
            timed(&[
                (108.0, "We"), (111.0, "said"), (114.0, "no,"), (114.5, "no,"),
                (115.0, "no,"), (115.5, "never"), (116.0, "again"), (119.7, "befo"),
            ]),
            // The first is cut off by its start, and times differ slightly.
            timed(&[
                (0.0, "id"), (4.1, "no,"), (4.55, "no,"), (5.05, "no,"),
                (5.45, "never"), (6.1, "again"), (9.6, "before"), (12.0, "today."),
            ]),
        ] }),
        130,
        0.25,
    );

    let document = document(&sandbox, &[]);

    assert_eq!(
        text(&document),
        "We said no, no, no, never again before today."
    );
}

#[test]
fn speech_without_word_times_is_joined_by_its_words() {
    let sandbox = recording(
        json!({ "calls": [
            untimed(100.0, 120.0, "one two three four five six seven eight nine ten"),
            // Heard again from 110: "six" to "ten", then what follows.
            untimed(0.0, 14.0, "six seven eight nine ten eleven twelve"),
        ] }),
        130,
        0.25,
    );

    let document = document(&sandbox, &[]);

    assert_eq!(
        text(&document),
        "one two three four five six seven eight nine ten eleven twelve"
    );
}

#[test]
fn words_that_do_not_match_are_split_between_the_chunks() {
    let sandbox = recording(
        json!({ "calls": [
            timed(&[(111.0, "early"), (118.0, "lost")]),
            timed(&[(2.0, "other"), (7.0, "late")]),
        ] }),
        130,
        0.25,
    );

    assert_eq!(text(&document(&sandbox, &[])), "early late");
}

#[test]
fn a_range_reads_only_around_itself_and_keeps_the_file_s_times() {
    let sandbox = recording(
        json!({ "pieces": [
            { "start": 1.0, "end": 3.0, "text": "Before.", "words": [] },
            { "start": 8.0, "end": 11.0, "text": "Overlapping.", "words": [] },
            { "start": 12.0, "end": 13.0, "text": "Inside.", "words": [] },
            { "start": 20.0, "end": 21.0, "text": "At the end.", "words": [] },
        ] }),
        100,
        0.25,
    );

    let document = document(&sandbox, &["--start", "50", "--end", "1:00"]);

    // Ten seconds either side, so that speech running into the range is whole.
    assert_eq!(heard(&sandbox), [30.0]);
    assert_eq!(document["duration"], 100.0);
    assert_eq!(
        document["segments"],
        json!([
            { "start": 48.0, "end": 51.0, "text": "Overlapping." },
            { "start": 52.0, "end": 53.0, "text": "Inside." },
        ])
    );
}

#[test]
fn a_truncated_transcript_says_where_to_continue() {
    let sandbox = recording(
        json!({ "pieces": [
            { "start": 1.0, "end": 2.0, "text": "One.", "words": [] },
            { "start": 9.0, "end": 9.5, "text": "Two.", "words": [] },
        ] }),
        20,
        0.25,
    );

    let run = run(
        &sandbox,
        &[
            "--quiet",
            "--max-chars",
            "5",
            "--end",
            "15",
            "--model",
            NANO,
            "talk.wav",
        ],
    );

    assert!(
        run.stdout
            .ends_with("> Truncated by --max-chars. Continue with `--start 9 --end 15`, keeping options such as --lang, --raw and --max-chars.\n"),
        "{}",
        run.stdout
    );
}

#[test]
fn silence_is_not_given_to_the_engine() {
    let sandbox = recording(json!({ "text": "Thank you.", "pieces": [] }), 300, 0.0);

    let json = document(&sandbox, &[]);
    let markdown = run(&sandbox, &["--quiet", "--model", NANO, "talk.wav"]);

    assert_eq!(heard(&sandbox), [] as [f64; 0]);
    assert_eq!(json["segments"], json!([]));
    assert_eq!(json["language"], Value::Null);
    assert_eq!(json["truncated"], false);
    assert_eq!(markdown.code, 0, "{}", markdown.stderr);
    assert!(
        markdown
            .stdout
            .ends_with("\n## Transcript\n\nNo speech was detected.\n"),
        "{}",
        markdown.stdout
    );
}

#[test]
fn text_placed_in_a_silent_stretch_is_dropped() {
    let sandbox = recording(
        json!({ "pieces": [
            { "start": 0.0, "end": 9.0, "text": "Spoken.", "words": [] },
            { "start": 30.0, "end": 60.0, "text": "Thank you.", "words": [] },
        ] }),
        10,
        0.25,
    );
    // A minute of silence after the speech.
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(sandbox.path("work/talk.wav"))
        .unwrap();
    file.write_all(&vec![0; 60 * 64000]).unwrap();

    assert_eq!(text(&document(&sandbox, &[])), "Spoken.");
}

#[test]
fn longer_than_the_limit_needs_transcribe_or_a_shorter_range() {
    let greeting = untimed(1.0, 2.0, "Hello.");
    let sandbox = recording(greeting, 180, 0.25);
    fs::create_dir(sandbox.path("config/nocap")).unwrap();
    fs::write(
        sandbox.path("config/nocap/config.toml"),
        "[transcription]\nmax_duration_minutes = 2\n",
    )
    .unwrap();
    // Refused before the weights are looked at.
    let weights = sandbox.path("hf");
    fs::rename(&weights, sandbox.path("work/weights")).unwrap();

    for flags in [&[][..], &["--start", "30"], &["--end", "150"]] {
        let run = transcribe(&sandbox, flags);

        assert_eq!((run.code, run.stdout.as_str()), (6, ""), "{flags:?}");
        let error: Value = serde_json::from_str(&run.stderr).unwrap();
        assert_eq!(error["error"]["code"], "DURATION_LIMIT", "{flags:?}");
    }
    assert!(!sandbox.path("fake/ffmpeg.argv").exists());

    fs::rename(sandbox.path("work/weights"), &weights).unwrap();
    for flags in [
        &["--transcribe"][..],
        &["--start", "60"],
        &["--start", "30", "--end", "150"],
    ] {
        let run = transcribe(&sandbox, flags);

        assert_eq!(run.code, 0, "{flags:?}: {}", run.stderr);
    }
}

#[test]
fn an_unknown_duration_needs_an_end_or_transcribe() {
    let sandbox = recording(untimed(1.0, 2.0, "Hello."), 4, 0.25);
    sandbox.fake(
        "probe.json",
        r#"{"streams":[{"index":0,"codec_type":"audio"}],"format":{"duration":"N/A"}}"#,
    );

    let refused = transcribe(&sandbox, &["--start", "1"]);
    let bounded = document(&sandbox, &["--end", "3"]);
    let forced = document(&sandbox, &["--transcribe"]);

    assert_eq!(refused.code, 6, "{}", refused.stderr);
    assert_eq!(bounded["duration"], Value::Null);
    assert_eq!(forced["duration"], 4.0);
}

#[test]
fn reads_the_default_audio_stream_and_needs_one() {
    let sandbox = recording(untimed(1.0, 2.0, "Hello."), 4, 0.25);
    let mapped = || {
        let argv = fs::read_to_string(sandbox.path("fake/ffmpeg.argv")).unwrap();
        let argv: Vec<String> = argv.split_terminator('\0').map(String::from).collect();
        let at = argv.iter().position(|arg| arg == "-map").unwrap();
        argv[at + 1].clone()
    };
    let probe = |streams: &str| {
        sandbox.fake("probe.json", &format!(r#"{{"streams":[{streams}]}}"#));
    };
    let video = r#"{"index":0,"codec_type":"video","disposition":{"default":1}}"#;
    let other = r#"{"index":1,"codec_type":"audio","disposition":{"default":0}}"#;
    let chosen = r#"{"index":2,"codec_type":"audio","disposition":{"default":1}}"#;

    probe(&[video, other, chosen].join(","));
    document(&sandbox, &["--transcribe"]);
    assert_eq!(mapped(), "0:2");

    probe(&[video, other].join(","));
    document(&sandbox, &["--transcribe"]);
    assert_eq!(mapped(), "0:1");

    probe(video);
    let silent_film = transcribe(&sandbox, &["--transcribe"]);
    assert_eq!(silent_film.code, 2);
    assert!(
        silent_film.stderr.contains("no audio stream"),
        "{}",
        silent_film.stderr
    );
}

#[test]
fn transcribe_is_refused_for_a_youtube_link() {
    let sandbox = sandbox(json!({}));

    let run = run(&sandbox, &["--transcribe", "dQw4w9WgXcQ"]);

    assert_eq!((run.code, run.stdout.as_str()), (2, ""));
    assert!(
        run.stderr.contains("cannot be transcribed yet"),
        "{}",
        run.stderr
    );
    assert!(sandbox.calls().is_empty());
}

/// The real tools, if this machine has them.
fn installed(tool: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|directory| directory.join(tool))
        .find(|path| path.is_file())
}

/// Seeking in a video lands on keyframes; the times must not.
#[test]
fn times_are_exact_in_video_with_real_ffmpeg() {
    let (Some(ffmpeg), Some(ffprobe)) = (installed("ffmpeg"), installed("ffprobe")) else {
        eprintln!("SKIPPED: ffmpeg is not installed");
        return;
    };
    // The substitute engine reports the first loud sample it was given.
    let sandbox = sandbox(untimed(0.0, 30.0, "Beep."));
    symlink(&ffmpeg, sandbox.path("bin/ffmpeg")).unwrap();
    symlink(&ffprobe, sandbox.path("bin/ffprobe")).unwrap();
    let make = |args: &[&str]| {
        let status = Command::new(&ffmpeg)
            .args(["-nostdin", "-v", "error"])
            .args(args)
            .current_dir(sandbox.path("work"))
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    };
    // A beep from second 25, and keyframes only every 10 seconds.
    let mut beep = vec![0u8; 40 * 32000];
    for (number, sample) in beep[25 * 32000..26 * 32000].chunks_mut(2).enumerate() {
        let level: i16 = if number / 20 % 2 == 0 { 16000 } else { -16000 };
        sample.copy_from_slice(&level.to_le_bytes());
    }
    fs::write(sandbox.path("work/beep.raw"), beep).unwrap();
    make(&[
        "-f",
        "lavfi",
        "-i",
        "color=s=64x64:r=25:d=40",
        "-c:v",
        "mpeg4",
        "-g",
        "250",
        "picture.mp4",
    ]);
    let sound = ["-f", "s16le", "-ar", "16000", "-ac", "1", "-i", "beep.raw"];
    let mux = |before: &[&str], codec: &str, name: &str| {
        let output = ["-c:v", "copy", "-c:a", codec, name];
        make(&[&["-i", "picture.mp4"], before, &sound, &output].concat());
    };
    mux(&[], "copy", "talk.mov");
    // An MPEG-TS starts at a time other than zero.
    mux(&[], "mp2", "talk.ts");
    // The sound starts five seconds into the video, so the beep is at 30.
    mux(&["-itsoffset", "5"], "copy", "late.mkv");

    for (name, beep) in [("talk.mov", 25.0), ("talk.ts", 25.0), ("late.mkv", 30.0)] {
        for start in [None, Some(23.0)] {
            let start_at = start.map(|s: f64| s.to_string());
            let flags: Vec<&str> = start_at.iter().flat_map(|s| ["--start", s]).collect();
            let args = [&flags[..], &["--quiet", "--model", NANO, name]].concat();

            let run = run(&sandbox, &args);

            assert_eq!(run.code, 0, "{name}: {}", run.stderr);
            let loud = fs::read_to_string(sandbox.path("fake/engine.json.loud")).unwrap();
            // Decoding starts ten seconds before the range.
            let from = start.map_or(0.0, |s| s - 10.0);
            let found = from + loud.parse::<f64>().unwrap() / 16000.0;
            assert!((found - beep).abs() < 0.1, "{name} from {from}: {found}");
        }
    }
}
