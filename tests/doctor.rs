//! `nocap doctor`: offline, and most useful when things are broken.
//! The overrides it uses exist only in debug builds.
#![cfg(debug_assertions)]

#[path = "support/stub_hub.rs"]
mod stub_hub;
mod support;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use stub_hub::{NANO, StubHub, WEIGHTS, blob, finished, snapshot_file};
use support::{Run, Sandbox};

const TOOLS: [&str; 4] = ["yt-dlp", "ffmpeg", "ffprobe", "deno"];

/// A sandbox where exactly these tools are installed.
fn sandbox(tools: &[&str]) -> Sandbox {
    let sandbox = Sandbox::new();
    fs::remove_file(sandbox.path("bin/yt-dlp")).unwrap();
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake-tool");
    for tool in tools {
        symlink(&fake, sandbox.path("bin").join(tool)).unwrap();
    }
    sandbox
}

/// With an engine on every platform, and the synthetic model catalog.
fn command(sandbox: &Sandbox) -> Command {
    let mut command = sandbox.command();
    command
        .env("NOCAP_TEST_INFERENCE", sandbox.path("fake/engine"))
        .env(
            "NOCAP_TEST_CATALOG",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/models/catalog.json"
            ),
        );
    command
}

fn run(mut command: Command, args: &[&str]) -> Run {
    finished(command.args(args).output().unwrap())
}

fn doctor(command: Command) -> (Run, Value) {
    let run = run(command, &["doctor", "--json"]);
    let report: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(
        (&report["version"], &report["kind"]),
        (&1.into(), &"doctor".into())
    );
    (run, report)
}

fn check<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"] == name)
        .unwrap_or_else(|| panic!("no {name} check in {report}"))
}

fn error_code(run: &Run) -> String {
    let document: Value = serde_json::from_str(&run.stderr).unwrap();
    document["error"]["code"].as_str().unwrap().to_owned()
}

fn configure(sandbox: &Sandbox, text: &str) {
    fs::create_dir_all(sandbox.path("config/nocap")).unwrap();
    fs::write(sandbox.path("config/nocap/config.toml"), text).unwrap();
}

/// Put the synthetic Nano weights in the Hub cache.
fn install(sandbox: &Sandbox, contents: &str) -> PathBuf {
    let file = snapshot_file(sandbox);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::create_dir_all(blob(sandbox).parent().unwrap()).unwrap();
    fs::write(blob(sandbox), contents).unwrap();
    symlink(blob(sandbox), &file).unwrap();
    file
}

