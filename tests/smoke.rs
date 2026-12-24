//! Real inference on Apple Silicon, only on request and only with weights that
//! are already installed: `cargo test --test smoke -- --ignored --nocapture`.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::env;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

#[test]
#[ignore = "runs real inference"]
fn transcribes_a_short_recording() {
    let dir = tempfile::tempdir().unwrap();
    // The real Hub cache, but none of the user's other nocap state.
    let var = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
    let hub = var("HF_HUB_CACHE").map(PathBuf::from).unwrap_or_else(|| {
        var("HF_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                var("XDG_CACHE_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(var("HOME").unwrap()).join(".cache"))
                    .join("huggingface")
            })
            .join("hub")
    });
    let nocap = |args: &[&str]| -> Output {
        Command::new(env!("CARGO_BIN_EXE_nocap"))
            .args(args)
            .current_dir(dir.path())
            .env("HF_HUB_CACHE", &hub)
            .env("XDG_CACHE_HOME", dir.path())
            .env_remove("NOCAP_TEST_CATALOG")
            .env_remove("NOCAP_TEST_INFERENCE")
            .output()
            .unwrap()
    };

    let list = nocap(&["models", "list", "--json"]);
    let list: Value = serde_json::from_slice(&list.stdout).unwrap();
    let Some(model) = list["models"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|model| model["installed"] == true)
        .min_by_key(|model| model["size_bytes"].as_u64())
    else {
        eprintln!("SKIPPED: no model weights are installed; see `nocap models pull`");
        return;
    };
    let model = model["id"].as_str().unwrap();
    let say = Command::new("say")
        .args([
            "-o",
            "speech.aiff",
            "The quick brown fox jumps over the lazy dog.",
        ])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(say.success());

    let run = nocap(&["--json", "--model", model, "speech.aiff"]);

    let stderr = String::from_utf8_lossy(&run.stderr);
    // Engine logging must not reach stderr.
    assert_eq!((run.status.code(), stderr.as_ref()), (Some(0), ""));
    let transcript: Value = serde_json::from_slice(&run.stdout).unwrap();
    let text: Vec<&str> = transcript["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|segment| segment["text"].as_str().unwrap())
        .collect();
    eprintln!("{model}: {}", text.join(" "));
    assert!(text.join(" ").to_lowercase().contains("fox"));
}
