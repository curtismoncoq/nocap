//! A signal ends nocap without leaving temporary files or tools behind.

mod support;

use std::fs;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use support::Sandbox;

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn send(child: &Child, name: &str) {
    let kill = Command::new("/bin/kill")
        .args([format!("-{name}"), child.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success());
}

/// Send a signal that must end nocap, and wait for that.
fn signal(child: &mut Child, name: &str) {
    send(child, name);
    let mut status = None;
    wait_until("nocap to stop", || {
        status = child.try_wait().unwrap();
        status.is_some()
    });
    assert!(!status.unwrap().success());
}

fn temporary_files(sandbox: &Sandbox) -> usize {
    fs::read_dir(sandbox.path("tmp")).unwrap().count()
}

#[test]
fn removes_the_yt_dlp_work_directory_and_stops_yt_dlp() {
    for name in ["INT", "TERM", "HUP"] {
        let sandbox = Sandbox::with_fixture("talk");
        // The caption request, after info.json has been written.
        sandbox.fake("hang.2", "");
        let mut child = sandbox
            .command()
            .arg(URL)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        wait_until("the caption request", || {
            sandbox.path("fake/calls/2/argv").exists()
        });
        assert_eq!(temporary_files(&sandbox), 1, "{name}");

        signal(&mut child, name);

        assert_eq!(temporary_files(&sandbox), 0, "{name}");
        // The substitute holds nocap's stderr only until it is gone.
        let mut stderr = child.stderr.take().unwrap();
        let (send, closed) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
            let _ = send.send(());
        });
        closed
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| panic!("yt-dlp outlived nocap after SIG{name}"));
    }
}

/// As under `nohup`.
#[test]
fn a_signal_ignored_at_start_stays_ignored() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("hang.2", "");
    let mut command = sandbox.command();
    // SAFETY: signal is async-signal-safe and touches only the child.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut child = command
        .arg(URL)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_until("the caption request", || {
        sandbox.path("fake/calls/2/argv").exists()
    });

    send(&child, "HUP");
    // Long enough for a handler to have ended it.
    thread::sleep(Duration::from_millis(500));

    assert!(child.try_wait().unwrap().is_none(), "SIGHUP ended nocap");
    assert_eq!(temporary_files(&sandbox), 1);
    // The signals not ignored still clean up.
    signal(&mut child, "TERM");
    assert_eq!(temporary_files(&sandbox), 0);
}

/// A recording, with its model's weights and substitute tools, and the command
/// transcribing it.
#[cfg(debug_assertions)]
fn transcription(engine: &str) -> (Sandbox, Command) {
    use std::os::unix::fs::symlink;
    use std::path::Path;

    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sandbox = Sandbox::new();
    for tool in ["ffmpeg", "ffprobe"] {
        symlink(
            manifest.join("tests/support").join(format!("fake-{tool}")),
            sandbox.path("bin").join(tool),
        )
        .unwrap();
    }
    let snapshot = sandbox.path(
        "hf/hub/models--handy-computer--cohere-transcribe-2.0-nano-gguf/snapshots/1111111111111111111111111111111111111111",
    );
    fs::create_dir_all(&snapshot).unwrap();
    fs::write(snapshot.join("weights.gguf"), "tiny nano weights").unwrap();
    // A second of a level of 0.25, which is not silence.
    let audio = 0.25f32.to_le_bytes().repeat(16000);
    fs::write(sandbox.path("work/a.wav"), audio).unwrap();
    sandbox.fake("engine.json", engine);
    let mut command = sandbox.command();
    command
        .env(
            "NOCAP_TEST_CATALOG",
            manifest.join("tests/fixtures/models/catalog.json"),
        )
        .env("NOCAP_TEST_INFERENCE", sandbox.path("fake/engine.json"))
        .args(["--model", "cohere-2-nano", "a.wav"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    (sandbox, command)
}

/// Inference cannot always be interrupted, so exiting must not wait for it.
#[cfg(debug_assertions)]
#[test]
fn does_not_wait_for_inference() {
    let (sandbox, mut command) = transcription(r#"{"hang": true}"#);
    let mut child = command.spawn().unwrap();
    wait_until("inference to start", || {
        sandbox.path("fake/engine.json.heard").exists()
    });

    signal(&mut child, "INT");

    assert_eq!(temporary_files(&sandbox), 0);
}

#[cfg(debug_assertions)]
#[test]
fn stops_ffmpeg_while_its_audio_is_being_read() {
    let (sandbox, mut command) = transcription("{}");
    sandbox.fake("ffmpeg.hang", "");
    let mut child = command.spawn().unwrap();
    let pid = || fs::read_to_string(sandbox.path("fake/ffmpeg.pid")).unwrap_or_default();
    wait_until("ffmpeg to start", || pid().ends_with('\n'));

    signal(&mut child, "TERM");

    wait_until("ffmpeg to stop", || {
        !Command::new("/bin/kill")
            .args(["-0", pid().trim()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    });
}
