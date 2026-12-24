//! Explicit credentials for videos the user is authorized to view.

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use support::Sandbox;

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
const COOKIES: &str = "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t0\tSID\tsecret\n";

fn sandbox_with_cookies() -> Sandbox {
    let sandbox = Sandbox::with_fixture("talk");
    fs::write(sandbox.path("work/cookies.txt"), COOKIES).unwrap();
    sandbox
}

fn assert_no_temporary_files(sandbox: &Sandbox) {
    assert_eq!(fs::read_dir(sandbox.path("tmp")).unwrap().count(), 0);
}

/// Where `flag` is in the call, so that later options can be seen to win.
fn position(call: &[String], flag: &str) -> usize {
    call.iter()
        .position(|arg| arg == flag)
        .unwrap_or_else(|| panic!("{flag} in {call:?}"))
}

#[test]
fn gives_yt_dlp_a_private_copy_and_never_touches_the_cookie_file() {
    let sandbox = sandbox_with_cookies();
    let original = sandbox.path("work/cookies.txt");
    fs::set_permissions(&original, fs::Permissions::from_mode(0o444)).unwrap();

    let run = sandbox.run(&["--quiet", "--cookies", "cookies.txt", URL]);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert_eq!(fs::read_to_string(&original).unwrap(), COOKIES);
    let calls = sandbox.calls();
    assert_eq!(calls.len(), 2);
    for (n, call) in calls.iter().enumerate() {
        let record = |name: &str| {
            fs::read_to_string(sandbox.path(&format!("fake/calls/{}/{name}", n + 1))).unwrap()
        };
        assert!(record("cookies").starts_with(COOKIES));
        assert_eq!(record("cookie-modes"), "drwx------\n-rw-------\n");
        let copy = record("cookie-path");
        assert_ne!(copy, "cookies.txt");
        assert!(!std::path::Path::new(&copy).exists());
        // yt-dlp takes the last of --no-cookies and --cookies.
        assert!(position(call, "--cookies") > position(call, "--no-cookies"));
        assert!(!call.iter().any(|arg| arg == "--cookies-from-browser"));
    }
    assert_no_temporary_files(&sandbox);
}

#[test]
fn passes_an_explicit_browser_source() {
    let sandbox = Sandbox::with_fixture("talk");

    let run = sandbox.run(&["--cookies-from-browser", "firefox:work", URL]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    for call in &sandbox.calls() {
        let flag = position(call, "--cookies-from-browser");
        assert_eq!(call[flag + 1], "firefox:work");
        assert!(flag > position(call, "--no-cookies-from-browser"));
    }
}

#[test]
fn reads_no_credentials_unless_asked() {
    let sandbox = sandbox_with_cookies();

    assert_eq!(sandbox.run(&["--quiet", URL]).code, 0);

    for call in &sandbox.calls() {
        assert!(
            !call
                .iter()
                .any(|arg| arg == "--cookies" || arg == "--cookies-from-browser"),
            "{call:?}"
        );
    }
}

#[test]
fn rejects_two_credential_sources_without_repeating_them() {
    let sandbox = sandbox_with_cookies();

    let run = sandbox.run(&[
        "--cookies",
        "cookies.txt",
        "--cookies-from-browser",
        "secretprofile",
        URL,
    ]);

    assert_eq!(run.code, 2);
    assert!(run.stderr.starts_with("error[INVALID_INPUT]: "));
    assert!(!run.stderr.contains("secretprofile"), "{}", run.stderr);
    assert!(sandbox.calls().is_empty());
}

#[test]
fn rejects_a_cookie_file_that_cannot_be_read() {
    let sandbox = Sandbox::with_fixture("talk");

    for path in ["missing.txt", "."] {
        let run = sandbox.run(&["--quiet", "--cookies", path, URL]);

        assert_eq!(run.code, 2, "{path}");
        assert!(run.stderr.starts_with("error[INVALID_INPUT]: "), "{path}");
        assert!(sandbox.calls().is_empty());
    }
}

#[test]
fn failures_leave_no_cookie_copy_and_repeat_no_secrets() {
    for (stderr, code) in [
        (
            "ERROR: '/tmp/secret/cookies.txt' does not look like a Netscape format cookies file\n",
            "INVALID_INPUT",
        ),
        (
            "yt-dlp: error: unsupported browser specified for cookies: \"secret\"\n",
            "INVALID_INPUT",
        ),
        (
            "ERROR: could not find firefox cookies database in /Users/secret\n",
            "AUTH_REQUIRED",
        ),
        (
            "ERROR: [youtube] secret: Sign in. Use --cookies\n",
            "AUTH_REQUIRED",
        ),
        (
            "ERROR: https://example.invalid/signed?token=secret HTTP Error 503: x\n",
            "NETWORK_ERROR",
        ),
    ] {
        let sandbox = sandbox_with_cookies();
        sandbox.fake("stderr", stderr);
        sandbox.fake("exit", "1");

        let run = sandbox.run(&["--quiet", "--cookies", "cookies.txt", URL]);

        assert!(
            run.stderr.starts_with(&format!("error[{code}]: ")),
            "{}",
            run.stderr
        );
        assert!(!run.stderr.contains("secret"), "{}", run.stderr);
        assert_no_temporary_files(&sandbox);
    }
}

#[test]
fn does_not_suggest_cookies_when_they_were_already_given() {
    let sandbox = sandbox_with_cookies();
    sandbox.fake("stderr", "ERROR: [youtube] x: Private video\n");
    sandbox.fake("exit", "1");

    let run = sandbox.run(&["--quiet", "--cookies", "cookies.txt", URL]);

    assert!(run.stderr.contains("not accepted"), "{}", run.stderr);
}

fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn removes_the_cookie_copy_when_cancelled() {
    let sandbox = sandbox_with_cookies();
    sandbox.fake("hang", "");
    let mut child = sandbox
        .command()
        .args(["--cookies", "cookies.txt", URL])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_until("yt-dlp to start", || {
        sandbox.path("fake/calls/1/cookie-modes").exists()
    });

    let kill = Command::new("/bin/kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success());
    let mut status = None;
    wait_until("nocap to stop", || {
        status = child.try_wait().unwrap();
        status.is_some()
    });
    // Let the substitute yt-dlp, which nocap leaves behind, finish.
    fs::remove_file(sandbox.path("fake/hang")).unwrap();

    assert!(!status.unwrap().success());
    let copy = fs::read_to_string(sandbox.path("fake/calls/1/cookie-path")).unwrap();
    assert!(!std::path::Path::new(&copy).parent().unwrap().exists());
}
