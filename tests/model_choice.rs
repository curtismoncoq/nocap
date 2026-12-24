//! Which model transcribes a local file, and whether it is downloaded first.
//! The overrides exist only in debug builds.
#![cfg(debug_assertions)]

#[path = "support/stub_hub.rs"]
mod stub_hub;
mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use stub_hub::{PINNED, StubHub, WEIGHTS, finished};
use support::{Run, Sandbox};

const NANO: &str = "cohere-transcribe-2.0-nano";
const COHERE: &str = "cohere-transcribe-2.0";
const TURBO: &str = "whisper-large-v3-turbo";
/// English only, and unable to detect a language.
const PARAKEET: &str = "parakeet-tdt-0.6b-v2";
const ALL: [&str; 4] = [NANO, COHERE, TURBO, PARAKEET];
const FILE: &str = "team call.m4a";
const OFFLINE: &str = "[models]\nauto_download = false\n";

fn weights(id: &str) -> String {
    // The stub Hub serves nano.
    if id == NANO {
        WEIGHTS.to_owned()
    } else {
        format!("tiny {id} weights")
    }
}

fn entry(id: &str, languages: &[&str], detects: bool) -> Value {
    let digest: String = Sha256::digest(weights(id))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    json!({
        "id": id, "name": id, "role": "asr", "license": "mit",
        "repository": format!("handy-computer/{id}-gguf"), "revision": PINNED,
        "languages": languages, "timestampGranularities": ["word"], "quant": "Q8_0",
        "capabilities": {
            "streaming": false, "translate": false,
            "languageDetection": detects, "diarize": false,
        },
        "files": { "Q8_0": {
            "filename": format!("{id}-Q8_0.gguf"),
            "size": weights(id).len(), "sha256": digest,
        } },
    })
}

fn results(speed: f64, errors: &[(&str, f64)]) -> Value {
    let accuracy: serde_json::Map<String, Value> = errors
        .iter()
        .map(|&(language, error)| (language.to_owned(), json!({ "error": error })))
        .collect();
    json!({ "accuracy": accuracy, "performance": { "accelerated": speed } })
}

/// Parakeet is the fastest in English, then Nano, then Cohere; Cohere is the
/// most accurate. Turbo is the slowest and the broadest, and like the real
/// catalog measures Norwegian as `nb` though it advertises `no`.
fn catalog() -> Value {
    json!({
        "transcribeCpp": "0.6.0",
        "models": [
            entry(NANO, &["en", "fr"], true),
            entry(COHERE, &["en", "fr", "de"], true),
            entry(TURBO, &["en", "fr", "de", "no"], true),
            entry(PARAKEET, &["en"], false),
        ],
        "results": {
            NANO: results(30.0, &[("en", 4.0), ("fr", 5.0)]),
            COHERE: results(9.0, &[("en", 3.0), ("fr", 3.5), ("de", 3.0)]),
            TURBO: results(3.0, &[("en", 4.0), ("fr", 5.0), ("de", 4.0), ("nb", 8.0)]),
            PARAKEET: results(40.0, &[("en", 4.0)]),
        },
    })
}

fn install(sandbox: &Sandbox, id: &str) {
    let snapshot = sandbox.path(&format!(
        "hf/hub/models--handy-computer--{id}-gguf/snapshots/{PINNED}"
    ));
    fs::create_dir_all(&snapshot).unwrap();
    fs::write(snapshot.join(format!("{id}-Q8_0.gguf")), weights(id)).unwrap();
}

fn configure(sandbox: &Sandbox, toml: &str) {
    fs::create_dir_all(sandbox.path("config/nocap")).unwrap();
    fs::write(sandbox.path("config/nocap/config.toml"), toml).unwrap();
}

