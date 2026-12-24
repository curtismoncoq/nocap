//! `--lang` and `--audio-lang`: choosing captions and the audio they belong to.

mod support;

use serde_json::{Value, json};
use support::{Run, Sandbox};

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
const INFO: &str = include_str!("fixtures/dubbed/info.json");

/// A json3 track with one cue, or with none.
fn track(text: Option<&str>) -> String {
    let events: Vec<Value> = text
        .map(|text| json!({"tStartMs": 0, "dDurationMs": 1000, "segs": [{"utf8": text}]}))
        .into_iter()
        .collect();
    json!({"wireMagic": "pb3", "events": events}).to_string()
}

/// English speech with English and French subtitles, German and French machine
/// translations, and German and French dubs. Every caption file holds its name.
fn multilingual() -> Sandbox {
    let sandbox = Sandbox::with_fixture("dubbed");
    for name in [
        "captions.en",
        "captions.fr",
        "auto.en",
        "auto.en-orig",
        "auto.de",
        "auto.fr",
    ] {
        sandbox.fake(&format!("{name}.json3"), &track(Some(name)));
    }
    sandbox
}

/// `multilingual` with its metadata changed.
fn altered(change: impl FnOnce(&mut Value)) -> Sandbox {
    let sandbox = multilingual();
    let mut info: Value = serde_json::from_str(INFO).unwrap();
    change(&mut info);
    sandbox.fake("info.json", &info.to_string());
    sandbox
}

/// The dubbed video with French speech recognised in its French dub.
fn recognised_dub() -> Sandbox {
    let sandbox = altered(|info| {
        info["automatic_captions"]["fr-orig"] =
            json!([{"ext": "json3", "url": "https://example.invalid/t?kind=asr&lang=fr"}]);
    });
    sandbox.fake("auto.fr-orig.json3", &track(Some("auto.fr-orig")));
    sandbox
}

fn run(sandbox: &Sandbox, args: &[&str]) -> Run {
    sandbox.run(&[&["--quiet"], args, &[URL]].concat())
}

/// The language, source and text of a successful JSON transcript.
fn read(sandbox: &Sandbox, args: &[&str]) -> (String, String, String) {
    let run = run(sandbox, &[args, &["--json"]].concat());
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    let field = |value: &Value| value.as_str().unwrap().to_owned();
    (
        field(&document["language"]),
        field(&document["source"]),
        field(&document["segments"][0]["text"]),
    )
}

fn expected(language: &str, source: &str, text: &str) -> (String, String, String) {
    (language.into(), source.into(), text.into())
}

/// The error of a failed request, which printed no transcript.
fn failure(sandbox: &Sandbox, args: &[&str]) -> (i32, Value) {
    let run = run(sandbox, &[args, &["--json"]].concat());
    assert_eq!(run.stdout, "", "{args:?}");
    let mut document: Value = serde_json::from_str(&run.stderr).expect(&run.stderr);
    (run.code, document["error"].take())
}

fn downloads(sandbox: &Sandbox) -> usize {
    sandbox.calls().len() - 1
}

#[test]
fn lang_prefers_human_captions_then_recognised_speech_then_a_translation() {
    let sandbox = multilingual();
    assert_eq!(
        read(&sandbox, &["--lang", "en"]),
        expected("en", "manual_captions", "captions.en")
    );

    let sandbox = multilingual();
    sandbox.fake("captions.en.json3", &track(None));
    assert_eq!(
        read(&sandbox, &["--lang", "EN"]),
        expected("en", "automatic_captions", "auto.en-orig")
    );

    let sandbox = multilingual();
    assert_eq!(
        read(&sandbox, &["--lang", "fr"]),
        expected("fr", "manual_captions", "captions.fr")
    );
}