fn model_status(report: &Value) -> &str {
    let models = check(report, "models")["models"].as_array().unwrap();
    let nano = models.iter().find(|m| m["id"] == NANO).unwrap();
    nano["status"].as_str().unwrap()
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_working_installation_passes_without_touching_the_network() {
    let sandbox = sandbox(&TOOLS);
    let hub = StubHub::new();
    let mut command = command(&sandbox);
    command.env("NOCAP_TEST_HUB", hub.url());

    let (run, report) = doctor(command);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert_eq!(report["ok"], true);
    assert_eq!(report["network_checked"], false);
    assert!(hub.requests().is_empty());
    let tools = fs::read_to_string(sandbox.path("fake/tools")).unwrap();
    assert_eq!(
        tools,
        "yt-dlp --ignore-config --version\nffmpeg -version\nffprobe -version\ndeno --version\n"
    );
    assert_eq!(check(&report, "yt-dlp")["version"], "2026.12.12");
    assert_eq!(check(&report, "ffmpeg")["version"], "8.0");
    assert_eq!(check(&report, "deno")["version"], "2.6.1");
    assert_eq!(check(&report, "inference")["supported"], true);
    let settings = &check(&report, "config")["settings"];
    assert_eq!(settings["auto_download"], true);
    assert_eq!(settings["preference"], "fast");
    assert_eq!(settings["max_duration_minutes"], 120);
    assert_eq!(settings["jobs"], 1);
    assert_eq!(settings["auth"], "none");
    assert_eq!(check(&report, "transcript_cache")["transcripts"], 0);
    assert_eq!(check(&report, "models")["status"], "info");
    assert_eq!(model_status(&report), "not_installed");
    // Looking creates nothing.
    assert!(!sandbox.path("hf/hub").exists());
    assert!(!sandbox.path("cache/nocap").exists());
}

#[test]
fn the_human_report_has_a_line_for_each_check() {
    let sandbox = sandbox(&TOOLS);

    let run = run(command(&sandbox), &["doctor"]);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    for name in [
        "config",
        "yt-dlp",
        "ffmpeg",
        "ffprobe",
        "deno",
        "inference",
        "hub_cache",
        "models",
        "transcript_cache",
    ] {
        assert!(
            run.stdout.contains(&format!("  {name}: ")),
            "{}",
            run.stdout
        );
    }
    assert!(run.stdout.contains("--network"), "{}", run.stdout);
}

#[test]
fn missing_tools_are_reported_together() {
    let sandbox = sandbox(&[]);

    let (run, report) = doctor(command(&sandbox));

    assert_eq!(
        (run.code, error_code(&run).as_str()),
        (5, "MISSING_DEPENDENCY")
    );
    assert_eq!(report["ok"], false);
    for name in ["yt-dlp", "ffmpeg", "ffprobe"] {
        assert_eq!(check(&report, name)["status"], "fail", "{name}");
        assert_eq!(check(&report, name)["code"], "MISSING_DEPENDENCY");
        assert!(check(&report, name)["hint"].is_string());
    }
    assert_eq!(check(&report, "deno")["status"], "warn");
}

#[test]
fn a_missing_deno_or_broken_tool_is_told_apart() {
    let sandbox = sandbox(&["yt-dlp", "ffprobe"]);
    symlink("/usr/bin/false", sandbox.path("bin/ffmpeg")).unwrap();

    let (run, report) = doctor(command(&sandbox));

    assert_eq!(run.code, 5);
    let ffmpeg = check(&report, "ffmpeg")["summary"].as_str().unwrap();
    assert!(ffmpeg.contains("does not run"), "{ffmpeg}");
    assert_eq!(check(&report, "deno")["status"], "warn");
}

#[test]
fn a_platform_without_inference_needs_neither_ffmpeg_nor_models() {
    let sandbox = sandbox(&["yt-dlp", "deno"]);
    let mut command = command(&sandbox);
    command.env("NOCAP_TEST_NO_ENGINE", "1");

    let (run, report) = doctor(command);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    for name in ["ffmpeg", "ffprobe", "inference"] {
        assert_eq!(check(&report, name)["status"], "info", "{name}");
    }
    assert_eq!(check(&report, "inference")["supported"], false);
}

#[test]
fn an_invalid_configuration_does_not_stop_the_other_checks() {
    let sandbox = sandbox(&TOOLS);
    configure(&sandbox, "preference = \"quick\"\n");

    let (run, report) = doctor(command(&sandbox));

    assert_eq!((run.code, error_code(&run).as_str()), (2, "INVALID_CONFIG"));
    assert_eq!(check(&report, "config")["status"], "fail");
    assert_eq!(check(&report, "yt-dlp")["status"], "ok");
    assert_eq!(check(&report, "models")["status"], "info");
}

#[test]
fn credentials_and_home_paths_stay_out_of_the_report() {
    let sandbox = sandbox(&TOOLS);
    let home = sandbox.path("home");
    fs::write(home.join("secret-cookies.txt"), "session=hunter2").unwrap();
    configure(&sandbox, "[auth]\ncookies = \"~/secret-cookies.txt\"\n");
    let mut with_hub = command(&sandbox);
    with_hub.env("HF_HOME", home.join("hf"));

    let (run_json, report) = doctor(with_hub);
    let mut with_hub = command(&sandbox);
    with_hub.env("HF_HOME", home.join("hf"));
    let text = run(with_hub, &["doctor"]);

    assert_eq!(run_json.code, 0);
    assert_eq!(check(&report, "config")["settings"]["auth"], "cookie file");
    assert_eq!(check(&report, "hub_cache")["path"], "~/hf/hub");
    for output in [&run_json.stdout, &text.stdout] {
        for private in ["secret-cookies", "hunter2", home.to_str().unwrap()] {
            assert!(!output.contains(private), "{private} in {output}");
        }
    }
}

#[test]
fn a_browser_profile_is_not_named() {
    let sandbox = sandbox(&TOOLS);
    configure(
        &sandbox,
        "[auth]\ncookies_from_browser = \"firefox:/private/profile\"\n",
    );

    let (run, _) = doctor(command(&sandbox));

    assert_eq!(run.code, 0);
    assert!(!run.stdout.contains("profile"), "{}", run.stdout);
}

#[test]
fn an_unreadable_cookie_file_fails() {
    let sandbox = sandbox(&TOOLS);
    configure(&sandbox, "[auth]\ncookies = \"missing.txt\"\n");

    let (run, report) = doctor(command(&sandbox));

    assert_eq!((run.code, error_code(&run).as_str()), (2, "INVALID_INPUT"));
    assert_eq!(check(&report, "config")["status"], "fail");
    assert!(!run.stdout.contains("missing.txt"), "{}", run.stdout);
}

#[test]
fn weights_are_not_hashed_and_say_so() {
    let sandbox = sandbox(&TOOLS);
    install(&sandbox, WEIGHTS);

    let (first, report) = doctor(command(&sandbox));

    assert_eq!(first.code, 0);
    assert_eq!(model_status(&report), "verification_pending");
    assert!(!sandbox.path("cache/nocap/verified").exists());

    // Something that hashes them settles it.
    assert_eq!(run(command(&sandbox), &["models", "list"]).code, 0);
    let (_, report) = doctor(command(&sandbox));

    assert_eq!(model_status(&report), "installed");
}

#[test]
fn weights_found_to_be_wrong_are_damaged() {
    let sandbox = sandbox(&TOOLS);
    // The right size, the wrong bytes.
    install(&sandbox, &"x".repeat(WEIGHTS.len()));
    assert_eq!(run(command(&sandbox), &["models", "list"]).code, 0);

    let (run, report) = doctor(command(&sandbox));

    assert_eq!(run.code, 0);
    assert_eq!(model_status(&report), "damaged");
    assert_eq!(check(&report, "models")["status"], "warn");
}

#[test]
fn disabled_downloads_without_weights_are_a_warning() {
    let sandbox = sandbox(&TOOLS);
    configure(&sandbox, "[models]\nauto_download = false\n");

    let (run, report) = doctor(command(&sandbox));

    assert_eq!(run.code, 0);
    assert_eq!(check(&report, "models")["status"], "warn");
}

#[test]
fn an_unreadable_hub_cache_is_a_cache_error() {
    let sandbox = sandbox(&TOOLS);
    let hub = sandbox.path("hf/hub");
    fs::create_dir_all(&hub).unwrap();
    set_mode(&hub, 0o000);
    // Permissions do not stop root.
    if fs::read_dir(&hub).is_ok() {
        return;
    }

    let (run, report) = doctor(command(&sandbox));
    set_mode(&hub, 0o700);

    assert_eq!((run.code, error_code(&run).as_str()), (7, "CACHE_ERROR"));
    assert_eq!(check(&report, "hub_cache")["status"], "fail");
    assert_eq!(check(&report, "transcript_cache")["status"], "ok");
}

#[test]
fn an_unusable_transcript_cache_is_only_a_warning() {
    let sandbox = sandbox(&TOOLS);
    fs::create_dir_all(sandbox.path("cache/nocap")).unwrap();
    fs::write(sandbox.path("cache/nocap/transcripts"), "a file").unwrap();

    let (run, report) = doctor(command(&sandbox));

    assert_eq!(run.code, 0);
    assert_eq!(check(&report, "transcript_cache")["status"], "warn");
}

#[test]
fn network_checks_run_only_when_asked() {
    let sandbox = sandbox(&TOOLS);
    let hub = StubHub::new();
    let mut online = command(&sandbox);
    online
        .env("NOCAP_TEST_HUB", hub.url())
        .env("NOCAP_TEST_YOUTUBE", hub.url());

    let run_online = run(online, &["doctor", "--network", "--json"]);

    let report: Value = serde_json::from_str(&run_online.stdout).unwrap();
    assert_eq!(run_online.code, 0, "{}", run_online.stdout);
    assert_eq!(check(&report, "youtube")["status"], "ok");
    assert_eq!(check(&report, "hugging_face")["status"], "ok");
    assert_eq!(hub.requests().len(), 2);

    // Nothing listens on these.
    let run_offline = run(command(&sandbox), &["doctor", "--network", "--json"]);

    assert_eq!(run_offline.code, 4);
    assert_eq!(error_code(&run_offline), "NETWORK_ERROR");
}
