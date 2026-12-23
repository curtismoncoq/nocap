//! Transcriptions across processes: identical ones happen once, and only so
//! many run at a time. Inference is a substitute that waits when told to; the
//! overrides exist only in debug builds.
#![cfg(debug_assertions)]

mod support;

use std::fs;
use std::os::unix::process::CommandExt;

use serde_json::json;
use support::Sandbox;
use support::speech::*;

const SAME: &str = "Waiting for an identical request";
const SLOT: &str = "Waiting for another transcription";
const OPT_IN: &str = "[cache]\nlocal_files = true\n";

/// With a second local file.
fn two_files() -> Sandbox {
    let sandbox = sandbox(&video());
    fs::write(sandbox.path("work/other.m4a"), audio(4)).unwrap();
    sandbox
}

/// A transcription held inside the engine.
fn holding(sandbox: &Sandbox, args: &[&str]) -> Running {
    let before = inferences(sandbox);
    hold(sandbox);
    let running = Running::start(sandbox, args);
    until("inference", || inferences(sandbox) > before);
    running
}

fn waiting(sandbox: &Sandbox, args: &[&str], why: &str) -> Running {
    let mut running = Running::start(sandbox, args);
    running.says(why);
    running
}

#[test]
fn identical_requests_download_and_transcribe_once() {
    for args in [&[URL][..], &["--refresh", URL], &["--transcribe", URL]] {
        let sandbox = sandbox(&video());
        let leader = holding(&sandbox, args);
        let waiters = [(); 3].map(|()| waiting(&sandbox, args, SAME));
        release(&sandbox);

        let first = leader.finish();
        assert_eq!(first.code, 0, "{}", first.stderr);
        for waiter in waiters {
            let run = waiter.finish();
            assert_eq!(
                (run.code, &run.stdout),
                (0, &first.stdout),
                "{}",
                run.stderr
            );
        }
        assert_eq!(
            (inferences(&sandbox), downloads(&sandbox)),
            (1, 1),
            "{args:?}"
        );
    }
}

#[test]
fn an_alias_and_its_id_are_the_same_request() {
    let sandbox = sandbox(&video());
    let leader = holding(&sandbox, &["--model", NANO, URL]);
    let waiter = waiting(&sandbox, &["--model", "cohere-2-nano", URL], SAME);
    release(&sandbox);

    assert_eq!((leader.finish().code, waiter.finish().code), (0, 0));
    assert_eq!(inferences(&sandbox), 1);
}

#[test]
fn identical_requests_for_a_cached_file_transcribe_once() {
    let sandbox = sandbox(&video());
    configure(&sandbox, OPT_IN);
    let leader = holding(&sandbox, &["talk.m4a"]);
    let waiter = waiting(&sandbox, &["talk.m4a"], SAME);
    release(&sandbox);

    let (first, second) = (leader.finish(), waiter.finish());
    assert_eq!((second.code, second.stdout), (0, first.stdout));
    assert_eq!(inferences(&sandbox), 1);
}

#[test]
fn one_transcription_runs_at_a_time() {
    let sandbox = two_files();
    let leader = holding(&sandbox, &["talk.m4a"]);
    let waiter = waiting(&sandbox, &["other.m4a"], SLOT);
    assert_eq!(inferences(&sandbox), 1);
    release(&sandbox);

    assert_eq!((leader.finish().code, waiter.finish().code), (0, 0));
    assert_eq!(inferences(&sandbox), 2);
}

/// Each process starts only while fewer than its own `jobs` are running.
#[test]
fn jobs_allows_more_and_each_process_keeps_its_own_limit() {
    let sandbox = two_files();
    let jobs = |jobs: u32| configure(&sandbox, &format!("[transcription]\njobs = {jobs}\n"));
    jobs(2);
    let first = holding(&sandbox, &["talk.m4a"]);
    jobs(1);
    let mut single = waiting(&sandbox, &["other.m4a"], SLOT);
    jobs(2);
    let second = holding(&sandbox, &["talk.m4a"]);
    let third = waiting(&sandbox, &["other.m4a"], SLOT);
    assert!(single.running());
    assert_eq!(inferences(&sandbox), 2);
    release(&sandbox);

    for running in [first, single, second, third] {
        assert_eq!(running.finish().code, 0);
    }
    assert_eq!(inferences(&sandbox), 4);
}

