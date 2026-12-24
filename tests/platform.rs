//! Where there is no inference engine, transcription fails before any download.
#![cfg(not(all(target_os = "macos", target_arch = "aarch64")))]

mod support;

use std::fs;

use support::Sandbox;

#[test]
fn local_files_need_apple_silicon() {
    let sandbox = Sandbox::with_fixture("talk");
    fs::write(sandbox.path("work/a.wav"), "").unwrap();

    let run = sandbox.run(&["--model", "parakeet-v3", "a.wav"]);

    assert_eq!((run.code, run.stdout.as_str()), (5, ""));
    assert!(
        run.stderr.starts_with("error[UNSUPPORTED_PLATFORM]: "),
        "{}",
        run.stderr
    );
    assert!(sandbox.calls().is_empty());
}

#[test]
fn a_video_without_captions_needs_apple_silicon() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("info.json", r#"{"language": "en", "duration": 60}"#);

    let run = sandbox.run(&["--quiet", "dQw4w9WgXcQ"]);

    assert_eq!((run.code, run.stdout.as_str()), (5, ""));
    assert!(
        run.stderr.starts_with("error[UNSUPPORTED_PLATFORM]: "),
        "{}",
        run.stderr
    );
    // The metadata request only.
    assert_eq!(sandbox.calls().len(), 1);
}