/// A recording with this language tag, ffmpeg, ffprobe and these models.
fn sandbox(installed: &[&str], toml: &str, tag: &str) -> Sandbox {
    let sandbox = Sandbox::new();
    for tool in ["ffmpeg", "ffprobe"] {
        symlink(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/support/fake-{tool}")),
            sandbox.path(&format!("bin/{tool}")),
        )
        .unwrap();
    }
    for id in installed {
        install(&sandbox, id);
    }
    configure(&sandbox, toml);
    // A moment of sound, which is not silence.
    let audio = 0.25f32.to_le_bytes().repeat(16);
    fs::write(sandbox.path("work").join(FILE), audio).unwrap();
    sandbox.fake("language", &format!("{tag}\n"));
    sandbox.fake("catalog.json", &catalog().to_string());
    sandbox.fake("engine.json", r#"{"text": "Hello.", "pieces": []}"#);
    sandbox
}

fn with_test_engine(mut command: Command, sandbox: &Sandbox) -> Command {
    command
        .env("NOCAP_TEST_CATALOG", sandbox.path("fake/catalog.json"))
        .env("NOCAP_TEST_INFERENCE", sandbox.path("fake/engine.json"));
    command
}

fn run(sandbox: &Sandbox, args: &[&str]) -> Run {
    let mut command = with_test_engine(sandbox.command(), sandbox);
    finished(command.args(args).arg(FILE).output().unwrap())
}

fn run_with_hub(hub: &StubHub, sandbox: &Sandbox, args: &[&str]) -> Run {
    let mut command = with_test_engine(hub.command(sandbox), sandbox);
    finished(command.args(args).arg(FILE).output().unwrap())
}

/// The model the transcript says it came from.
fn used(run: &Run) -> String {
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{}", run.stderr);
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    document["model"].as_str().unwrap().to_owned()
}

fn assert_failed(run: &Run, code: i32, error: &str, says: &str) {
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (code, ""),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.starts_with(&format!("error[{error}]: ")) && run.stderr.contains(says),
        "{error} {says}: {}",
        run.stderr
    );
}

fn hinted(sandbox: &Sandbox) -> Option<String> {
    fs::read_to_string(sandbox.path("fake/engine.json.hint")).ok()
}

/// (configuration, flags, language tag, installed models, expected model)
type Case<'a> = (&'a str, &'a [&'a str], &'a str, &'a [&'a str], &'a str);

fn check(cases: &[Case]) {
    for &(toml, flags, tag, installed, expected) in cases {
        let sandbox = sandbox(installed, toml, tag);

        let run = run(&sandbox, &[&["--json"], flags].concat());

        let case = format!("{toml:?} {flags:?} {tag:?} {installed:?}");
        assert_eq!(used(&run), expected, "{case}");
    }
}

const EN: &str = "languages = [\"en\"]\n";
const EN_FR: &str = "languages = [\"en\", \"fr\"]\n";

#[test]
fn unknown_speech_gets_a_model_that_can_detect_it() {
    check(&[
        ("", &[], "", &ALL, TURBO),
        (EN_FR, &[], "", &ALL, NANO),
        (EN, &[], "", &ALL, NANO),
        ("languages = [\"de\"]\n", &[], "", &ALL, COHERE),
        (
            "languages = [\"en\"]\npreference = \"accurate\"\n",
            &[],
            "",
            &ALL,
            COHERE,
        ),
    ]);
}

#[test]
fn a_known_language_comes_before_the_usual_ones() {
    check(&[
        ("", &["--lang", "en"], "", &ALL, PARAKEET),
        (EN, &["--lang", "en-US"], "", &ALL, PARAKEET),
        // One model for the current and the usual language.
        (
            "languages = [\"fr\"]\n",
            &["--lang", "de"],
            "",
            &ALL,
            COHERE,
        ),
        // None for both, so the current one wins.
        ("languages = [\"de\"]\n", &["--lang", "no"], "", &ALL, TURBO),
        ("", &["--lang", "nb"], "", &ALL, TURBO),
        ("", &[], "fre", &ALL, NANO),
        ("", &[], "fr-CA", &ALL, NANO),
        ("", &[], "ger", &ALL, COHERE),
        ("", &["--lang", "de"], "fre", &ALL, COHERE),
    ]);
}

