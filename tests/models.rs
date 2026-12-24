//! `nocap models list` against synthetic weights in a synthetic Hub cache.
//! The catalog override exists only in debug builds.
#![cfg(debug_assertions)]

mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};
use support::{Run, Sandbox};

const NANO: &str = "cohere-transcribe-2.0-nano";
const WEIGHTS: &str = "tiny nano weights";
const SHA256: &str = "9f94a76cbf4cefc77f8d04b6c86b2b5b83fa9ef111ba541d5ca4ebcf39a43a22";
const PINNED: &str = "1111111111111111111111111111111111111111";
const OTHER: &str = "2222222222222222222222222222222222222222";

fn command(sandbox: &Sandbox) -> Command {
    let mut command = sandbox.command();
    command.env(
        "NOCAP_TEST_CATALOG",
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/models/catalog.json"
        ),
    );
    command
}

fn run(mut command: Command, args: &[&str]) -> Run {
    let output = command.args(args).output().unwrap();
    Run {
        code: output.status.code().unwrap(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

/// The listed models of a successful `models list --json`.
fn listed(command: Command) -> Vec<Value> {
    let run = run(command, &["models", "list", "--json"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(document["version"], 1);
    assert_eq!(document["kind"], "models");
    document["models"].as_array().unwrap().clone()
}

/// The path reported for the installed Nano weights, if any.
fn installed(command: Command) -> Option<PathBuf> {
    let nano = listed(command)
        .into_iter()
        .find(|m| m["id"] == NANO)
        .unwrap();
    assert_eq!(nano["installed"], !nano["path"].is_null());
    nano["path"].as_str().map(PathBuf::from)
}

/// Lay out a snapshot file the way the Hub does: a relative link to a blob.
fn install(
    sandbox: &Sandbox,
    hub: &str,
    revision: &str,
    name: &str,
    blob: &str,
    weights: &str,
) -> PathBuf {
    let repo = sandbox
        .path(hub)
        .join(format!("models--handy-computer--{NANO}-gguf"));
    let snapshot = repo.join("snapshots").join(revision);
    fs::create_dir_all(&snapshot).unwrap();
    fs::create_dir_all(repo.join("blobs")).unwrap();
    fs::write(repo.join("blobs").join(blob), weights).unwrap();
    let path = snapshot.join(name);
    symlink(PathBuf::from("../../blobs").join(blob), &path).unwrap();
    path
}

fn weights_file() -> String {
    format!("{NANO}-Q8_0.gguf")
}

#[test]
fn lists_offered_speech_models_with_their_details() {
    let sandbox = Sandbox::new();

    let models = listed(command(&sandbox));

    let ids: Vec<&str> = models.iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [NANO, "whisper-large-v3-turbo"]);
    assert_eq!(
        models[0],
        json!({
            "id": NANO,
            "name": "Cohere Transcribe 2 Nano",
            "aliases": ["cohere-2-nano"],
            "repository": "handy-computer/cohere-transcribe-2.0-nano-gguf",
            "revision": PINNED,
            "size_bytes": 17,
            "license": "apache-2.0",
            "license_name": null,
            "capabilities": {
                "streaming": false,
                "translate": false,
                "language_detection": true,
                "diarize": false,
                "timestamps": ["word"],
            },
            "languages": ["en", "fr"],
            "installed": false,
            "path": null,
        })
    );

    let readable = run(command(&sandbox), &["models", "list"]);
    assert_eq!((readable.code, readable.stderr.as_str()), (0, ""));
    assert!(
        readable.stdout.starts_with(
            "\
cohere-transcribe-2.0-nano (not installed)
  Name: Cohere Transcribe 2 Nano
  Aliases: cohere-2-nano
  Size: 17 B
  License: apache-2.0
  Capabilities: language detection, word timestamps
  Languages: en, fr

whisper-large-v3-turbo (not installed)
"
        ),
        "{}",
        readable.stdout
    );
    assert!(sandbox.calls().is_empty());
}

#[test]
fn finds_verified_weights_in_any_revision_under_any_name() {
    for (revision, name) in [(PINNED, weights_file()), (OTHER, "renamed.gguf".into())] {
        let sandbox = Sandbox::new();
        let path = install(&sandbox, "hf/hub", revision, &name, SHA256, WEIGHTS);

        assert_eq!(installed(command(&sandbox)), Some(path.clone()));
        let readable = run(command(&sandbox), &["models", "list"]);
        assert!(
            readable
                .stdout
                .contains(&format!("  Path: {}\n", path.display())),
            "{}",
            readable.stdout
        );
    }
}

#[test]
fn a_misleading_filename_never_counts_but_identical_content_elsewhere_does() {
    let sandbox = Sandbox::new();
    // Right name and size, wrong bytes, in the pinned revision.
    install(
        &sandbox,
        "hf/hub",
        PINNED,
        &weights_file(),
        SHA256,
        "tiny nano weightz",
    );
    // Truncated.
    install(
        &sandbox,
        "hf/hub",
        OTHER,
        &weights_file(),
        "partial",
        "tiny",
    );
    assert_eq!(installed(command(&sandbox)), None);

    let good = install(
        &sandbox,
        "hf/hub",
        &"3".repeat(40),
        &weights_file(),
        "good",
        WEIGHTS,
    );
    assert_eq!(installed(command(&sandbox)), Some(good));
}

#[test]
fn looks_only_in_the_models_hub_snapshots() {
    let sandbox = Sandbox::new();
    let name = weights_file();
    let repo = sandbox.path(&format!("hf/hub/models--handy-computer--{NANO}-gguf"));
    for dir in [
        repo.join("blobs"),
        sandbox.path("hf/hub/models--someone--else/snapshots/main"),
        sandbox.path("data/com.pais.handy/models"),
        sandbox.path("work"),
    ] {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(&name), WEIGHTS).unwrap();
    }
    // A download that has not been published yet.
    fs::write(
        repo.join("blobs").join(format!("{SHA256}.incomplete")),
        WEIGHTS,
    )
    .unwrap();

    assert_eq!(installed(command(&sandbox)), None);
}

/// Newer Hub clients make the repository's blob a link into a store shared by
/// the whole cache.
#[test]
fn follows_links_into_the_shared_blob_store() {
    let sandbox = Sandbox::new();
    let path = install(&sandbox, "hf/hub", PINNED, &weights_file(), SHA256, WEIGHTS);
    let store = sandbox.path("hf/hub/blobs/0b");
    fs::create_dir_all(&store).unwrap();
    let blob = sandbox.path(&format!(
        "hf/hub/models--handy-computer--{NANO}-gguf/blobs/{SHA256}"
    ));
    fs::rename(&blob, store.join("0b41922a")).unwrap();
    symlink("../../blobs/0b/0b41922a", &blob).unwrap();

    assert_eq!(installed(command(&sandbox)), Some(path));
}

#[test]
fn rejects_links_that_leave_the_cache() {
    let sandbox = Sandbox::new();
    let outside = sandbox.path("work/outside.gguf");
    fs::write(&outside, WEIGHTS).unwrap();
    let repo = sandbox.path(&format!("hf/hub/models--handy-computer--{NANO}-gguf"));
    let blob = repo.join("blobs").join(SHA256);

    // The snapshot file itself, the blob it names, and the whole snapshot.
    let path = install(&sandbox, "hf/hub", PINNED, &weights_file(), SHA256, WEIGHTS);
    fs::remove_file(&path).unwrap();
    symlink(&outside, &path).unwrap();
    assert_eq!(installed(command(&sandbox)), None);

    fs::remove_file(&path).unwrap();
    fs::remove_file(&blob).unwrap();
    symlink("../../../../work/outside.gguf", &blob).unwrap();
    symlink(PathBuf::from("../../blobs").join(SHA256), &path).unwrap();
    assert_eq!(installed(command(&sandbox)), None);

    fs::remove_dir_all(repo.join("snapshots").join(PINNED)).unwrap();
    fs::rename(&outside, sandbox.path("work").join(weights_file())).unwrap();
    symlink(sandbox.path("work"), repo.join("snapshots").join(PINNED)).unwrap();
    assert_eq!(installed(command(&sandbox)), None);
}

#[test]
fn a_cache_that_is_itself_a_link_still_works() {
    let sandbox = Sandbox::new();
    install(
        &sandbox,
        "elsewhere",
        PINNED,
        &weights_file(),
        SHA256,
        WEIGHTS,
    );
    symlink(sandbox.path("elsewhere"), sandbox.path("hf/hub")).unwrap();

    assert!(installed(command(&sandbox)).is_some());
}

#[test]
fn hub_cache_location_follows_the_environment_in_priority_order() {
    let sandbox = Sandbox::new();
    let install = |hub| install(&sandbox, hub, PINNED, &weights_file(), SHA256, WEIGHTS);
    let explicit = install("explicit");
    let hf_home = install("hf/hub");
    let xdg = install("cache/huggingface/hub");
    let home = install("home/.cache/huggingface/hub");

    let mut all = command(&sandbox);
    all.env("HF_HUB_CACHE", sandbox.path("explicit"));
    assert_eq!(installed(all), Some(explicit));

    assert_eq!(installed(command(&sandbox)), Some(hf_home));

    let mut without_hf = command(&sandbox);
    without_hf.env_remove("HF_HOME");
    assert_eq!(installed(without_hf), Some(xdg));

    let mut only_home = command(&sandbox);
    only_home.env_remove("HF_HOME").env_remove("XDG_CACHE_HOME");
    assert_eq!(installed(only_home), Some(home));

    // The first location that is set is the only one searched.
    let mut empty = command(&sandbox);
    empty.env("HF_HUB_CACHE", sandbox.path("nothing-here"));
    assert_eq!(installed(empty), None);
}

#[test]
fn a_changed_file_is_verified_again() {
    let sandbox = Sandbox::new();
    let path = install(&sandbox, "hf/hub", PINNED, &weights_file(), SHA256, WEIGHTS);
    assert_eq!(installed(command(&sandbox)), Some(path.clone()));

    // Same size and modification time, different bytes.
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&path, "tiny nano weightz").unwrap();
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(modified).unwrap();

    assert_eq!(installed(command(&sandbox)), None);
}

#[test]
fn remembers_verification_by_file_identity() {
    let sandbox = Sandbox::new();
    let path = install(&sandbox, "hf/hub", PINNED, &weights_file(), SHA256, WEIGHTS);
    assert_eq!(installed(command(&sandbox)), Some(path.clone()));

    let records: Vec<PathBuf> = fs::read_dir(sandbox.path("cache/nocap/verified"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(records.len(), 1);

    // An unchanged file is not hashed again: the record is believed.
    let record = fs::read_to_string(&records[0]).unwrap();
    fs::write(&records[0], record.replace(SHA256, &"0".repeat(64))).unwrap();
    assert_eq!(installed(command(&sandbox)), None);

    // A replacement under the same name is a different file.
    fs::remove_file(sandbox.path(&format!(
        "hf/hub/models--handy-computer--{NANO}-gguf/blobs/{SHA256}"
    )))
    .unwrap();
    fs::remove_file(&path).unwrap();
    let replaced = install(&sandbox, "hf/hub", PINNED, &weights_file(), SHA256, WEIGHTS);
    assert_eq!(installed(command(&sandbox)), Some(replaced));
}

#[test]
fn an_unwritable_verification_cache_only_costs_time() {
    let sandbox = Sandbox::new();
    let path = install(&sandbox, "hf/hub", PINNED, &weights_file(), SHA256, WEIGHTS);
    fs::write(sandbox.path("cache/nocap"), "not a directory").unwrap();

    assert_eq!(installed(command(&sandbox)), Some(path));
}

#[test]
fn an_unreadable_hub_cache_is_an_error_rather_than_not_installed() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.path("explicit"), "not a directory").unwrap();
    let mut command = command(&sandbox);
    command.env("HF_HUB_CACHE", sandbox.path("explicit"));

    let run = run(command, &["models", "list"]);

    assert_eq!((run.code, run.stdout.as_str()), (7, ""));
    assert!(
        run.stderr.starts_with("error[CACHE_ERROR]: "),
        "{}",
        run.stderr
    );
}

#[test]
fn the_built_in_catalog_offers_the_supported_models() {
    let sandbox = Sandbox::new();

    let models = listed(sandbox.command());

    let summary: Vec<(&str, &str, u64, &str)> = models
        .iter()
        .map(|m| {
            (
                m["id"].as_str().unwrap(),
                m["aliases"][0].as_str().unwrap(),
                m["size_bytes"].as_u64().unwrap(),
                m["license"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "cohere-transcribe-2.0",
                "cohere-2",
                2352361856,
                "apache-2.0"
            ),
            (NANO, "cohere-2-nano", 527797280, "apache-2.0"),
            (
                "parakeet-unified-en-0.6b",
                "parakeet-unified",
                731357568,
                "other"
            ),
            (
                "parakeet-tdt-0.6b-v3",
                "parakeet-v3",
                739508576,
                "cc-by-4.0"
            ),
            (
                "parakeet-tdt-0.6b-v2",
                "parakeet-v2",
                729574912,
                "cc-by-4.0"
            ),
            ("whisper-large-v3-turbo", "whisper-turbo", 886381728, "mit"),
            ("whisper-large-v3", "whisper-v3", 1668741440, "apache-2.0"),
        ]
    );
    assert_eq!(models[2]["license_name"], "NVIDIA Open Model License");
}

#[test]
fn models_commands_have_help_and_require_a_subcommand() {
    let sandbox = Sandbox::new();

    for args in [
        &["models", "--help"] as &[&str],
        &["models", "list", "--help"],
    ] {
        let run = sandbox.run(args);
        assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
        assert!(run.stdout.contains("Usage: nocap models"), "{}", run.stdout);
    }

    for args in [&["models"] as &[&str], &["models", "nope"]] {
        let run = sandbox.run(args);
        assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{args:?}");
        assert!(
            run.stderr.starts_with("error[INVALID_INPUT]: "),
            "{}",
            run.stderr
        );
    }
}

#[test]
fn models_list_json_failures_are_json_on_stderr() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.path("explicit"), "not a directory").unwrap();
    let mut unreadable = command(&sandbox);
    unreadable.env("HF_HUB_CACHE", sandbox.path("explicit"));

    for (command, args, code, error_code) in [
        (unreadable, &[] as &[&str], 7, "CACHE_ERROR"),
        (command(&sandbox), &["--bogus"], 2, "INVALID_INPUT"),
    ] {
        let args = [&["models", "list", "--json"], args].concat();
        let run = run(command, &args);
        assert_eq!((run.code, run.stdout.as_str()), (code, ""), "{args:?}");
        let document: Value = serde_json::from_str(&run.stderr).unwrap();
        assert_eq!(document["error"]["code"], error_code, "{}", run.stderr);
    }
}
