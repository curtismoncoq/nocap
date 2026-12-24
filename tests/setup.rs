//! `nocap setup`, driven through a pseudo-terminal. The overrides it needs
//! exist only in debug builds.
#![cfg(debug_assertions)]

#[path = "support/pty.rs"]
mod pty;
#[path = "support/stub_hub.rs"]
mod stub_hub;
mod support;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Stdio;

use pty::Terminal;
use stub_hub::*;
use support::{Run, Sandbox};

const LANGUAGES: &str = "Languages";
const PREFERENCE: &str = "Preference (";
const SAVE: &str = "[Y/n] ";
const DOWNLOAD: &str = "[y/N] ";

const EXISTING: &str = "# My settings
preference = 'accurate' # careful

# Who I listen to
languages = ['de']

[auth]
cookies_from_browser = 'firefox'   # work

[output]
timestamps   =   true
";

fn start(hub: &StubHub, sandbox: &Sandbox) -> Terminal {
    let mut command = hub.command(sandbox);
    command.arg("setup");
    Terminal::spawn(command)
}

fn config(sandbox: &Sandbox) -> std::path::PathBuf {
    sandbox.path("config/nocap/config.toml")
}

fn existing(sandbox: &Sandbox, toml: &str) {
    fs::create_dir_all(sandbox.path("config/nocap")).unwrap();
    fs::write(config(sandbox), toml).unwrap();
}

/// Answer both preference questions and stop at the request to save.
fn choose(terminal: &mut Terminal, languages: &str, preference: &str) {
    terminal.expect(LANGUAGES);
    terminal.answer(languages);
    terminal.expect(PREFERENCE);
    terminal.answer(preference);
    terminal.expect(SAVE);
}

fn assert_saved(sandbox: &Sandbox, run: &Run) {
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains(&format!("Saved {}\n", config(sandbox).display())),
        "{}",
        run.stdout
    );
}

#[test]
fn saves_preferences_and_pulls_the_recommended_model() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());

    let mut terminal = start(&hub, &sandbox);
    choose(&mut terminal, "en-US, fr", "");
    terminal.answer("");
    terminal.expect(DOWNLOAD);
    terminal.answer("y");
    let run = terminal.finish();

    assert_saved(&sandbox, &run);
    assert_eq!(
        fs::read_to_string(config(&sandbox)).unwrap(),
        "languages = [\"en\", \"fr\"]\npreference = \"fast\"\n"
    );
    let recommendation = hub.run(&sandbox, &["models", "recommend"]);
    // Shown as `models recommend` showed it before the download.
    let shown = recommendation.stdout.replace(
        &format!("{NANO} (installed)"),
        &format!("{NANO} (not installed)"),
    );
    let before_would_use = &shown[..shown.find("\nWould use").unwrap()];
    assert!(run.stderr.contains(before_would_use), "{}", run.stderr);
    assert_eq!(
        fs::read_to_string(snapshot_file(&sandbox)).unwrap(),
        WEIGHTS
    );
    assert!(run.stdout.contains("installed at"), "{}", run.stdout);
}

#[test]
fn a_declined_download_still_saves() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());

    let mut terminal = start(&hub, &sandbox);
    choose(&mut terminal, "en", "balanced");
    terminal.answer("y");
    terminal.expect(DOWNLOAD);
    terminal.answer("");
    let run = terminal.finish();

    assert_saved(&sandbox, &run);
    assert!(hub.requests().is_empty());
    assert!(!sandbox.path("hf/hub").exists());
}

#[test]
fn a_failed_download_keeps_the_saved_preferences() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());
    hub.head_status(404);

    let mut terminal = start(&hub, &sandbox);
    choose(&mut terminal, "en", "");
    terminal.answer("");
    terminal.expect(DOWNLOAD);
    terminal.answer("y");
    let run = terminal.finish();

    assert_ne!(run.code, 0);
    assert!(run.stderr.contains("error["), "{}", run.stderr);
    assert!(config(&sandbox).exists());
}

#[test]
fn an_installed_model_is_not_offered_again() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());
    assert_eq!(
        hub.run(&sandbox, &["models", "pull", NANO, "--quiet"]).code,
        0
    );

    let mut terminal = start(&hub, &sandbox);
    choose(&mut terminal, "en", "");
    terminal.answer("");
    let run = terminal.finish();

    assert_saved(&sandbox, &run);
    assert!(!run.stderr.contains(DOWNLOAD), "{}", run.stderr);
}

#[test]
fn preserves_unrelated_settings_comments_formatting_and_mode() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());
    existing(&sandbox, EXISTING);
    fs::set_permissions(config(&sandbox), fs::Permissions::from_mode(0o640)).unwrap();

    let mut terminal = start(&hub, &sandbox);
    terminal.expect("[de]");
    terminal.answer("en");
    terminal.expect("[accurate]");
    terminal.answer("fast");
    terminal.expect(SAVE);
    terminal.answer("");
    terminal.expect(DOWNLOAD);
    terminal.answer("n");
    let run = terminal.finish();

    assert_saved(&sandbox, &run);
    assert_eq!(
        fs::read_to_string(config(&sandbox)).unwrap(),
        EXISTING
            .replace("'accurate'", "\"fast\"")
            .replace("['de']", "[\"en\"]")
    );
    let mode = fs::metadata(config(&sandbox)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    assert!(!run.stderr.contains("firefox"), "{}", run.stderr);
    assert_eq!(
        fs::read_dir(sandbox.path("config/nocap")).unwrap().count(),
        1
    );
}