#[test]
fn a_default_or_meaningless_tag_says_nothing() {
    check(&[
        ("", &[], "eng", &ALL, TURBO),
        ("", &[], "und", &ALL, TURBO),
        ("", &[], "mul", &ALL, TURBO),
        ("", &[], "zxx", &ALL, TURBO),
    ]);
}

#[test]
fn an_installed_model_is_used_before_a_better_one_is_downloaded() {
    check(&[
        ("", &["--lang", "en"], "", &[TURBO], TURBO),
        (EN_FR, &[], "", &[COHERE], COHERE),
    ]);
}

#[test]
fn only_the_hint_is_passed_on_and_no_guess_is_reported() {
    for (flags, tag, expected) in [
        (&["--lang", "fr"][..], "", Some("fr")),
        (&["--lang", "nb"], "", Some("no")),
        (&[], "fre", None),
        (&[], "", None),
    ] {
        let sandbox = sandbox(&ALL, EN_FR, tag);

        let run = run(&sandbox, &[&["--json"], flags].concat());

        assert_eq!(run.code, 0, "{}", run.stderr);
        let document: Value = serde_json::from_str(&run.stdout).unwrap();
        assert_eq!(document["language"], Value::Null);
        assert_eq!(hinted(&sandbox).as_deref(), expected, "{flags:?} {tag}");
    }
}

#[test]
fn routes_apply_to_the_known_language() {
    let routes = "languages = [\"fr\"]\n[models.routes]\nfr = \"whisper-turbo\"\n";
    check(&[
        (routes, &["--lang", "fr"], "", &ALL, TURBO),
        (routes, &[], "fre", &ALL, TURBO),
        // No route for English, and French is still a usual language.
        (routes, &["--lang", "en"], "", &ALL, NANO),
        // Usual languages are no proof of what is spoken.
        (routes, &[], "", &ALL, NANO),
        (routes, &["--lang", "fr", "--model", NANO], "", &ALL, NANO),
    ]);
}

#[test]
fn a_fallback_replaces_the_broad_model_for_unknown_speech() {
    let fallback = "[models]\nfallback = \"cohere-2\"\n";
    check(&[
        (fallback, &[], "", &ALL, COHERE),
        (fallback, &["--lang", "en"], "", &ALL, PARAKEET),
        (
            "languages = [\"en\"]\n[models]\nfallback = \"cohere-2\"\n",
            &[],
            "",
            &ALL,
            NANO,
        ),
    ]);
}

#[test]
fn a_model_that_cannot_serve_is_rejected_with_a_hint() {
    for (toml, flags, tag, code, error, says) in [
        (
            "",
            &["--model", PARAKEET][..],
            "fre",
            2,
            "INVALID_INPUT",
            "--lang",
        ),
        (
            "[models.routes]\nde = \"parakeet-v2\"\n",
            &["--lang", "de"],
            "",
            2,
            "INVALID_CONFIG",
            "models.routes",
        ),
        (
            "[models]\nfallback = \"parakeet-v2\"\n",
            &[],
            "",
            2,
            "INVALID_CONFIG",
            "models.fallback",
        ),
        (
            "",
            &["--lang", "english"],
            "",
            2,
            "INVALID_INPUT",
            "english",
        ),
        // A real language that no model here has.
        ("", &["--lang", "yue"], "", 2, "INVALID_INPUT", "yue"),
    ] {
        let sandbox = sandbox(&ALL, toml, tag);

        let run = run(&sandbox, &[&["--quiet"], flags].concat());

        assert_failed(&run, code, error, says);
    }
}

#[test]
fn without_downloads_names_the_pull_command_and_never_switches() {
    let routes = format!("{OFFLINE}routes = {{ fr = \"whisper-turbo\" }}\n");
    let fallback = format!("{OFFLINE}fallback = \"cohere-2\"\n");
    for (toml, flags, installed, pull) in [
        (OFFLINE, &[][..], &[][..], TURBO),
        (OFFLINE, &["--lang", "fr"], &[PARAKEET], NANO),
        (OFFLINE, &["--model", "cohere-2"], &[NANO, TURBO], COHERE),
        (&routes, &["--lang", "fr"], &[NANO, COHERE], TURBO),
        (&fallback, &[], &[TURBO], COHERE),
    ] {
        let sandbox = sandbox(installed, toml, "");

        let run = run(&sandbox, &[&["--quiet"], flags].concat());

        assert_failed(
            &run,
            5,
            "MODEL_UNAVAILABLE",
            &format!("`nocap models pull {pull}`"),
        );
    }
}

