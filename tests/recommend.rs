//! `nocap models recommend` against synthetic catalogs and weights.
//! Expected picks are worked out by hand in the comments.
//! The catalog override exists only in debug builds.
#![cfg(debug_assertions)]

mod support;

use std::fs;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::{Run, Sandbox};

const FULL: &str = "cohere-transcribe-2.0";
const NANO: &str = "cohere-transcribe-2.0-nano";
const UNIFIED: &str = "parakeet-unified-en-0.6b";
const V2: &str = "parakeet-tdt-0.6b-v2";
const V3: &str = "parakeet-tdt-0.6b-v3";
const WHISPER: &str = "whisper-large-v3";
const TURBO: &str = "whisper-large-v3-turbo";
const REVISION: &str = "1111111111111111111111111111111111111111";

struct Fake {
    id: &'static str,
    languages: &'static [&'static str],
    errors: &'static [(&'static str, f64)],
    /// Realtime factor on the accelerated tier: 30 / this = seconds per 30 s.
    speed: Option<f64>,
    size: u64,
}

fn fake(
    id: &'static str,
    errors: &'static [(&'static str, f64)],
    speed: f64,
    languages: &'static [&'static str],
) -> Fake {
    Fake {
        id,
        languages,
        errors,
        speed: Some(speed),
        size: 100,
    }
}

/// Tiny weights unique to the model, exactly `size` bytes long.
fn weights(model: &Fake) -> String {
    format!("{:.<1$}", model.id, model.size as usize)
}

fn catalog(sandbox: &Sandbox, models: &[Fake]) {
    let mut entries = Vec::new();
    let mut results = serde_json::Map::new();
    for model in models {
        let sha256: String = Sha256::digest(weights(model))
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        entries.push(json!({
            "id": model.id,
            "name": model.id,
            "role": "asr",
            "repository": format!("handy-computer/{}-gguf", model.id),
            "revision": REVISION,
            "quant": "Q8_0",
            "files": { "Q8_0": {
                "filename": format!("{}.gguf", model.id),
                "size": model.size,
                "sha256": sha256,
            } },
            "license": "mit",
            "capabilities": {
                "streaming": false,
                "translate": false,
                "languageDetection": true,
                "diarize": false,
            },
            "timestampGranularities": ["word"],
            "languages": model.languages,
        }));
        let accuracy: serde_json::Map<_, _> = model
            .errors
            .iter()
            .map(|(language, error)| (language.to_string(), json!({ "error": error })))
            .collect();
        results.insert(
            model.id.to_owned(),
            json!({ "accuracy": accuracy, "performance": { "accelerated": model.speed } }),
        );
    }
    let document = json!({ "transcribeCpp": "0.6.0", "models": entries, "results": results });
    fs::write(sandbox.path("work/catalog.json"), document.to_string()).unwrap();
}

fn install(sandbox: &Sandbox, model: &Fake) {
    let dir = sandbox.path(&format!(
        "hf/hub/models--handy-computer--{}-gguf/snapshots/{REVISION}",
        model.id
    ));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{}.gguf", model.id)), weights(model)).unwrap();
}

