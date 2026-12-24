//! The README, reference and agent skill against the real CLI, so that they
//! cannot drift. The overrides it uses exist only in debug builds.
#![cfg(debug_assertions)]

mod support;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use nocap::ErrorCode;
use support::Sandbox;

const DOCS: [&str; 3] = ["README.md", "docs/reference.md", "skills/nocap/SKILL.md"];

/// How a command that the parser refuses ends.
const USAGE_ERROR: &str = "hint: Run `nocap --help`.";

fn read(doc: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(doc)).unwrap()
}

/// Words as a shell splits them, up to a comment.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let (mut word, mut quoted) = (None::<String>, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '#' if !quoted && word.is_none() => break,
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// The arguments of every `nocap` line in a shell block, and every inline
/// `nocap ...` span.
fn commands(text: &str) -> Vec<Vec<String>> {
    let mut commands = Vec::new();
    let mut block = None;
    for line in text.lines().map(str::trim) {
        if let Some(language) = line.strip_prefix("```") {
            block = block.is_none().then(|| language.to_owned());
            continue;
        }
        match block.as_deref() {
            Some("sh") if line.starts_with("nocap ") => commands.push(words(line)),
            Some(_) => {}
            None => {
                let spans = line.split('`').skip(1).step_by(2);
                commands.extend(spans.filter(|s| s.starts_with("nocap ")).map(words));
            }
        }
    }
    commands
}

/// `<command>`, `MODEL` and the like stand for something.
fn placeholder(word: &str) -> bool {
    word.starts_with('<') || (word.len() > 1 && word.bytes().all(|b| b.is_ascii_uppercase()))
}

#[test]
fn documented_commands_are_accepted() {
    let mut checked = 0;
    for doc in DOCS {
        for command in commands(&read(doc)) {
            let args: Vec<&str> = command[1..].iter().map(String::as_str).collect();
            if args.iter().any(|arg| placeholder(arg)) {
                continue;
            }
            let sandbox = Sandbox::with_fixture("talk");
            fs::write(sandbox.path("work/recording.m4a"), "audio").unwrap();

            let run = sandbox.run(&args);

            let line = command.join(" ");
            assert!(
                !run.stderr.contains(USAGE_ERROR),
                "{doc}: {line}: {}",
                run.stderr
            );
            checked += 1;
        }
    }
    assert!(checked > 25, "only {checked} commands were found");
}

/// `--flags` written anywhere in `text`.
fn flags(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .filter(|word| {
            word.strip_prefix("--")
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_lowercase()))
        })
        .map(str::to_owned)
        .collect()
}

const HELP: [&[&str]; 11] = [
    &[],
    &["setup"],
    &["doctor"],
    &["models"],
    &["models", "list"],
    &["models", "recommend"],
    &["models", "pull"],
    &["models", "remove"],
    &["cache"],
    &["cache", "list"],
    &["cache", "clear"],
];

#[test]
fn documented_flags_and_help_agree() {
    let sandbox = Sandbox::new();
    let mut offered = BTreeSet::new();
    for command in HELP {
        let run = sandbox.run(&[command, &["--help"]].concat());
        assert_eq!(run.code, 0, "{command:?}");
        offered.extend(flags(&run.stdout));
    }
    offered.remove("--help");

    for doc in DOCS {
        for flag in flags(&read(doc)) {
            // These are cargo's and brew's.
            if ["--path", "--locked", "--help", "--prefix"].contains(&flag.as_str()) {
                continue;
            }
            assert!(offered.contains(&flag), "{doc} names {flag}");
        }
    }
    let reference = flags(&read("docs/reference.md"));
    let missing: Vec<&String> = offered.difference(&reference).collect();
    assert!(missing.is_empty(), "not in the reference: {missing:?}");
}

#[test]
fn every_error_code_is_documented_with_its_exit_status() {
    use ErrorCode::*;
    let codes = [
        InvalidInput,
        InvalidConfig,
        NoCaptions,
        LanguageUnavailable,
        VideoUnavailable,
        AuthRequired,
        NetworkError,
        RateLimited,
        ExtractionFailed,
        MissingDependency,
        UnsupportedPlatform,
        ModelUnavailable,
        DurationLimit,
        TranscriptionFailed,
        ModelIntegrityFailed,
        CacheError,
        IoError,
    ];
    let reference = read("docs/reference.md");
    let skill = read("skills/nocap/SKILL.md");
    for code in codes {
        let row = format!("| {} | `{}` |", code.exit_status(), code.as_str());
        assert!(reference.contains(&row), "no row {row}");
        assert!(skill.contains(code.as_str()), "{}", code.as_str());
    }
}