#[test]
fn downloads_the_chosen_model_saying_what_and_how_big() {
    let hub = StubHub::new();
    let sandbox = sandbox(&[], "", "");

    let first = run_with_hub(&hub, &sandbox, &["--json", "--lang", "fr"]);
    let second = run_with_hub(&hub, &sandbox, &["--lang", "fr"]);

    assert_eq!(used(&first), NANO);
    assert_eq!(hub.downloads(), 1);
    assert_eq!(second.code, 0, "{}", second.stderr);
    assert!(
        second.stderr.contains(&format!("Using {NANO} (17 B)")),
        "{}",
        second.stderr
    );
}

#[test]
fn progress_announces_a_download() {
    let hub = StubHub::new();
    let sandbox = sandbox(&[], "", "");

    let run = run_with_hub(&hub, &sandbox, &["--model", NANO]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stderr.contains(&format!("Downloading {NANO} (17 B)\n")),
        "{}",
        run.stderr
    );
}

#[test]
fn a_missing_pinned_model_is_the_only_one_tried() {
    // The stub has only nano, so this download fails.
    let hub = StubHub::new();
    let sandbox = sandbox(&[NANO, COHERE], "", "");

    let run = run_with_hub(&hub, &sandbox, &["--quiet", "--model", TURBO]);

    assert_failed(&run, 5, "MODEL_UNAVAILABLE", "404");
}

#[test]
fn a_failed_check_downloads_nothing() {
    for (breaking, code, error) in [
        (
            (|sandbox| fs::remove_file(sandbox.path("bin/ffmpeg")).unwrap()) as fn(&Sandbox),
            5,
            "MISSING_DEPENDENCY",
        ),
        (
            |sandbox| fs::remove_file(sandbox.path("bin/ffprobe")).unwrap(),
            5,
            "MISSING_DEPENDENCY",
        ),
        // Longer than the automatic limit of two hours.
        (
            |sandbox| {
                sandbox.fake(
                    "probe.json",
                    r#"{"streams":[{"index":0,"codec_type":"audio"}],"format":{"duration":"7201"}}"#,
                )
            },
            6,
            "DURATION_LIMIT",
        ),
        (
            |sandbox| fs::write(sandbox.path("work").join(FILE), "not audio").unwrap(),
            2,
            "INVALID_INPUT",
        ),
    ] {
        let hub = StubHub::new();
        let sandbox = sandbox(&[], "", "");
        breaking(&sandbox);

        let run = run_with_hub(&hub, &sandbox, &["--quiet", "--lang", "fr"]);

        assert_failed(&run, code, error, "");
        assert!(hub.requests().is_empty(), "{error}");
    }
}

#[test]
fn progress_names_a_better_model_that_is_not_installed() {
    let sandbox = sandbox(&[TURBO], "", "");

    let run = run(&sandbox, &["--lang", "en"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let line = format!("Using {TURBO} (35 B); {PARAKEET} ranks higher but is not installed\n");
    assert!(run.stderr.contains(&line), "{}", run.stderr);
}

/// Turbo, the broadest, is left without measurements.
fn unmeasure_turbo(sandbox: &Sandbox) {
    let mut catalog = catalog();
    catalog["results"].as_object_mut().unwrap().remove(TURBO);
    sandbox.fake("catalog.json", &catalog.to_string());
}

/// (usual languages, flags, installed models, expected model)
type Offline<'a> = (&'a str, &'a [&'a str], &'a [&'a str], &'a str);

fn offline(usual: &str) -> String {
    format!("{usual}{OFFLINE}")
}

const DE: &str = "languages = [\"de\"]\n";

