//! Which cached transcription may answer a request. The overrides for
//! substitute inference exist only in debug builds.
#![cfg(debug_assertions)]

mod support;

use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use serde_json::{Value, json};
use support::Sandbox;
use support::speech::*;

const CACHE: &str = "cache/nocap/transcripts";
const OPT_IN: &str = "[cache]\nlocal_files = true\n";
const FILE: &str = "talk.m4a";

fn text(document: &Value) -> String {
    let segments = document["segments"].as_array().unwrap();
    let texts: Vec<&str> = segments
        .iter()
        .map(|s| s["text"].as_str().unwrap())
        .collect();
    texts.join(" ")
}

/// The text of a successful run, and whether it took an inference.
fn ask(sandbox: &Sandbox, args: &[&str]) -> (String, bool) {
    let before = inferences(sandbox);
    let document = document(sandbox, args);
    (text(&document), inferences(sandbox) > before)
}

/// What the engine says from now on.
fn say(sandbox: &Sandbox, text: &str) {
    engine(sandbox, said(Some("en"), &[(0.5, text)]));
}

/// Every cached file but the locks.
fn files(sandbox: &Sandbox) -> Vec<PathBuf> {
    let videos = fs::read_dir(sandbox.path(CACHE));
    let mut files: Vec<PathBuf> = videos
        .into_iter()
        .flatten()
        .flat_map(|video| fs::read_dir(video.unwrap().path()).unwrap())
        .map(|file| file.unwrap().path())
        .filter(|path| path.extension().is_some_and(|kind| kind != "lock"))
        .collect();
    files.sort();
    files
}

fn transcriptions(sandbox: &Sandbox) -> Vec<PathBuf> {
    let mut files = files(sandbox);
    files.retain(|path| {
        let name = path.file_name().unwrap().to_str().unwrap();
        name.starts_with("transcription.")
    });
    files
}

/// Take away everything but the cache: weights, audio tools and the network.
fn strip(sandbox: &Sandbox) {
    fs::remove_dir_all(sandbox.path("hf/hub")).unwrap();
    for tool in ["yt-dlp", "ffmpeg", "ffprobe"] {
        fs::remove_file(sandbox.path(&format!("bin/{tool}"))).unwrap();
    }
}