#[test]
fn a_killed_transcription_frees_its_slot() {
    let sandbox = two_files();
    let leader = holding(&sandbox, &["talk.m4a"]);
    let waiter = waiting(&sandbox, &["other.m4a"], SLOT);

    drop(leader);
    until("the waiter's inference", || inferences(&sandbox) == 2);
    release(&sandbox);

    assert_eq!(waiter.finish().code, 0);
}

#[test]
fn one_waiter_takes_over_from_a_killed_request() {
    let sandbox = sandbox(&video());
    let leader = holding(&sandbox, &[URL]);
    let waiters = [(); 2].map(|()| waiting(&sandbox, &[URL], SAME));

    drop(leader);
    until("a second inference", || inferences(&sandbox) == 2);
    release(&sandbox);

    for waiter in waiters {
        let run = waiter.finish();
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert!(run.stdout.contains("Heard words."), "{}", run.stdout);
    }
    assert_eq!(inferences(&sandbox), 2);
}

/// A terminal signals the whole group, so ffmpeg dies on its own. That is no
/// fault of the recording, to be handed to whoever waits.
#[test]
fn one_waiter_takes_over_when_the_group_is_interrupted() {
    for signal in ["INT", "TERM", "HUP"] {
        let sandbox = sandbox(&video());
        sandbox.fake("ffmpeg.hang", "");
        let mut command = command(&sandbox);
        command.arg(URL).process_group(0);
        let mut leader = Running::spawn(command);
        until("ffmpeg", || sandbox.path("fake/ffmpeg.pid").exists());
        let waiter = waiting(&sandbox, &[URL], SAME);
        fs::remove_file(sandbox.path("fake/ffmpeg.hang")).unwrap();

        leader.signal(signal, true);
        leader.ended();

        let run = waiter.finish();
        assert_eq!(run.code, 0, "{signal}: {}", run.stderr);
    }
}

#[test]
fn waiters_get_the_failure_instead_of_transcribing_in_turn() {
    let sandbox = sandbox(&video());
    engine(&sandbox, json!({ "error": "out of memory" }));
    let leader = holding(&sandbox, &[URL]);
    let waiters = [(); 2].map(|()| waiting(&sandbox, &[URL], SAME));
    release(&sandbox);

    assert_eq!(leader.finish().code, 6);
    for waiter in waiters {
        let run = waiter.finish();
        assert_eq!(run.code, 6, "{}", run.stderr);
        assert!(run.stderr.contains("out of memory"), "{}", run.stderr);
    }
    assert_eq!(inferences(&sandbox), 1);
}

#[test]
fn waiting_can_be_interrupted() {
    let sandbox = sandbox(&video());
    fs::write(sandbox.path("work/other.m4a"), audio(4)).unwrap();
    let leader = holding(&sandbox, &[URL]);
    for (args, why) in [(&[URL][..], SAME), (&["other.m4a"], SLOT)] {
        for signal in ["INT", "TERM"] {
            let mut waiter = waiting(&sandbox, args, why);
            waiter.signal(signal, false);
            waiter.ended();
        }
    }
    release(&sandbox);
    assert_eq!(leader.finish().code, 0);
}

#[test]
fn caption_requests_never_wait_for_a_transcription() {
    let sandbox = sandbox(&video_with(json!({ "subtitles": { "en": [] } })));
    sandbox.fake(
        "captions.en.json3",
        r#"{"events": [{"tStartMs": 0, "dDurationMs": 1000, "segs": [{"utf8": "Written."}]}]}"#,
    );
    let leader = holding(&sandbox, &["--transcribe", URL]);

    for args in [
        &[URL][..],
        &["--captions-only", URL],
        &["--model", NANO, URL],
        &["--refresh", URL],
        &["aaaaaaaaaaa"],
    ] {
        let run = run(&sandbox, args);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stderr);
        assert!(run.stdout.contains("Written."), "{args:?}");
    }

    release(&sandbox);
    assert_eq!(leader.finish().code, 0);
}

#[test]
fn downloading_audio_takes_no_slot() {
    let sandbox = sandbox(&video());
    sandbox.fake("hold", "--format");
    let downloading = Running::start(&sandbox, &[URL]);
    until("the download", || downloads(&sandbox) == 1);

    let other = run(&sandbox, &["talk.m4a"]);

    assert_eq!(other.code, 0, "{}", other.stderr);
    fs::remove_file(sandbox.path("fake/hold")).unwrap();
    assert_eq!(downloading.finish().code, 0);
}
