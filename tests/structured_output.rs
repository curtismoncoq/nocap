//! `--json`, `--timestamps`, `--quiet`, progress and structured errors.

mod support;

use serde_json::{Value, json};
use support::{Run, Sandbox};

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

const DOCUMENT: &str = concat!(
    r#"{"version":1,"kind":"transcript","video_id":"dQw4w9WgXcQ","#,
    r#""url":"https://www.youtube.com/watch?v=dQw4w9WgXcQ","#,
    r#""title":"How Tides Work","channel":"Coastal Science","published":"2024-03-07","#,
    r#""duration":213.0,"linked_time":null,"language":"en","source":"manual_captions","#,
    r#""model":null,"caption_track":{"id":"en","type":"manual"},"audio_track":null,"#,
    r#""chapters":[],"segments":["#,
    r#"{"start":0.0,"end":2.5,"text":"The moon pulls on the ocean,"},"#,
    r#"{"start":2.5,"end":5.5,"text":"and the sun helps a little."},"#,
    r#"{"start":6.0,"end":8.0,"text":"That is why tides rise twice a day."}],"#,
    r#""truncated":false,"continuation_time":null}"#,
    "\n"
);

fn json_error(run: &Run) -> Value {
    assert_eq!(run.stdout, "");
    let document: Value = serde_json::from_str(&run.stderr).expect(&run.stderr);
    document["error"].clone()
}

#[test]
fn prints_one_version_1_document() {
    let sandbox = Sandbox::with_fixture("talk");

    let run = sandbox.run(&["--json", URL]);

    assert_eq!(run.stderr, "");
    assert_eq!(run.stdout, DOCUMENT);
    assert_eq!(run.code, 0);
}

#[test]
fn unknown_fields_are_null_and_the_linked_time_is_kept() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake(
        "info.json",
        r#"{"language": "en", "subtitles": {"en": []}}"#,
    );

    let run = sandbox.run(&["--json", &format!("{URL}&t=1m30s")]);

    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    for field in ["title", "channel", "published", "duration", "model"] {
        assert_eq!(document.get(field), Some(&Value::Null), "{field}");
    }
    assert_eq!(document["linked_time"], json!(90));
}

#[test]
fn failures_are_structured_json_on_stderr() {
    let sandbox = Sandbox::with_fixture("talk");
    sandbox.fake("info.json", r#"{"language": "en"}"#);

    let run = sandbox.run(&["--json", "--captions-only", URL]);

    assert_eq!(run.code, 3);
    let error = json_error(&run);
    assert_eq!(error["code"], "NO_CAPTIONS");
    assert_eq!(error["retryable"], false);
    assert!(!error["message"].as_str().unwrap().is_empty());
    assert!(!error["hint"].as_str().unwrap().is_empty());
}

#[test]
fn usage_errors_are_json_when_json_was_requested() {
    let sandbox = Sandbox::new();

    for args in [
        &["--json"] as &[&str],
        &["--json", "--nope", URL],
        &["--nope", "--json"],
        &["one", "two", "--json"],
        &["--json=yes", URL],
    ] {
        let run = sandbox.run(args);

        assert_eq!(run.code, 2, "{args:?}");
        let error = json_error(&run);
        assert_eq!(error["code"], "INVALID_INPUT", "{args:?}");
        assert_eq!(error["hint"], "Run `nocap --help`.");
    }
}

#[test]
fn json_after_the_option_terminator_is_not_a_request_for_json() {
    let run = Sandbox::new().run(&["--", "one", "--json"]);

    assert_eq!(run.code, 2);
    assert!(run.stderr.starts_with("error[INVALID_INPUT]: "));
}

#[test]
fn adds_paragraph_times_on_request() {
    let sandbox = Sandbox::with_fixture("talk");

    let run = sandbox.run(&["--timestamps", URL]);

    assert!(
        run.stdout.ends_with(
            "## Transcript\n\n[0:00] The moon pulls on the ocean, and the sun helps a little. \
             That is why tides rise twice a day.\n"
        ),
        "{}",
        run.stdout
    );
}

#[test]
fn reports_plain_progress_on_stderr_when_it_is_not_a_terminal() {
    let sandbox = Sandbox::with_fixture("talk");

    let run = sandbox.run(&[URL]);

    assert_eq!(run.stderr, "Fetching metadata\nFetching captions\n");
    assert!(run.stdout.starts_with("# How Tides Work\n"));
}

#[test]
fn quiet_suppresses_progress_but_not_errors() {
    let sandbox = Sandbox::with_fixture("talk");
    assert_eq!(sandbox.run(&["--quiet", URL]).stderr, "");

    sandbox.fake("captions.en.json3", r#"{"events": []}"#);
    sandbox.fake("auto.en-orig.json3", r#"{"events": []}"#);
    let run = sandbox.run(&["--quiet", "--no-cache", "--captions-only", URL]);

    assert_eq!(run.code, 3);
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.starts_with("error[NO_CAPTIONS]: "),
        "{}",
        run.stderr
    );
}

#[test]
fn redraws_one_status_line_on_a_terminal_and_clears_it() {
    let sandbox = Sandbox::with_fixture("talk");

    let stderr = sandbox.stderr_on_terminal(&[URL]);

    assert_eq!(
        stderr,
        "\r\x1b[2KFetching metadata…\r\x1b[2KFetching captions…\r\x1b[2K"
    );
}
