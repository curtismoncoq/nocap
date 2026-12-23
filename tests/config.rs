//! Optional TOML configuration, seen through the commands it changes.

mod support;

use std::fs;

use serde_json::{Value, json};
use support::{Run, Sandbox};

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

fn configure(sandbox: &Sandbox, toml: &str) {
    fs::create_dir_all(sandbox.path("config/nocap")).unwrap();
    fs::write(sandbox.path("config/nocap/config.toml"), toml).unwrap();
}

fn talk(toml: &str) -> Sandbox {
    let sandbox = Sandbox::with_fixture("talk");
    configure(&sandbox, toml);
    sandbox
}

fn parsed(run: &Run) -> Value {
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    serde_json::from_str(&run.stdout).unwrap()
}

fn recommendation(sandbox: &Sandbox, args: &[&str]) -> Value {
    let args = [&["models", "recommend", "--json"], args].concat();
    parsed(&sandbox.run(&args))
}

fn assert_invalid(run: &Run, what: &str) {
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (2, ""),
        "{what}: {}",
        run.stderr
    );
    assert!(
        run.stderr.starts_with("error[INVALID_CONFIG]: "),
        "{what}: {}",
        run.stderr
    );
}

#[test]
fn works_without_any_configuration() {
    let sandbox = Sandbox::with_fixture("talk");

    let run = sandbox.run(&["--quiet", URL]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert!(run.stdout.starts_with("# "), "{}", run.stdout);
    let document = recommendation(&sandbox, &[]);
    assert_eq!(document["languages"], json!([]));
    assert_eq!(document["preference"], "fast");
    assert!(!sandbox.path("config/nocap").exists());
}

#[test]
fn falls_back_to_the_home_configuration_directory() {
    let sandbox = Sandbox::new();
    fs::create_dir_all(sandbox.path("home/.config/nocap")).unwrap();
    fs::write(
        sandbox.path("home/.config/nocap/config.toml"),
        "preference = 'accurate'\n",
    )
    .unwrap();

    let output = sandbox
        .command()
        .env_remove("XDG_CONFIG_HOME")
        .args(["models", "recommend", "--json"])
        .output()
        .unwrap();

    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(document["preference"], "accurate");
}

#[test]
fn recommendations_take_languages_and_preference_unless_flags_say_otherwise() {
    let sandbox = Sandbox::new();
    configure(
        &sandbox,
        "languages = ['en-US', 'fr_CA', 'EN']\npreference = 'accurate'\n",
    );

    let document = recommendation(&sandbox, &[]);
    assert_eq!(document["languages"], json!(["en", "fr"]));
    assert_eq!(document["preference"], "accurate");

    let document = recommendation(
        &sandbox,
        &["--languages", "pt-BR,zh-Hant", "--preference", "balanced"],
    );
    assert_eq!(document["languages"], json!(["pt", "zh"]));
    assert_eq!(document["preference"], "balanced");
}

#[test]
fn output_settings_apply_and_flags_override_them() {
    let sandbox = talk("[output]\nformat = 'json'\ntimestamps = true\n");

    assert_eq!(parsed(&sandbox.run(&[URL]))["kind"], "transcript");
    assert_eq!(parsed(&sandbox.run(&["--info", URL]))["kind"], "info");

    let markdown = sandbox.run(&["--quiet", "--no-json", URL]);
    assert_eq!(markdown.code, 0, "{}", markdown.stderr);
    assert!(markdown.stdout.starts_with("# "), "{}", markdown.stdout);
    assert!(markdown.stdout.contains("\n[0:"), "{}", markdown.stdout);

    let plain = sandbox.run(&["--quiet", "--no-json", "--no-timestamps", URL]);
    assert!(!plain.stdout.contains("\n[0:"), "{}", plain.stdout);

    // Failures follow the configured format too.
    let failed = sandbox.run(&["https://example.com/"]);
    assert_eq!(failed.code, 2);
    let error: Value = serde_json::from_str(&failed.stderr).unwrap();
    assert_eq!(error["error"]["code"], "INVALID_INPUT");

    let sandbox = talk("");
    assert_eq!(parsed(&sandbox.run(&["--json", URL]))["kind"], "transcript");
}

#[test]
fn configured_credentials_apply_and_any_cookie_flag_overrides_them() {
    let sandbox = talk("[auth]\ncookies = 'jar.txt'\n");
    // Relative to the configuration file, not to the working directory.
    fs::write(sandbox.path("config/nocap/jar.txt"), "# configured\n").unwrap();
    fs::write(sandbox.path("work/flag.txt"), "# flag\n").unwrap();
    let cookies = |n: usize| {
        let copy = fs::read_to_string(sandbox.path(&format!("fake/calls/{n}/cookies")));
        // The substitute yt-dlp rewrites its copy, as yt-dlp would.
        copy.unwrap_or_default().replace("# rewritten\n", "")
    };
    let last = || sandbox.calls().len();

    assert_eq!(sandbox.run(&["--quiet", URL]).code, 0);
    assert_eq!(cookies(1), "# configured\n");

    assert_eq!(
        sandbox.run(&["--quiet", "--cookies", "flag.txt", URL]).code,
        0
    );
    assert_eq!(cookies(last()), "# flag\n");

    let run = sandbox.run(&["--quiet", "--cookies-from-browser", "firefox", URL]);
    assert_eq!(run.code, 0);
    assert_eq!(cookies(last()), "");
    assert!(!sandbox.calls()[last() - 1].contains(&"--cookies".to_owned()));

    assert_eq!(sandbox.run(&["--quiet", "--no-cookies", URL]).code, 0);
    assert_eq!(cookies(last()), "");
}

#[test]
fn a_configured_browser_is_used() {
    let sandbox = talk("auth = { cookies_from_browser = 'firefox:work' }\n");

    assert_eq!(sandbox.run(&["--quiet", "--info", URL]).code, 0);

    let call = &sandbox.calls()[0];
    let flag = call.iter().position(|a| a == "--cookies-from-browser");
    assert_eq!(call[flag.unwrap() + 1], "firefox:work");
}

#[test]
fn a_tilde_in_the_cookie_path_is_the_home_directory() {
    let sandbox = talk("[auth]\ncookies = '~/jar.txt'\n");
    fs::write(sandbox.path("home/jar.txt"), "# home\n").unwrap();

    let run = sandbox.run(&["--quiet", URL]);

    assert_eq!(run.code, 0, "{}", run.stderr);
}

#[test]
fn an_unreadable_configured_cookie_file_is_reported_without_its_path() {
    let sandbox = talk("[auth]\ncookies = '/nowhere/SECRET.txt'\n");

    let run = sandbox.run(&["--quiet", URL]);

    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("auth.cookies"), "{}", run.stderr);
    assert!(!run.stderr.contains("SECRET"), "{}", run.stderr);
}