#[test]
fn a_cached_transcription_needs_no_network_audio_weights_or_engine() {
    let sandbox = sandbox(&video());
    let first = run(&sandbox, &["--quiet", URL]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    strip(&sandbox);

    let again = run(&sandbox, &["--quiet", URL]);

    assert_eq!((again.code, again.stderr.as_str()), (0, ""));
    assert_eq!(again.stdout, first.stdout);
    assert_eq!(inferences(&sandbox), 1);
}

#[test]
fn captions_that_would_be_used_are_never_replaced_by_a_transcription() {
    let sandbox = sandbox(&video_with(json!({ "subtitles": { "en": [] } })));
    sandbox.fake(
        "captions.en.json3",
        r#"{"events": [{"tStartMs": 0, "dDurationMs": 1000, "segs": [{"utf8": "Written."}]}]}"#,
    );
    ask(&sandbox, &["--transcribe", URL]);

    for _extracted_then_cached in 0..2 {
        assert_eq!(ask(&sandbox, &[URL]), ("Written.".to_owned(), false));
        let pinned = run(&sandbox, &["--quiet", "--model", NANO, URL]);
        assert!(pinned.stdout.contains("Written."), "{}", pinned.stdout);
        assert_eq!(inferences(&sandbox), 1);
    }
    // Forced, the transcription made earlier answers.
    let calls = sandbox.calls().len();
    assert_eq!(
        ask(&sandbox, &["--transcribe", URL]),
        ("Heard words.".to_owned(), false)
    );
    assert_eq!(sandbox.calls().len(), calls);
}

#[test]
fn a_track_without_text_leaves_the_transcription_to_answer() {
    let sandbox = sandbox(&video_with(json!({ "subtitles": { "en": [] } })));
    sandbox.fake("captions.en.json3", r#"{"events": []}"#);
    ask(&sandbox, &[URL]);
    let calls = sandbox.calls().len();

    assert_eq!(ask(&sandbox, &[URL]), ("Heard words.".to_owned(), false));

    assert_eq!(sandbox.calls().len(), calls);
}

#[test]
fn a_refresh_that_finds_no_text_and_cannot_transcribe_keeps_the_captions() {
    let sandbox = sandbox(&video_with(json!({ "subtitles": { "en": [] } })));
    sandbox.fake(
        "captions.en.json3",
        r#"{"events": [{"tStartMs": 0, "dDurationMs": 1000, "segs": [{"utf8": "Written."}]}]}"#,
    );
    ask(&sandbox, &[URL]);
    sandbox.fake("captions.en.json3", r#"{"events": []}"#);
    fs::remove_file(sandbox.path("bin/ffmpeg")).unwrap();

    assert_eq!(run(&sandbox, &["--quiet", "--refresh", URL]).code, 5);

    let calls = sandbox.calls().len();
    assert_eq!(ask(&sandbox, &[URL]), ("Written.".to_owned(), false));
    assert_eq!(sandbox.calls().len(), calls);
}

#[test]
fn another_pinned_model_is_never_answered() {
    let sandbox = sandbox(&video());
    say(&sandbox, "Nano.");
    ask(&sandbox, &["--model", NANO, URL]);
    say(&sandbox, "Turbo.");

    assert_eq!(
        ask(&sandbox, &["--model", WHISPER, URL]),
        ("Turbo.".to_owned(), true)
    );
    for (model, said) in [(NANO, "Nano."), (WHISPER, "Turbo.")] {
        assert_eq!(
            ask(&sandbox, &["--model", model, URL]),
            (said.to_owned(), false)
        );
    }
    // Aliases name the same model.
    assert_eq!(
        ask(&sandbox, &["--model", "cohere-2-nano", URL]),
        ("Nano.".to_owned(), false)
    );
    // A route pins too.
    configure(&sandbox, &format!("[models.routes]\nen = \"{NANO}\"\n"));
    assert_eq!(ask(&sandbox, &[URL]), ("Nano.".to_owned(), false));
}

/// Automatic choice takes the newest transcription of any model that could be
/// chosen, whatever it would choose now.
#[test]
fn automatic_choice_reuses_the_newest_suitable_transcription() {
    let sandbox = sandbox(&video());
    say(&sandbox, "Nano.");
    ask(&sandbox, &["--model", NANO, URL]);
    configure(
        &sandbox,
        "preference = \"accurate\"\nlanguages = [\"de\"]\n",
    );
    assert_eq!(ask(&sandbox, &[URL]), ("Nano.".to_owned(), false));

    say(&sandbox, "Turbo.");
    ask(&sandbox, &["--model", WHISPER, URL]);
    // Times of files written in the same moment may not differ.
    for file in transcriptions(&sandbox) {
        if fs::read_to_string(&file).unwrap().contains("Nano.") {
            let past = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
            File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(past)
                .unwrap();
        }
    }
    assert_eq!(ask(&sandbox, &[URL]), ("Turbo.".to_owned(), false));
}

#[test]
fn the_hint_and_the_audio_track_are_part_of_the_key() {
    let sandbox = sandbox(&video());
    let requests: [&[&str]; 4] = [
        &[URL],
        &["--lang", "en", URL],
        &["--audio-lang", "de", URL],
        &["--audio-lang", "de", "--lang", "de", URL],
    ];
    for (number, request) in requests.iter().enumerate() {
        say(&sandbox, &number.to_string());
        assert_eq!(ask(&sandbox, request), (number.to_string(), true));
    }
    for (number, request) in requests.iter().enumerate() {
        assert_eq!(ask(&sandbox, request), (number.to_string(), false));
    }
    // A request the fresh run would refuse is not answered either.
    let refused = run(
        &sandbox,
        &[
            "--quiet",
            "--transcribe",
            "--audio-lang",
            "fr",
            "--lang",
            "en",
            URL,
        ],
    );
    assert_eq!(refused.code, 3, "{}", refused.stderr);
}

#[test]
fn a_part_answers_the_same_or_a_narrower_part_only() {
    let sandbox = sandbox(&video());
    engine(&sandbox, said(Some("en"), &[(0.0, "Zero."), (2.0, "Two.")]));
    let part = |start: &str, end: &str| ask(&sandbox, &["--start", start, "--end", end, URL]);
    assert_eq!(part("1", "3"), ("Two.".to_owned(), true));

    assert_eq!(part("1", "3"), ("Two.".to_owned(), false));
    assert_eq!(part("2", "3"), ("Two.".to_owned(), false));
    // Nothing is said there, which is still an answer.
    assert_eq!(part("1", "2"), (String::new(), false));

    assert!(part("0", "3").1, "an earlier start is wider");
    assert!(part("1", "4").1, "to the end is wider");
    assert!(ask(&sandbox, &[URL]).1, "all of it is wider");
    for request in [&["--chapter", "2"][..], &["--start", "3"]] {
        assert!(!ask(&sandbox, &[request, &[URL]].concat()).1, "{request:?}");
    }
}

#[test]
fn a_recording_without_speech_is_cached() {
    let sandbox = sandbox(&video());
    engine(&sandbox, said(None, &[]));

    assert_eq!(ask(&sandbox, &[URL]), (String::new(), true));
    assert_eq!(ask(&sandbox, &[URL]), (String::new(), false));
}

#[test]
fn the_modes_are_respected() {
    let sandbox = sandbox(&video());
    ask(&sandbox, &[URL]);
    let before = files(&sandbox);

    let captions_only = run(&sandbox, &["--quiet", "--captions-only", URL]);
    assert_eq!((captions_only.code, captions_only.stdout.as_str()), (3, ""));

    say(&sandbox, "Again.");
    assert_eq!(
        ask(&sandbox, &["--no-cache", URL]),
        ("Again.".to_owned(), true)
    );
    sandbox.fake("cookies.txt", "# Netscape HTTP Cookie File\n");
    let cookies = sandbox.path("fake/cookies.txt");
    let cookies = ["--cookies", cookies.to_str().unwrap(), URL];
    assert_eq!(ask(&sandbox, &cookies), ("Again.".to_owned(), true));
    assert_eq!(files(&sandbox), before);
    assert_eq!(ask(&sandbox, &[URL]), ("Heard words.".to_owned(), false));

    assert_eq!(
        ask(&sandbox, &["--refresh", URL]),
        ("Again.".to_owned(), true)
    );
    assert_eq!(ask(&sandbox, &[URL]), ("Again.".to_owned(), false));
    assert_eq!(transcriptions(&sandbox).len(), 1);
}

#[test]
fn other_weights_and_unfinished_streams_are_not_answered() {
    let cached = sandbox(&video());
    ask(&cached, &[URL]);
    let entry = &transcriptions(&cached)[0];
    let kept = fs::read_to_string(entry).unwrap();
    for field in ["revision", "sha256", "version"] {
        let mut record: Value = serde_json::from_str(&kept).unwrap();
        match field {
            "version" => record[field] = json!(2),
            _ => record["data"][field] = json!("other"),
        }
        fs::write(entry, record.to_string()).unwrap();

        assert!(ask(&cached, &[URL]).1, "{field}");
    }

    let ending = sandbox(&video_with(json!({ "live_status": "post_live" })));
    ask(&ending, &[URL]);
    assert_eq!(transcriptions(&ending), Vec::<PathBuf>::new());
}

#[test]
fn a_cached_file_needs_no_audio_tools_weights_or_platform() {
    let sandbox = sandbox(&video());
    configure(&sandbox, OPT_IN);
    let first = run(&sandbox, &["--quiet", FILE]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    strip(&sandbox);

    let again = run(&sandbox, &["--quiet", FILE]);

    assert_eq!((again.code, again.stderr.as_str()), (0, ""));
    assert_eq!(again.stdout, first.stdout);
    assert_eq!(inferences(&sandbox), 1);
}

#[test]
fn a_cached_file_is_private_listed_and_cleared() {
    let sandbox = sandbox(&video());
    configure(&sandbox, OPT_IN);
    ask(&sandbox, &[FILE]);

    let mode = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let cached = files(&sandbox);
    assert_eq!(cached.len(), 1, "{cached:?}");
    for file in &cached {
        assert_eq!(mode(file), 0o600, "{file:?}");
        assert_eq!(mode(file.parent().unwrap()), 0o700);
    }
    assert_eq!(mode(&sandbox.path(CACHE)), 0o700);

    let list = sandbox.run(&["cache", "list"]);
    assert!(list.stdout.contains("talk.m4a"), "{}", list.stdout);
    assert!(list.stdout.contains("file-"), "{}", list.stdout);
    let cleared = sandbox.run(&["cache", "clear"]);
    assert_eq!(cleared.code, 0, "{}", cleared.stderr);
    assert_eq!(files(&sandbox), Vec::<PathBuf>::new());
    assert!(ask(&sandbox, &[FILE]).1);
}

#[test]
fn a_changed_or_replaced_file_is_transcribed_again() {
    let sandbox = sandbox(&video());
    configure(&sandbox, OPT_IN);
    let path = sandbox.path("work/talk.m4a");
    ask(&sandbox, &[FILE]);
    assert!(!ask(&sandbox, &[FILE]).1);

    // Rewritten in place, with its size and modification time put back.
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let mut other = audio(4);
    other[2] = 0x40;
    fs::write(&path, &other).unwrap();
    let file = File::options().write(true).open(&path).unwrap();
    file.set_modified(modified).unwrap();
    assert!(ask(&sandbox, &[FILE]).1);

    // Replaced by a copy that looks the same.
    let copy = sandbox.path("work/copy");
    fs::write(&copy, &other).unwrap();
    let file = File::options().write(true).open(&copy).unwrap();
    file.set_modified(modified).unwrap();
    fs::rename(&copy, &path).unwrap();
    assert!(ask(&sandbox, &[FILE]).1);
    assert!(!ask(&sandbox, &[FILE]).1);
}

#[test]
fn a_file_that_changes_while_it_is_transcribed_is_not_cached() {
    let sandbox = sandbox(&video());
    configure(&sandbox, OPT_IN);
    hold(&sandbox);
    let running = Running::start(&sandbox, &["--quiet", FILE]);
    until("inference", || inferences(&sandbox) == 1);
    fs::write(sandbox.path("work/talk.m4a"), audio(3)).unwrap();
    release(&sandbox);

    assert_eq!(running.finish().code, 0);
    assert_eq!(transcriptions(&sandbox), Vec::<PathBuf>::new());
}

#[test]
fn refresh_and_no_cache_for_files() {
    let sandbox = sandbox(&video());
    // Without the opt-in there is nothing to skip, and nothing to replace.
    assert!(ask(&sandbox, &["--no-cache", FILE]).1);
    assert!(ask(&sandbox, &[FILE]).1);
    let refresh = run(&sandbox, &["--quiet", "--refresh", FILE]);
    assert_eq!(refresh.code, 2, "{}", refresh.stderr);
    assert!(!sandbox.path(CACHE).exists());

    configure(&sandbox, OPT_IN);
    ask(&sandbox, &[FILE]);
    say(&sandbox, "Again.");
    let before = files(&sandbox);
    assert_eq!(
        ask(&sandbox, &["--no-cache", FILE]),
        ("Again.".to_owned(), true)
    );
    assert_eq!(files(&sandbox), before);
    assert_eq!(ask(&sandbox, &[FILE]), ("Heard words.".to_owned(), false));
    assert_eq!(
        ask(&sandbox, &["--refresh", FILE]),
        ("Again.".to_owned(), true)
    );
    assert_eq!(ask(&sandbox, &[FILE]), ("Again.".to_owned(), false));

    // Opting out again leaves the entry unread.
    configure(&sandbox, "");
    say(&sandbox, "Once more.");
    assert_eq!(ask(&sandbox, &[FILE]), ("Once more.".to_owned(), true));
}

/// Files follow the same rules of hint, model and part.
#[test]
fn a_cached_file_answers_only_compatible_requests() {
    let sandbox = sandbox(&video());
    configure(&sandbox, OPT_IN);
    let ran = |args: &[&str]| ask(&sandbox, &[args, &[FILE]].concat()).1;
    assert!(ran(&["--model", NANO, "--start", "1"]));
    assert!(!ran(&["--model", NANO, "--start", "2"]));
    assert!(ran(&["--model", NANO]));
    assert!(!ran(&["--model", NANO, "--end", "2"]));
    assert!(ran(&["--model", WHISPER]));
    assert!(ran(&["--model", NANO, "--lang", "en"]));
}