#[test]
fn a_requested_translation_is_marked_as_one() {
    let sandbox = multilingual();
    sandbox.fake("captions.fr.json3", &track(None));

    assert_eq!(
        read(&sandbox, &["--lang", "fr"]),
        expected("fr-t-en", "automatic_captions", "auto.fr")
    );

    let run = run(&multilingual(), &["--lang", "de"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains(
            "- Language: de-t-en (machine translation from en)\n- Source: automatic_captions\n"
        ),
        "{}",
        run.stdout
    );
}

#[test]
fn a_bare_code_takes_any_variant_and_a_variant_takes_the_bare_track() {
    let sandbox = altered(|info| {
        info["subtitles"] = json!({"en-GB": [], "zh-Hans": []});
    });
    sandbox.fake("captions.en-GB.json3", &track(Some("british")));
    assert_eq!(
        read(&sandbox, &["--lang", "en"]),
        expected("en-GB", "manual_captions", "british")
    );
    assert_eq!(
        failure(&sandbox, &["--lang", "zh-Hant"]).1["code"],
        "LANGUAGE_UNAVAILABLE"
    );

    assert_eq!(
        read(&multilingual(), &["--lang", "en-US"]),
        expected("en", "manual_captions", "captions.en")
    );
}

#[test]
fn an_unavailable_language_lists_what_there_is() {
    // Spanish is offered only as an HLS playlist, which cannot be read.
    for code in ["es", "it"] {
        let sandbox = multilingual();

        let (status, error) = failure(&sandbox, &["--lang", code]);

        assert_eq!(status, 3);
        assert_eq!(error["code"], "LANGUAGE_UNAVAILABLE");
        assert_eq!(
            error["hint"],
            "Available captions: manual: en, fr; automatic: en; \
             machine_translation: 2 languages, listed by `--info --json`."
        );
        assert_eq!(downloads(&sandbox), 0);
    }
}

#[test]
fn the_list_of_what_there_is_stays_short() {
    let sandbox = altered(|info| {
        for n in 100..400 {
            info["subtitles"][format!("x{n}")] = json!([]);
        }
    });

    let (_, error) = failure(&sandbox, &["--lang", "it"]);

    let hint = error["hint"].as_str().unwrap();
    assert!(hint.len() < 300, "{hint}");
    assert!(hint.contains("and 282 more"), "{hint}");
}

#[test]
fn lang_settles_an_unknown_original_language() {
    let two_languages = || {
        let sandbox = recognised_dub();
        let mut info: Value =
            serde_json::from_str(&std::fs::read_to_string(sandbox.path("fake/info.json")).unwrap())
                .unwrap();
        info["language"] = Value::Null;
        info["subtitles"] = json!({});
        // One of these is marked as the original.
        info["formats"] = json!([]);
        sandbox.fake("info.json", &info.to_string());
        sandbox
    };

    let (status, error) = failure(&two_languages(), &[]);
    assert_eq!(status, 3);
    assert_eq!(
        error["hint"],
        "Choose one with `--lang CODE`, or pass --transcribe to transcribe the audio."
    );

    assert_eq!(
        read(&two_languages(), &["--lang", "fr"]),
        expected("fr", "automatic_captions", "auto.fr-orig")
    );
}

#[test]
fn a_track_marked_as_the_original_audio_settles_the_language() {
    let sandbox = altered(|info| {
        let info = info.as_object_mut().unwrap();
        info.remove("language");
        info.remove("automatic_captions");
    });

    assert_eq!(
        read(&sandbox, &[]),
        expected("en", "manual_captions", "captions.en")
    );
}

#[test]
fn an_original_audio_track_that_names_no_language_does_not_hide_captions() {
    let sandbox = altered(|info| {
        info.as_object_mut().unwrap().remove("language");
        for format in info["formats"].as_array_mut().unwrap() {
            if format["language"] == "en-US" {
                format["language"] = json!("und");
            }
        }
        info["subtitles"] = json!({"en": info["subtitles"]["en"]});
    });

    assert_eq!(
        read(&sandbox, &[]),
        expected("en", "manual_captions", "captions.en")
    );
}

#[test]
fn every_human_variant_of_the_original_language_comes_before_automatic_captions() {
    let sandbox = altered(|info| {
        info["subtitles"]["en-US"] = json!([{"ext": "json3", "url": "https://example.invalid/t"}]);
    });
    sandbox.fake("captions.en-US.json3", &track(None));

    assert_eq!(
        read(&sandbox, &[]),
        expected("en", "manual_captions", "captions.en")
    );
}

#[test]
fn the_original_audio_reads_the_same_captions_as_no_choice() {
    for args in [["--audio-lang", "en-US"], ["--audio-lang", "en"]] {
        assert_eq!(
            read(&multilingual(), &args),
            expected("en", "manual_captions", "captions.en"),
            "{args:?}"
        );
    }
}

#[test]
fn a_dub_reads_only_speech_recognised_in_it() {
    for args in [
        &["--audio-lang", "fr"][..],
        &["--audio-lang", "fr", "--lang", "fr"],
    ] {
        let sandbox = recognised_dub();

        assert_eq!(
            read(&sandbox, args),
            expected("fr", "automatic_captions", "auto.fr-orig"),
            "{args:?}"
        );
        assert_eq!(downloads(&sandbox), 1);
    }
}

#[test]
fn a_dub_without_recognised_speech_has_no_captions() {
    // French subtitles and translations are not what the dub says, and the
    // English audio description is not the English speech either.
    for code in ["fr", "de", "en-desc"] {
        let sandbox = multilingual();

        let (status, error) = failure(&sandbox, &["--captions-only", "--audio-lang", code]);

        assert_eq!((status, &error["code"]), (3, &json!("NO_CAPTIONS")));
        assert!(
            error["hint"].as_str().unwrap().contains("--audio-lang"),
            "{error}"
        );
        assert_eq!(downloads(&sandbox), 0, "{code}");
    }
}

#[test]
fn a_dub_refuses_captions_in_another_language() {
    let sandbox = recognised_dub();

    let (status, error) = failure(&sandbox, &["--audio-lang", "fr", "--lang", "en"]);

    assert_eq!(
        (status, &error["code"]),
        (3, &json!("LANGUAGE_UNAVAILABLE"))
    );
    assert_eq!(downloads(&sandbox), 0);
}

#[test]
fn an_unavailable_audio_track_lists_what_there_is() {
    let sandbox = multilingual();

    let (status, error) = failure(&sandbox, &["--audio-lang", "es"]);

    assert_eq!(
        (status, &error["code"]),
        (3, &json!("LANGUAGE_UNAVAILABLE"))
    );
    assert_eq!(
        error["hint"],
        "Available audio: original: en-US; dubbed: de, fr; audio_description: en-desc."
    );
    assert_eq!(downloads(&sandbox), 0);
}

#[test]
fn a_code_matching_several_dubs_must_say_which() {
    let sandbox = altered(|info| {
        for code in ["es-ES", "es-419"] {
            info["formats"]
                .as_array_mut()
                .unwrap()
                .push(json!({"vcodec": "none", "language": code}));
        }
    });

    let (status, error) = failure(&sandbox, &["--audio-lang", "es"]);

    assert_eq!(status, 3);
    let hint = error["hint"].as_str().unwrap();
    assert!(hint.contains("es-419") && hint.contains("es-ES"), "{hint}");
}

#[test]
fn a_single_unlabelled_track_is_chosen_by_the_video_language() {
    let sandbox = altered(|info| {
        info["formats"] = json!([{"vcodec": "none", "language": null}]);
    });

    assert_eq!(
        read(&sandbox, &["--audio-lang", "en"]),
        expected("en", "manual_captions", "captions.en")
    );
}

#[test]
fn every_id_info_prints_is_accepted() {
    let listing = run(&multilingual(), &["--info", "--json"]);
    let info: Value = serde_json::from_str(&listing.stdout).unwrap();
    for track in info["caption_tracks"].as_array().unwrap() {
        let id = track["id"].as_str().unwrap();
        let run = run(&multilingual(), &["--lang", id]);
        assert_eq!(run.code, 0, "--lang {id}: {}", run.stderr);
    }
    for track in info["audio_tracks"].as_array().unwrap() {
        let id = track["id"].as_str().unwrap();
        let run = run(&recognised_dub(), &["--captions-only", "--audio-lang", id]);
        // A track may have no captions, but it is never unknown.
        assert!(
            run.code == 0 || run.stderr.starts_with("error[NO_CAPTIONS]"),
            "--audio-lang {id}: {}",
            run.stderr
        );
    }
}

#[test]
fn withheld_captions_are_not_an_unavailable_language() {
    let sandbox = multilingual();
    sandbox.fake(
        "stderr",
        "WARNING: There are missing subtitles languages because a PO token was not provided\n",
    );

    let (status, error) = failure(&sandbox, &["--lang", "it"]);

    assert_eq!((status, &error["code"]), (4, &json!("EXTRACTION_FAILED")));

    // A withheld human track is not passed over for a translation.
    let (status, _) = failure(&sandbox, &["--lang", "de"]);
    assert_eq!(status, 4);
}

#[test]
fn inspection_takes_no_language_choice() {
    for args in [["--info", "--lang"], ["--chapters", "--audio-lang"]] {
        let sandbox = multilingual();

        let (status, _) = failure(&sandbox, &[args[0], args[1], "en"]);

        assert_eq!(status, 2);
        assert_eq!(sandbox.calls().len(), 0);
    }
}

#[test]
fn language_choices_and_subcommands_do_not_mix() {
    let sandbox = multilingual();

    for flag in ["--lang", "--audio-lang"] {
        for args in [
            &[flag, "en", "models", "list"][..],
            &["models", "list", flag, "en"],
            &["models", "recommend", flag, "en"],
            &["models", "pull", "cohere-2-nano", flag, "en"],
            &["models", "remove", "cohere-2-nano", flag, "en"],
            &[flag, "en", "setup"],
            &["setup", flag, "en"],
            &[flag, "en", "cache", "list"],
            &["cache", "list", flag, "en"],
            &["cache", "clear", flag, "en"],
        ] {
            let run = sandbox.run(args);
            assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{args:?}");
            assert!(
                run.stderr.starts_with("error[INVALID_INPUT]: "),
                "{}",
                run.stderr
            );
        }
    }
    assert!(sandbox.calls().is_empty());
}

fn configure(sandbox: &Sandbox, toml: &str) {
    std::fs::create_dir_all(sandbox.path("config/nocap")).unwrap();
    std::fs::write(sandbox.path("config/nocap/config.toml"), toml).unwrap();
}

/// They say which models suit, not which captions or audio to read.
#[test]
fn configured_languages_never_choose_captions() {
    for languages in ["['fr']", "['de', 'fr']"] {
        let sandbox = multilingual();
        configure(&sandbox, &format!("languages = {languages}\n"));

        assert_eq!(
            read(&sandbox, &[]),
            read(&multilingual(), &[]),
            "{languages}"
        );
        assert_eq!(
            read(&sandbox, &["--lang", "fr"]),
            expected("fr", "manual_captions", "captions.fr"),
        );
    }
}

#[test]
fn configured_json_applies_to_language_failures() {
    let sandbox = multilingual();
    configure(&sandbox, "[output]\nformat = 'json'\n");

    for args in [["--lang", "ja"], ["--audio-lang", "ja"]] {
        let (code, error) = failure(&sandbox, &args);

        assert_eq!(code, 3, "{args:?}");
        assert_eq!(error["code"], "LANGUAGE_UNAVAILABLE", "{args:?}");
    }
}

#[test]
fn a_broken_configuration_does_not_hide_usage_errors() {
    let sandbox = multilingual();
    configure(&sandbox, "nonsense");

    for args in [
        &["--lang"][..],
        &["--info", "--lang", "en", URL],
        &["--chapters", "--audio-lang", "en", URL],
        &["setup", "--lang", "en"],
    ] {
        let run = sandbox.run(args);
        assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{args:?}");
        assert!(
            run.stderr.starts_with("error[INVALID_INPUT]: "),
            "{}",
            run.stderr
        );
    }
    assert!(sandbox.calls().is_empty());
}
