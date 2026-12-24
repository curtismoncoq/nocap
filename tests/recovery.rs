//! Telling failures apart, and retrying only the transient ones.

mod support;

use std::time::{Duration, Instant};

use support::{Run, Sandbox};

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

const RATE_LIMIT: &str = "ERROR: [youtube] dQw4w9WgXcQ: Unable to download webpage: HTTP Error 429: Too Many Requests \
     (caused by <HTTPError 429: Too Many Requests>)\n";

fn assert_failed(run: &Run, status: i32, code: &str) {
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.starts_with(&format!("error[{code}]: ")),
        "{}",
        run.stderr
    );
    assert_eq!(run.code, status);
}

#[test]
fn recovers_from_transient_failures() {
    for stderr in [
        RATE_LIMIT,
        "ERROR: [youtube] x: Unable to download API page: HTTP Error 503: Service Unavailable\n",
        "ERROR: [youtube] x: Unable to download webpage: Failed to resolve 'www.youtube.com' \
         (caused by TransportError(\"Failed to resolve\"))\n",
        "ERROR: Unable to download video subtitles for 'en': The read operation timed out\n",
        "ERROR: [download] Got error: Failed to perform, curl: (7) Failed to connect to \
         www.youtube.com:443\n",
        // The cause is only in a warning.
        "WARNING: [youtube] Unable to download API page: HTTP Error 429: Too Many Requests\n\
         ERROR: [youtube] x: Failed to extract any player response\n",
    ] {
        let sandbox = Sandbox::with_fixture("talk");
        sandbox.fail_attempt(1, stderr);
        sandbox.fail_attempt(2, stderr);

        let run = sandbox.run(&["--quiet", URL]);

        assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{stderr}");
        assert!(run.stdout.contains("The moon pulls"), "{stderr}");
        assert_eq!(sandbox.calls().len(), 4, "{stderr}");
    }
}

#[test]
fn gives_up_after_two_retries() {
    for (stderr, code) in [
        (RATE_LIMIT, "RATE_LIMITED"),
        ("ERROR: x: HTTP Error 502: Bad Gateway\n", "NETWORK_ERROR"),
    ] {
        let sandbox = Sandbox::with_fixture("talk");
        sandbox.fake("stderr", stderr);
        sandbox.fake("exit", "1");

        assert_failed(&sandbox.run(&["--quiet", URL]), 4, code);
        assert_eq!(sandbox.calls().len(), 3, "{code}");
    }
}

#[test]
fn retries_the_caption_download_on_its_own() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fail_attempt(2, RATE_LIMIT);

    let run = sandbox.run(&["--quiet", URL]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let calls = sandbox.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[1], calls[2]);
}