#[test]
fn keeping_the_current_answers_leaves_the_file_as_it_was() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());
    existing(&sandbox, EXISTING);

    let mut terminal = start(&hub, &sandbox);
    choose(&mut terminal, "", "");
    terminal.answer("");
    // No model in the synthetic catalog covers German, so there is no offer.
    let run = terminal.finish();

    assert_saved(&sandbox, &run);
    assert_eq!(fs::read_to_string(config(&sandbox)).unwrap(), EXISTING);
}

#[test]
fn keeps_windows_line_endings() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());
    existing(&sandbox, "# mine\r\n");

    let mut terminal = start(&hub, &sandbox);
    choose(&mut terminal, "de", "");
    terminal.answer("");
    let run = terminal.finish();

    assert_saved(&sandbox, &run);
    assert_eq!(
        fs::read_to_string(config(&sandbox)).unwrap(),
        "# mine\r\nlanguages = [\"de\"]\r\npreference = \"fast\"\r\n"
    );
}

#[test]
fn a_symlinked_file_stays_a_link() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());
    fs::create_dir_all(sandbox.path("config/nocap")).unwrap();
    fs::write(sandbox.path("work/dotfile.toml"), "# mine\n").unwrap();
    symlink(sandbox.path("work/dotfile.toml"), config(&sandbox)).unwrap();

    let mut terminal = start(&hub, &sandbox);
    choose(&mut terminal, "none", "");
    terminal.answer("");
    terminal.expect(DOWNLOAD);
    terminal.answer("");
    let run = terminal.finish();

    assert_saved(&sandbox, &run);
    assert!(fs::symlink_metadata(config(&sandbox)).unwrap().is_symlink());
    assert_eq!(
        fs::read_to_string(sandbox.path("work/dotfile.toml")).unwrap(),
        "# mine\nlanguages = []\npreference = \"fast\"\n"
    );
}

#[test]
fn asks_again_after_an_unusable_answer() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());

    let mut terminal = start(&hub, &sandbox);
    terminal.expect(LANGUAGES);
    terminal.answer("english");
    terminal.expect("not a language code");
    terminal.expect(LANGUAGES);
    terminal.answer("en");
    terminal.expect(PREFERENCE);
    terminal.answer("quick");
    terminal.expect("fast, balanced or accurate");
    terminal.expect(PREFERENCE);
    terminal.answer("fast");
    terminal.expect(SAVE);
    terminal.answer("maybe");
    terminal.expect(SAVE);
    terminal.answer("n");
    let run = terminal.finish();

    assert_eq!((run.code, run.stdout.as_str()), (0, "Nothing changed.\n"));
    assert!(!sandbox.path("config/nocap").exists());
    assert!(hub.requests().is_empty());
}

#[test]
fn ending_input_at_any_question_changes_nothing() {
    for answered in 0..4 {
        let (hub, sandbox) = (StubHub::new(), Sandbox::new());
        existing(&sandbox, EXISTING);

        let mut terminal = start(&hub, &sandbox);
        for (question, answer) in [(LANGUAGES, "en"), (PREFERENCE, "fast"), (SAVE, "y")]
            .into_iter()
            .take(answered)
        {
            terminal.expect(question);
            terminal.answer(answer);
        }
        terminal.expect([LANGUAGES, PREFERENCE, SAVE, DOWNLOAD][answered]);
        terminal.end_input();
        let run = terminal.finish();

        assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{answered}");
        assert!(run.stderr.contains("nothing was changed"), "{}", run.stderr);
        assert_eq!(fs::read_to_string(config(&sandbox)).unwrap(), EXISTING);
        assert!(hub.requests().is_empty());
    }
}

#[test]
fn interrupting_changes_nothing() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());

    let mut terminal = start(&hub, &sandbox);
    choose(&mut terminal, "en", "");
    terminal.interrupt();
    let run = terminal.finish();

    assert_eq!(run.code, -1);
    assert!(!sandbox.path("config/nocap").exists());
}

#[test]
fn refuses_to_run_without_a_terminal() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());

    let output = hub
        .command(&sandbox)
        .arg("setup")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let run = finished(output);

    assert_eq!((run.code, run.stdout.as_str()), (2, ""));
    assert!(
        run.stderr.starts_with("error[INVALID_INPUT]: "),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("config.toml"), "{}", run.stderr);
    assert!(!sandbox.path("config/nocap").exists());
}

#[test]
fn leaves_an_invalid_file_alone() {
    let (hub, sandbox) = (StubHub::new(), Sandbox::new());
    existing(&sandbox, "nonsense");

    let run = start(&hub, &sandbox).finish();

    assert_eq!(run.code, 2);
    assert!(
        run.stderr.contains("error[INVALID_CONFIG]"),
        "{}",
        run.stderr
    );
    assert_eq!(fs::read_to_string(config(&sandbox)).unwrap(), "nonsense");
}