fn check_offline(cases: &[Offline], change: fn(&Sandbox)) {
    for &(usual, flags, installed, expected) in cases {
        let sandbox = sandbox(installed, &offline(usual), "");
        change(&sandbox);

        let run = run(&sandbox, &[&["--json"], flags].concat());

        let case = format!("{usual:?} {flags:?} {installed:?}");
        assert_eq!(used(&run), expected, "{case}");
    }
}

#[test]
fn without_downloads_any_installed_model_for_the_known_language_serves() {
    check_offline(
        &[
            (DE, &["--lang", "fr"], &[NANO], NANO),
            // None has German too, so the ranking decides.
            (DE, &["--lang", "en"], &[NANO, PARAKEET], PARAKEET),
        ],
        |_| {},
    );
    check_offline(
        &[
            // Covering the usual language beats being measured.
            (DE, &["--lang", "fr"], &[NANO, TURBO], TURBO),
            (DE, &["--lang", "fr"], &[TURBO], TURBO),
            ("", &["--lang", "fr"], &[TURBO], TURBO),
            ("", &["--lang", "fr"], &[NANO, TURBO], NANO),
        ],
        unmeasure_turbo,
    );
}

#[test]
fn without_downloads_unknown_speech_takes_an_installed_model_that_detects_it() {
    check_offline(
        &[
            // The broadest, with no usual language to go by or none covered.
            ("", &[], &[NANO], NANO),
            ("", &[], &[NANO, COHERE, PARAKEET], COHERE),
            (DE, &[], &[NANO, PARAKEET], NANO),
        ],
        |_| {},
    );
    check_offline(&[(DE, &[], &[NANO, TURBO], TURBO)], unmeasure_turbo);
}

#[test]
fn says_when_the_usual_languages_are_not_all_covered() {
    let warning = "it does not support all your usual languages";
    for (usual, installed, warned) in [(DE, NANO, true), (EN_FR, NANO, false)] {
        let sandbox = sandbox(&[installed], &offline(usual), "");

        let run = run(&sandbox, &[]);

        assert_eq!(run.code, 0, "{}", run.stderr);
        assert_eq!(run.stderr.contains(warning), warned, "{}", run.stderr);
    }
}

#[test]
fn without_downloads_and_nothing_that_serves_asks_for_the_best_choice() {
    for (usual, flags, pull) in [
        ("", &[][..], TURBO),
        (DE, &[], COHERE),
        ("", &["--lang", "fr"], NANO),
    ] {
        // It cannot detect a language, and has only English.
        let sandbox = sandbox(&[PARAKEET], &offline(usual), "");

        let run = run(&sandbox, &[&["--quiet"], flags].concat());

        assert_failed(
            &run,
            5,
            "MODEL_UNAVAILABLE",
            &format!("`nocap models pull {pull}`"),
        );
    }
}

#[test]
fn with_downloads_the_better_model_is_still_fetched() {
    // The stub has only nano, so fetching Cohere fails.
    let hub = StubHub::new();
    let sandbox = sandbox(&[NANO], DE, "");

    let run = run_with_hub(&hub, &sandbox, &["--quiet", "--lang", "fr"]);

    assert_failed(&run, 5, "MODEL_UNAVAILABLE", "404");
}

#[test]
fn captions_choose_no_model_probe_nothing_and_ask_the_hub_nothing() {
    let hub = StubHub::new();
    let sandbox = Sandbox::with_fixture("talk");
    symlink(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake-ffprobe"),
        sandbox.path("bin/ffprobe"),
    )
    .unwrap();

    // Extracted, then cached.
    for _ in 0..2 {
        let mut command = hub.command(&sandbox);
        // Model choice would fail to read this.
        command.env("NOCAP_TEST_CATALOG", sandbox.path("fake/no-catalog.json"));
        let run = finished(
            command
                .args(["--lang", "en", "dQw4w9WgXcQ"])
                .output()
                .unwrap(),
        );

        assert_eq!(run.code, 0, "{}", run.stderr);
    }

    assert_eq!(sandbox.calls().len(), 2);
    assert!(hub.requests().is_empty());
    assert!(!sandbox.path("fake/ffprobe.argv").exists());
}