#[test]
fn permanent_failures_are_told_apart_and_not_retried() {
    let login = "Use --cookies-from-browser or --cookies for the authentication.";
    for (stderr, status, code) in [
        (
            format!("ERROR: [youtube] x: Private video. {login}\n"),
            3,
            "AUTH_REQUIRED",
        ),
        (
            format!("ERROR: [youtube] x: Sign in to confirm you're not a bot. {login}\n"),
            3,
            "AUTH_REQUIRED",
        ),
        (
            "ERROR: [youtube] x: Join this channel to get access to members-only content\n".into(),
            3,
            "AUTH_REQUIRED",
        ),
        (
            "ERROR: [youtube] x: This video is available to this channel's members on level: x\n"
                .into(),
            3,
            "AUTH_REQUIRED",
        ),
        (
            "ERROR: [youtube] x: This video is unavailable\n".into(),
            3,
            "VIDEO_UNAVAILABLE",
        ),
        (
            "ERROR: [youtube] x: All player responses are invalid. Your IP is likely being \
             blocked by Youtube\n"
                .into(),
            4,
            "RATE_LIMITED",
        ),
        (
            "ERROR: [youtube] x: This live event will begin in 21 hours.\n".into(),
            2,
            "INVALID_INPUT",
        ),
        (
            "ERROR: [youtube] x: Video unavailable\n".into(),
            3,
            "VIDEO_UNAVAILABLE",
        ),
        (
            "ERROR: [youtube] x: The uploader has not made this video available in your country\n"
                .into(),
            3,
            "VIDEO_UNAVAILABLE",
        ),
        // Lasts up to an hour, so retrying now cannot help.
        (
            "ERROR: [youtube] x: Video unavailable. This content isn't available, try again later. \
             The current session has been rate-limited by YouTube for up to an hour.\n"
                .into(),
            4,
            "RATE_LIMITED",
        ),
        (
            "WARNING: [youtube] x: This video is age-restricted. Use --cookies\n\
             ERROR: [youtube] x: Requested format is not available\n"
                .into(),
            4,
            "EXTRACTION_FAILED",
        ),
        (
            "ERROR: [youtube] x: Unable to download webpage: HTTP Error 404: Not Found\n".into(),
            4,
            "EXTRACTION_FAILED",
        ),
    ] {
        let sandbox = Sandbox::with_fixture("talk");
        sandbox.fake("stderr", &stderr);
        sandbox.fake("exit", "1");

        assert_failed(&sandbox.run(&["--quiet", URL]), status, code);
        assert_eq!(sandbox.calls().len(), 1, "{stderr}");
    }
}

#[test]
fn leaves_retrying_to_nocap_alone() {
    let sandbox = Sandbox::with_fixture("talk");

    assert_eq!(sandbox.run(&["--quiet", URL]).code, 0);

    let calls = sandbox.calls();
    for call in &calls {
        for flag in ["--retries", "--extractor-retries", "--fragment-retries"] {
            assert!(
                call.windows(2).any(|pair| pair == [flag, "0"]),
                "{flag} in {call:?}"
            );
        }
        // Without it a failed caption download says nothing.
        assert!(call.iter().any(|arg| arg == "--abort-on-error"));
    }
}

/// How long a run takes when the first attempt answers with `traffic`.
fn timed_retry(traffic: &str) -> (Run, usize, Duration) {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fail_attempt(1, RATE_LIMIT);
    sandbox.fake("attempt.1.stdout", traffic);

    let started = Instant::now();
    let run = sandbox
        .command()
        .env("NOCAP_TEST_RETRY_UNIT_MS", "20")
        .args(["--quiet", URL])
        .output()
        .unwrap();
    let elapsed = started.elapsed();
    let run = Run {
        code: run.status.code().unwrap(),
        stdout: String::from_utf8(run.stdout).unwrap(),
        stderr: String::from_utf8(run.stderr).unwrap(),
    };
    (run, sandbox.calls().len(), elapsed)
}

#[test]
fn waits_as_long_as_the_server_asks() {
    // The format `yt-dlp --print-traffic` writes to stdout.
    let (run, calls, elapsed) =
        timed_retry("reply: 'HTTP/1.1 429 Too Many Requests\\r\\n'\nheader: Retry-After: 40\n");

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(calls, 3);
    assert!(elapsed >= Duration::from_millis(800), "{elapsed:?}");
}

#[test]
fn does_not_retry_when_the_server_asks_for_a_long_wait() {
    let (run, calls, _) = timed_retry("header: Retry-After: 3600\n");

    assert_failed(&run, 4, "RATE_LIMITED");
    assert!(run.stderr.contains("3600 seconds"), "{}", run.stderr);
    assert_eq!(calls, 1);
}

#[test]
fn backs_off_exponentially() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("stderr", RATE_LIMIT);
    sandbox.fake("exit", "1");

    let started = Instant::now();
    sandbox
        .command()
        .env("NOCAP_TEST_RETRY_UNIT_MS", "200")
        .args(["--quiet", URL])
        .output()
        .unwrap();

    // 1 unit, then 2.
    assert!(started.elapsed() >= Duration::from_millis(600));
}