#[test]
fn accepts_every_setting() {
    let sandbox = talk(
        "languages = []
preference = 'fast'

[models]
auto_download = false
fallback = 'whisper-turbo'
routes = { fr = 'cohere-2', en-GB = 'parakeet-tdt-0.6b-v3' }

[transcription]
max_duration_minutes = 30
jobs = 2

[output]
format = 'markdown'
timestamps = false

[cache]
local_files = true
",
    );

    let run = sandbox.run(&["--quiet", URL]);

    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
}

#[test]
fn invalid_settings_are_reported_by_line_without_their_values() {
    let cases = [
        ("languages = 'en'", "languages"),
        ("languages = ['english']", "languages"),
        ("languages = ['SECRET']", "languages"),
        ("languages = ['fr-t-en']", "languages"),
        ("languages = [1]", "languages"),
        ("preference = 'SECRET'", "preference"),
        ("SECRET = 1", "unknown setting"),
        ("models = 'SECRET'", "models"),
        ("[models]\nauto_download = 'SECRET'", "models.auto_download"),
        ("[models]\nfallback = 'SECRET'", "models.fallback"),
        ("[models]\nSECRET = 1", "unknown setting in [models]"),
        ("[models.routes]\nSECRET = 'cohere-2'", "models.routes"),
        ("[models.routes]\nfr = 'SECRET'", "models.routes"),
        (
            "[models.routes]\nen = 'cohere-2'\nen-US = 'cohere-2'",
            "models.routes",
        ),
        ("[transcription]\njobs = 0", "transcription.jobs"),
        (
            "[transcription]\nmax_duration_minutes = -1",
            "max_duration_minutes",
        ),
        ("[output]\nformat = 'SECRET'", "output.format"),
        ("[output]\ntimestamps = 'SECRET'", "output.timestamps"),
        ("[cache]\nlocal_files = 'SECRET'", "cache.local_files"),
        ("[auth]\ncookies = 7777777", "auth.cookies"),
        (
            "[auth]\ncookies_from_browser = ''",
            "auth.cookies_from_browser",
        ),
        (
            "[auth]\ncookies = 'SECRET'\ncookies_from_browser = 'SECRET'",
            "auth",
        ),
        ("[auth]\nSECRET = 'x'", "unknown setting in [auth]"),
        // Syntax errors: the TOML library would quote the offending line.
        ("[auth]\ncookies = /home/SECRET/jar", "invalid TOML"),
        ("[auth]\ncookies = 'SECRET\n", "invalid TOML"),
        ("[auth]\nSECRET = 1\nSECRET = 2", "invalid TOML"),
    ];
    for (toml, naming) in cases {
        let sandbox = talk(toml);

        let run = sandbox.run(&[URL]);

        assert_invalid(&run, toml);
        assert!(run.stderr.contains(naming), "{toml}: {}", run.stderr);
        assert!(run.stderr.contains("line "), "{toml}: {}", run.stderr);
        for secret in ["SECRET", "7777777", "english"] {
            assert!(!run.stderr.contains(secret), "{toml}: {}", run.stderr);
        }
        assert!(sandbox.calls().is_empty(), "{toml}");
    }
}

#[test]
fn an_invalid_file_stops_only_the_commands_that_read_it() {
    let sandbox = Sandbox::new();
    configure(&sandbox, "nonsense");

    assert_invalid(&sandbox.run(&["models", "recommend"]), "recommend");
    let run = sandbox.run(&["--json", URL]);
    let error: Value = serde_json::from_str(&run.stderr).unwrap();
    assert_eq!(error["error"]["code"], "INVALID_CONFIG");

    for args in [&["models", "list"][..], &["--help"], &["--version"]] {
        assert_eq!(sandbox.run(args).code, 0, "{args:?}");
    }
}