fn run(sandbox: &Sandbox, args: &[&str]) -> Run {
    let mut command = sandbox.command();
    command
        .env("NOCAP_TEST_CATALOG", sandbox.path("work/catalog.json"))
        .args(["models", "recommend"])
        .args(args);
    let output = command.output().unwrap();
    Run {
        code: output.status.code().unwrap(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

fn recommend(sandbox: &Sandbox, languages: &str, preference: &str) -> Value {
    let run = run(
        sandbox,
        &[
            "--languages",
            languages,
            "--preference",
            preference,
            "--json",
        ],
    );
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    serde_json::from_str(&run.stdout).unwrap()
}

fn best(sandbox: &Sandbox, languages: &str, preference: &str) -> Value {
    recommend(sandbox, languages, preference)["best"]["id"].clone()
}

/// The figures of the ticket's example: 30 / 31.34 = 0.96 s, 30 / 9.41 = 3.19 s.
fn cohere_pair() -> [Fake; 2] {
    let both: &[&str] = &["en", "fr"];
    [
        fake(FULL, &[("en", 3.27), ("fr", 3.68)], 9.41, both),
        fake(NANO, &[("en", 4.05), ("fr", 4.86)], 31.34, both),
    ]
}

#[test]
fn english_and_french_fast_selects_nano() {
    let sandbox = Sandbox::new();
    catalog(&sandbox, &cohere_pair());

    // Nano trails by 4.05 - 3.27 = 0.78 and 4.86 - 3.68 = 1.18, both within
    // 1.5 points, and it is faster. Geometric means: sqrt(4.05 * 4.86) = 4.44.
    assert_eq!(
        recommend(&sandbox, "en,fr", "fast"),
        json!({
            "version": 1,
            "kind": "recommendation",
            "languages": ["en", "fr"],
            "uncovered": [],
            "preference": "fast",
            "speed_estimated_on": "AMD Ryzen 7 PRO 4750U (Vulkan), not this computer",
            "best": {
                "id": NANO,
                "size_bytes": 100,
                "installed": false,
                "path": null,
                "estimated_seconds_per_30s": 0.96,
                "error_percent": { "en": 4.05, "fr": 4.86 },
                "mean_error_percent": 4.44,
                "worst_error_percent": 4.86,
            },
            "installed_alternatives": [],
            "would_use": NANO,
            "unranked": [],
        })
    );
    // accurate: sqrt(3.27 * 3.68) = 3.47 < 4.44.
    assert_eq!(best(&sandbox, "en,fr", "accurate"), FULL);
    // balanced: 4.44 * 0.96 = 4.3 < 3.47 * 3.19 = 11.1.
    assert_eq!(best(&sandbox, "en,fr", "balanced"), NANO);

    let readable = run(&sandbox, &["--languages", "en,fr"]);
    assert_eq!((readable.code, readable.stderr.as_str()), (0, ""));
    assert_eq!(
        readable.stdout,
        "\
Languages: en, fr
Preference: fast
Speeds are estimates from AMD Ryzen 7 PRO 4750U (Vulkan), not this computer.

Best: cohere-transcribe-2.0-nano (not installed)
  Estimated speed: 0.96 s per 30 s of audio
  Error: en 4.05%, fr 4.86% (geometric mean 4.44%, worst 4.86%)
  Size: 100 B

Installed alternatives: none

Would use: cohere-transcribe-2.0-nano (needs download: nocap models pull cohere-transcribe-2.0-nano)
"
    );
    assert!(sandbox.calls().is_empty());
}

#[test]
fn the_built_in_catalog_recommends_nano_for_english_and_french() {
    let sandbox = Sandbox::new();

    let output = sandbox.run(&["models", "recommend", "--languages", "en,fr", "--json"]);

    assert_eq!((output.code, output.stderr.as_str()), (0, ""));
    let document: Value = serde_json::from_str(&output.stdout).unwrap();
    assert_eq!(document["best"]["id"], NANO);
    assert_eq!(document["best"]["estimated_seconds_per_30s"], 0.96);
}

#[test]
fn the_three_preferences_can_each_pick_differently() {
    let sandbox = Sandbox::new();
    let en: &[&str] = &["en"];
    catalog(
        &sandbox,
        &[
            fake(UNIFIED, &[("en", 8.0)], 60.0, en), // 0.5 s
            fake(V2, &[("en", 5.5)], 30.0, en),      // 1 s
            fake(V3, &[("en", 4.0)], 10.0, en),      // 3 s
        ],
    );

    // fast: V2 is exactly 5.5 - 4.0 = 1.5 behind, so still in; Unified is 4
    // behind. accurate: 4.0 is lowest. balanced: 8 * 0.5 = 4, 5.5 * 1 = 5.5,
    // 4 * 3 = 12.
    assert_eq!(best(&sandbox, "en", "fast"), V2);
    assert_eq!(best(&sandbox, "en", "accurate"), V3);
    assert_eq!(best(&sandbox, "en", "balanced"), UNIFIED);
}

#[test]
fn fast_requires_every_language_to_be_close() {
    let sandbox = Sandbox::new();
    let both: &[&str] = &["en", "fr"];
    catalog(
        &sandbox,
        &[
            fake(FULL, &[("en", 4.0), ("fr", 4.0)], 10.0, both),
            // Better on average, but 1.6 behind in French.
            fake(NANO, &[("en", 2.0), ("fr", 5.6)], 60.0, both),
            fake(V3, &[("en", 2.0), ("fr", 4.0)], 1.0, both),
        ],
    );

    // Best per language: en 2.0, fr 4.0. FULL is 2 behind in en, NANO 1.6 in
    // fr, so only V3 is shortlisted although it is the slowest.
    assert_eq!(best(&sandbox, "en,fr", "fast"), V3);
}

#[test]
fn an_empty_fast_shortlist_takes_the_smallest_worst_gap_then_latency() {
    let sandbox = Sandbox::new();
    let both: &[&str] = &["en", "fr"];
    let lopsided = || {
        [
            fake(FULL, &[("en", 3.0), ("fr", 9.0)], 30.0, both), // worst gap 6
            fake(NANO, &[("en", 9.0), ("fr", 3.0)], 15.0, both), // worst gap 6
        ]
    };
    // Equal gaps: the faster one.
    catalog(&sandbox, &lopsided());
    assert_eq!(best(&sandbox, "en,fr", "fast"), FULL);

    // Best stays 3.0 / 3.0; V3 is 2 behind in both, which is still not within
    // 1.5 but beats 6 despite being far slower.
    let [full, nano] = lopsided();
    let even = fake(V3, &[("en", 5.0), ("fr", 5.0)], 1.0, both);
    catalog(&sandbox, &[full, nano, even]);
    assert_eq!(best(&sandbox, "en,fr", "fast"), V3);
}

#[test]
fn accurate_uses_the_geometric_mean() {
    let sandbox = Sandbox::new();
    let both: &[&str] = &["en", "fr"];
    catalog(
        &sandbox,
        &[
            fake(FULL, &[("en", 1.0), ("fr", 9.0)], 10.0, both),
            fake(NANO, &[("en", 4.0), ("fr", 4.0)], 10.0, both),
        ],
    );

    // sqrt(1 * 9) = 3 < 4, though the arithmetic mean 5 is higher.
    assert_eq!(best(&sandbox, "en,fr", "accurate"), FULL);
}

#[test]
fn ties_go_to_smaller_weights_then_the_stable_id() {
    let sandbox = Sandbox::new();
    let en: &[&str] = &["en"];
    let twin = |id, size| Fake {
        size,
        ..fake(id, &[("en", 4.0)], 30.0, en)
    };

    for preference in ["fast", "accurate", "balanced"] {
        catalog(&sandbox, &[twin(UNIFIED, 200), twin(V3, 100)]);
        assert_eq!(best(&sandbox, "en", preference), V3);

        // "parakeet-tdt-0.6b-v2" sorts before "...-v3", whatever the order.
        catalog(&sandbox, &[twin(V3, 100), twin(V2, 100)]);
        assert_eq!(best(&sandbox, "en", preference), V2);
    }
}

#[test]
fn models_missing_a_measurement_are_not_ranked() {
    let sandbox = Sandbox::new();
    let both: &[&str] = &["en", "fr"];
    let unmeasured = || Fake {
        speed: None,
        ..fake(V3, &[("en", 1.0), ("fr", 1.0)], 0.0, both)
    };
    catalog(
        &sandbox,
        &[
            // No French figure, then no speed. Neither may set the best error.
            fake(FULL, &[("en", 1.0)], 90.0, both),
            unmeasured(),
            fake(NANO, &[("en", 4.0), ("fr", 4.0)], 10.0, both),
        ],
    );
    install(&sandbox, &unmeasured());

    for preference in ["fast", "accurate", "balanced"] {
        let document = recommend(&sandbox, "en,fr", preference);
        assert_eq!(document["best"]["id"], NANO);
        assert_eq!(document["unranked"], json!([FULL, V3]));
        assert_eq!(document["installed_alternatives"], json!([]));
    }
    let readable = run(&sandbox, &["--languages", "en,fr"]);
    assert!(
        readable.stdout.contains(&format!(
            "Not ranked for lack of published measurements (still selectable): {FULL}, {V3}\n"
        )),
        "{}",
        readable.stdout
    );
}

#[test]
fn covering_all_usual_languages_beats_a_better_narrow_model() {
    let sandbox = Sandbox::new();
    catalog(
        &sandbox,
        &[
            fake(UNIFIED, &[("en", 1.0)], 90.0, &["en"]),
            fake(V3, &[("en", 8.0), ("fr", 8.0)], 1.0, &["en", "fr"]),
        ],
    );

    assert_eq!(best(&sandbox, "en", "fast"), UNIFIED);
    assert_eq!(best(&sandbox, "en,fr", "fast"), V3);
}

#[test]
fn a_language_supported_without_a_measurement_still_has_to_be_supported() {
    let sandbox = Sandbox::new();
    catalog(
        &sandbox,
        &[
            fake(NANO, &[("en", 4.0)], 30.0, &["en"]),
            fake(TURBO, &[("en", 5.0)], 10.0, &["en", "haw"]),
        ],
    );

    let document = recommend(&sandbox, "en,haw", "fast");

    assert_eq!(document["best"]["id"], TURBO);
    assert_eq!(document["uncovered"], json!(["haw"]));
    assert_eq!(document["unranked"], json!([]));
    let readable = run(&sandbox, &["--languages", "en,haw"]);
    assert!(
        readable
            .stdout
            .contains("No published measurements cover: haw\n"),
        "{}",
        readable.stdout
    );
}

#[test]
fn when_no_model_covers_every_language_the_earlier_ones_win() {
    let sandbox = Sandbox::new();
    catalog(
        &sandbox,
        &[
            fake(UNIFIED, &[("de", 4.0)], 30.0, &["de"]),
            fake(NANO, &[("en", 4.0), ("fr", 4.0)], 30.0, &["en", "fr"]),
        ],
    );

    // de first: only de can be kept; en and fr would need another model.
    let document = recommend(&sandbox, "de,en,fr", "fast");
    assert_eq!(document["best"]["id"], UNIFIED);
    assert_eq!(document["best"]["error_percent"], json!({ "de": 4.0 }));
    assert_eq!(document["uncovered"], json!(["en", "fr"]));

    let document = recommend(&sandbox, "en,de,fr", "fast");
    assert_eq!(document["best"]["id"], NANO);
    assert_eq!(document["uncovered"], json!(["de"]));

    // A code nobody supports does not stop the others, however early.
    let document = recommend(&sandbox, " XX,EN,en ", "fast");
    assert_eq!(document["languages"], json!(["xx", "en"]));
    assert_eq!(document["best"]["id"], NANO);
    assert_eq!(document["uncovered"], json!(["xx"]));

    let document = recommend(&sandbox, "xx", "fast");
    assert_eq!(document["best"], Value::Null);
    assert_eq!(document["would_use"], Value::Null);
    assert_eq!(document["uncovered"], json!(["xx"]));
    let readable = run(&sandbox, &["--languages", "xx"]);
    assert_eq!(readable.code, 0);
    assert!(
        readable.stdout.ends_with(
            "No published measurements cover: xx\n\nBest: none\n\nInstalled alternatives: none\n"
        ),
        "{}",
        readable.stdout
    );
}

#[test]
fn installed_alternatives_are_listed_in_rank_order_and_used() {
    let sandbox = Sandbox::new();
    let en: &[&str] = &["en"];
    let models = || {
        [
            fake(UNIFIED, &[("en", 4.0)], 60.0, en),
            fake(V2, &[("en", 4.0)], 30.0, en),
            fake(V3, &[("en", 4.0)], 10.0, en),
            // Outside the 1.5 points, so it ranks last although fastest.
            fake(WHISPER, &[("en", 9.0)], 90.0, en),
            // Installed, but no English: not usable.
            fake(NANO, &[("fr", 4.0)], 90.0, &["fr"]),
        ]
    };
    catalog(&sandbox, &models());
    let [_, v2, v3, whisper, nano] = models();
    for model in [&whisper, &v3, &nano, &v2] {
        install(&sandbox, model);
    }

    let document = recommend(&sandbox, "en", "fast");
    assert_eq!(document["best"]["id"], UNIFIED);
    assert_eq!(document["best"]["installed"], false);
    let alternatives: Vec<&Value> = document["installed_alternatives"]
        .as_array()
        .unwrap()
        .iter()
        .map(|choice| &choice["id"])
        .collect();
    assert_eq!(alternatives, [V2, V3, WHISPER]);
    assert!(document["installed_alternatives"][0]["path"].is_string());
    assert_eq!(document["would_use"], V2);

    let readable = run(&sandbox, &["--languages", "en"]);
    assert!(
        readable
            .stdout
            .ends_with(&format!("Would use: {V2} (installed)\n")),
        "{}",
        readable.stdout
    );

    // Once the best choice is installed it is the one used.
    install(&sandbox, &models()[0]);
    let document = recommend(&sandbox, "en", "fast");
    assert_eq!(document["best"]["installed"], true);
    assert_eq!(document["would_use"], UNIFIED);
}

#[test]
fn without_languages_the_broad_multilingual_fallback_is_recommended() {
    let sandbox = Sandbox::new();
    let broad: &[&str] = &["de", "en", "fr"];
    let models = || {
        [
            fake(NANO, &[("en", 1.0)], 90.0, &["en", "fr"]),
            fake(WHISPER, &[("en", 4.0)], 2.0, broad),
            fake(TURBO, &[("en", 4.0)], 3.0, broad),
        ]
    };
    catalog(&sandbox, &models());
    let [nano, whisper, _] = models();
    install(&sandbox, &nano);
    install(&sandbox, &whisper);

    let output = run(&sandbox, &["--json"]);
    assert_eq!((output.code, output.stderr.as_str()), (0, ""));
    let document: Value = serde_json::from_str(&output.stdout).unwrap();
    assert_eq!(document["languages"], json!([]));
    assert_eq!(document["best"]["id"], TURBO);
    assert_eq!(document["best"]["mean_error_percent"], Value::Null);
    // Only a model at least as broad can stand in for the fallback.
    assert_eq!(document["installed_alternatives"][0]["id"], WHISPER);
    assert_eq!(
        document["installed_alternatives"].as_array().unwrap().len(),
        1
    );
    assert_eq!(document["would_use"], WHISPER);
}

#[test]
fn rejects_an_unknown_preference() {
    let sandbox = Sandbox::new();

    let run = run(&sandbox, &["--preference", "quick", "--json"]);

    assert_eq!((run.code, run.stdout.as_str()), (2, ""));
    let document: Value = serde_json::from_str(&run.stderr).unwrap();
    assert_eq!(document["error"]["code"], "INVALID_INPUT");
    assert!(
        document["error"]["message"]
            .as_str()
            .unwrap()
            .contains("fast, balanced or accurate")
    );
}

#[test]
fn runtime_failures_are_json_on_stderr() {
    let sandbox = Sandbox::new();
    catalog(&sandbox, &cohere_pair());
    fs::remove_dir_all(sandbox.path("hf")).unwrap();
    fs::write(sandbox.path("hf"), "not a directory").unwrap();

    let run = run(&sandbox, &["--languages", "en", "--json"]);

    assert_eq!((run.code, run.stdout.as_str()), (7, ""));
    let document: Value = serde_json::from_str(&run.stderr).unwrap();
    assert_eq!(document["error"]["code"], "CACHE_ERROR");
}