#[test]
fn reads_metadata_printed_after_http_traffic() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake(
        "attempt.1.stdout",
        "send: b'GET /watch HTTP/1.1\\r\\nCookie: secret\\r\\n'\nheader: Set-Cookie: secret\n",
    );

    let run = sandbox.run(&["--quiet", URL]);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert!(run.stdout.starts_with("# How Tides Work\n"));
    assert!(!run.stdout.contains("secret"));
}

#[test]
fn understands_a_retry_date() {
    let (run, calls, _) = timed_retry("header: Retry-After: Fri, 01 Jan 2100 00:00:00 GMT\n");

    assert_failed(&run, 4, "RATE_LIMITED");
    assert!(run.stderr.contains("seconds"), "{}", run.stderr);
    assert_eq!(calls, 1);
}

#[test]
fn cookies_in_the_traffic_log_never_reach_the_output() {
    let traffic = "send: b'GET / HTTP/1.1\\r\\nCookie: SID=secret\\r\\n'\n\
                   header: Set-Cookie: SID=secret\n";
    for (failures, code) in [(1, 0), (3, 4)] {
        let sandbox = Sandbox::with_fixture("talk");
        for n in 1..=4 {
            sandbox.fake(&format!("attempt.{n}.stdout"), traffic);
        }
        for n in 1..=failures {
            sandbox.fail_attempt(n, RATE_LIMIT);
        }

        let run = sandbox.run(&["--quiet", URL]);

        assert_eq!(run.code, code, "{}", run.stderr);
        assert!(!run.stdout.contains("secret"), "{}", run.stdout);
        assert!(!run.stderr.contains("secret"), "{}", run.stderr);
    }
}

#[test]
fn captions_withheld_for_lack_of_a_po_token_are_not_reported_as_absent() {
    let warning = "WARNING: [youtube] x: There are missing subtitles languages because a PO token \
                   was not provided. Subtitles for these languages are missing: en.\n";
    for (file, contents) in [
        // The track is not listed at all, or comes back empty.
        ("info.json", r#"{"language": "en"}"#),
        ("captions.en.json3", r#"{"events": []}"#),
    ] {
        let sandbox = Sandbox::with_fixture("talk");
        sandbox.fake(file, contents);
        sandbox.fake("attempt.1.stderr", warning);

        assert_failed(&sandbox.run(&["--quiet", URL]), 4, "EXTRACTION_FAILED");
    }

    // Harmless when the wanted captions are there.
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("attempt.1.stderr", warning);
    let run = sandbox.run(&["--quiet", URL]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    // yt-dlp only warns when subtitles were asked for.
    assert!(sandbox.calls()[0].iter().any(|arg| arg == "--write-subs"));
}

const WITHHELD: &str = "WARNING: [youtube] x: There are missing subtitles languages because a PO \
                        token was not provided. Subtitles for these languages are missing: en.\n";

/// The talk video, with an automatic track to fall back to.
fn with_automatic_track() -> Sandbox {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake(
        "auto.en-orig.json3",
        r#"{"events": [{"tStartMs": 0, "segs": [{"utf8": "heard words"}]}]}"#,
    );
    sandbox
}

fn fetched_automatic_captions(sandbox: &Sandbox) -> bool {
    sandbox
        .calls()
        .iter()
        .flatten()
        .any(|arg| arg == "--write-auto-subs")
}

#[test]
fn a_failed_human_track_is_reported_instead_of_falling_back() {
    for (stderr, status, code, calls) in [
        (RATE_LIMIT, 4, "RATE_LIMITED", 4),
        (
            "ERROR: Unable to download video subtitles for 'en': HTTP Error 403: Forbidden\n",
            4,
            "EXTRACTION_FAILED",
            2,
        ),
    ] {
        let sandbox = with_automatic_track();
        for n in 2..=4 {
            sandbox.fail_attempt(n, stderr);
        }

        assert_failed(&sandbox.run(&["--quiet", URL]), status, code);
        assert_eq!(sandbox.calls().len(), calls, "{code}");
        assert!(!fetched_automatic_captions(&sandbox), "{code}");
    }
}

#[test]
fn a_withheld_human_track_does_not_fall_back_to_automatic_captions() {
    for (file, contents) in [
        (
            "info.json",
            r#"{"language": "en", "automatic_captions": {"en-orig": [{"ext": "json3"}]}}"#,
        ),
        ("captions.en.json3", r#"{"events": []}"#),
    ] {
        let sandbox = with_automatic_track();
        sandbox.fake(file, contents);
        sandbox.fake("attempt.1.stderr", WITHHELD);

        assert_failed(&sandbox.run(&["--quiet", URL]), 4, "EXTRACTION_FAILED");
        assert!(!fetched_automatic_captions(&sandbox), "{file}");
    }
}

#[test]
fn the_automatic_caption_download_is_retried_with_the_same_credentials() {
    let sandbox = Sandbox::with_fixture("rolling");
    sandbox.fail_attempt(2, RATE_LIMIT);

    let run = sandbox.run(&["--quiet", "--cookies-from-browser", "firefox", URL]);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let calls = sandbox.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[1], calls[2]);
    for arg in ["--write-auto-subs", "--ignore-config", "firefox"] {
        assert!(calls[2].iter().any(|a| a == arg), "{arg}");
    }
}

#[test]
fn retries_keep_the_progress_lines_and_quiet_and_json_silence_them() {
    for (args, progress) in [
        (&[] as &[&str], "Fetching metadata\nFetching captions\n"),
        (&["--quiet"], ""),
        (&["--json"], ""),
    ] {
        let sandbox = Sandbox::with_fixture("talk");
        sandbox.fail_attempt(1, RATE_LIMIT);
        sandbox.fail_attempt(3, RATE_LIMIT);

        let run = sandbox.run(&[args, &[URL]].concat());

        assert_eq!((run.code, run.stderr.as_str()), (0, progress), "{args:?}");
    }
}

#[test]
fn json_failures_carry_the_code_and_nothing_yt_dlp_printed() {
    let traffic = "send: b'GET / HTTP/1.1\\r\\nCookie: SID=secret\\r\\n'\n";
    for (stderr, status, code, retryable) in [
        (
            "ERROR: x: Private video secret\n",
            3,
            "AUTH_REQUIRED",
            false,
        ),
        (
            "ERROR: x: Video unavailable secret\n",
            3,
            "VIDEO_UNAVAILABLE",
            false,
        ),
        (
            "ERROR: x: HTTP Error 429: secret\n",
            4,
            "RATE_LIMITED",
            true,
        ),
        (
            "ERROR: x: HTTP Error 502: secret\n",
            4,
            "NETWORK_ERROR",
            true,
        ),
    ] {
        let sandbox = Sandbox::with_fixture("rolling");
        // Fail the automatic caption download, every time it is tried.
        for n in 1..=4 {
            sandbox.fake(&format!("attempt.{n}.stdout"), traffic);
        }
        for n in 2..=4 {
            sandbox.fail_attempt(n, stderr);
        }
        sandbox.fake(
            "attempt.1.stdout",
            &format!(
                "{traffic}{}",
                std::fs::read_to_string(sandbox.path("fake/info.json")).unwrap()
            ),
        );
        sandbox.fake("info.json", "");

        let run = sandbox.run(&["--json", URL]);

        assert_eq!((run.code, run.stdout.as_str()), (status, ""), "{code}");
        assert!(!run.stderr.contains("secret"), "{}", run.stderr);
        let document: serde_json::Value = serde_json::from_str(&run.stderr).unwrap();
        assert_eq!(document["error"]["code"], code);
        assert_eq!(document["error"]["retryable"], retryable, "{code}");
    }
}
