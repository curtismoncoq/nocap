//! The transcript cache: what it answers, what it never does and how
//! concurrent processes share the work.

mod support;

use std::fs::{self, File, Permissions};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::{Run, Sandbox};

const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
const INFO: &str = include_str!("fixtures/dubbed/info.json");
/// How long anything here may take before the test fails.
const DEADLINE: Duration = Duration::from_secs(20);

/// A json3 track with one cue per text, a second apart, or with none.
fn track(texts: &[&str]) -> String {
    let events: Vec<Value> = texts
        .iter()
        .enumerate()
        .map(|(i, text)| json!({"tStartMs": i * 1000, "dDurationMs": 1000, "segs": [{"utf8": text}]}))
        .collect();
    json!({"wireMagic": "pb3", "events": events}).to_string()
}

/// English speech with English and French subtitles, German and French machine
/// translations, French and German dubs, and speech recognised in the French
/// one. Every caption file holds its name.
fn video() -> Sandbox {
    let sandbox = Sandbox::with_fixture("dubbed");
    let mut info: Value = serde_json::from_str(INFO).unwrap();
    info["automatic_captions"]["fr-orig"] = json!([{
        "ext": "json3",
        "url": "https://example.invalid/t?kind=asr&lang=fr&signature=SECRET"
    }]);
    sandbox.fake("info.json", &info.to_string());
    for name in [
        "captions.en",
        "captions.fr",
        "auto.en-orig",
        "auto.de",
        "auto.fr",
        "auto.fr-orig",
    ] {
        sandbox.fake(&format!("{name}.json3"), &track(&[name, "second"]));
    }
    sandbox
}

fn run(sandbox: &Sandbox, args: &[&str]) -> Run {
    sandbox.run(&[&["--quiet"], args, &[URL]].concat())
}

/// A successful JSON transcript.
fn read(sandbox: &Sandbox, args: &[&str]) -> Value {
    let run = run(sandbox, &[args, &["--json"]].concat());
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
    serde_json::from_str(&run.stdout).unwrap()
}

fn text(sandbox: &Sandbox, args: &[&str]) -> String {
    read(sandbox, args)["segments"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// How many yt-dlp runs `action` caused.
fn extractions<T>(sandbox: &Sandbox, action: impl FnOnce() -> T) -> (usize, T) {
    let before = sandbox.calls().len();
    let result = action();
    (sandbox.calls().len() - before, result)
}

/// Everything under the cache directory.
fn cached(sandbox: &Sandbox) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut directories = vec![sandbox.path("cache")];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path.clone());
            }
            found.push(path);
        }
    }
    found
}

/// The one file holding the text of a cached track.
fn entry(sandbox: &Sandbox, text: &str) -> PathBuf {
    let mut found = cached(sandbox)
        .into_iter()
        .filter(|path| fs::read_to_string(path).is_ok_and(|s| s.contains(text)));
    let path = found.next().expect("no such entry");
    assert_eq!(found.next(), None);
    path
}

#[test]
fn a_second_request_needs_no_extraction_and_prints_the_same() {
    let sandbox = video();
    let first = run(&sandbox, &[]);
    assert_eq!(first.code, 0, "{}", first.stderr);

    let (calls, second) = extractions(&sandbox, || run(&sandbox, &[]));

    assert_eq!((calls, second.code), (0, 0));
    assert_eq!(second.stdout, first.stdout);
    let fresh = read(&sandbox, &["--no-cache"]);
    assert_eq!(read(&sandbox, &[]), fresh);
}

/// Captions have no model, and always an ID and a link, but what is cached
/// must hold either way.
#[test]
fn a_cached_transcript_keeps_its_model_and_missing_id_and_link() {
    let sandbox = video();
    read(&sandbox, &[]);
    let path = entry(&sandbox, "captions.en");
    let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let transcript = &mut record["data"]["transcript"];
    transcript["model"] = json!("some-model");
    transcript["video_id"] = Value::Null;
    transcript["url"] = Value::Null;
    fs::write(&path, record.to_string()).unwrap();

    let (calls, document) = extractions(&sandbox, || read(&sandbox, &[]));

    assert_eq!(calls, 0);
    assert_eq!(document["model"], "some-model");
    assert_eq!(document["video_id"], Value::Null);
    assert_eq!(document["url"], Value::Null);
}

#[test]
fn the_cached_copy_is_complete_and_serves_every_rendering() {
    let sandbox = video();
    sandbox.fake("captions.en.json3", &track(&["one &amp; two", "three"]));
    let truncated = read(&sandbox, &["--max-chars", "4"]);
    assert_eq!(truncated["truncated"], true);

    let (calls, ()) = extractions(&sandbox, || {
        let full = read(&sandbox, &[]);
        assert_eq!(full["truncated"], false);
        assert_eq!(full["segments"][1]["text"], "three");
        assert_eq!(text(&sandbox, &["--start", "1"]), "three");
        assert_eq!(text(&sandbox, &["--chapter", "1"]), "one & two");
        assert_eq!(text(&sandbox, &["--raw"]), "one &amp; two");
        assert!(run(&sandbox, &["--timestamps"]).stdout.contains("[0:00] "));
    });

    assert_eq!(calls, 0);
}

#[test]
fn the_linked_time_is_the_requests() {
    let sandbox = video();
    let linked = |time: &str| {
        let link = format!("https://youtu.be/dQw4w9WgXcQ{time}");
        let run = sandbox.run(&["--quiet", "--json", &link]);
        serde_json::from_str::<Value>(&run.stdout).expect(&run.stderr)["linked_time"].clone()
    };

    assert_eq!(linked("?t=7"), 7);
    let (calls, ()) = extractions(&sandbox, || {
        assert_eq!(linked("?t=1m"), 60);
        assert_eq!(linked(""), Value::Null);
    });

    assert_eq!(calls, 0);
}

#[test]
fn json_names_the_tracks_and_their_types_as_info_does() {
    let sandbox = video();
    for _ in 0..2 {
        let plain = read(&sandbox, &[]);
        assert_eq!(
            plain["caption_track"],
            json!({"id": "en", "type": "manual"})
        );
        assert_eq!(
            plain["audio_track"],
            json!({"id": "en-US", "type": "original"})
        );
    }
    let german = read(&sandbox, &["--lang", "de"]);
    assert_eq!(
        german["caption_track"],
        json!({"id": "de", "type": "machine_translation"})
    );
}

#[test]
fn a_named_language_shares_the_entry_only_when_it_selects_the_same_track() {
    let sandbox = video();
    assert_eq!(text(&sandbox, &[]), "captions.en");

    let (calls, ()) = extractions(&sandbox, || {
        for args in [
            &["--lang", "en"][..],
            &["--lang", "EN-us"],
            &["--audio-lang", "en"],
        ] {
            assert_eq!(text(&sandbox, args), "captions.en", "{args:?}");
        }
    });
    assert_eq!(calls, 0);

    // Another language, and the dub with the same language, are other tracks.
    let (calls, ()) = extractions(&sandbox, || {
        assert_eq!(text(&sandbox, &["--lang", "fr"]), "captions.fr");
        assert_eq!(text(&sandbox, &["--audio-lang", "fr"]), "auto.fr-orig");
    });
    assert_eq!(calls, 4);
    let (calls, ()) = extractions(&sandbox, || {
        assert_eq!(text(&sandbox, &[]), "captions.en");
        assert_eq!(text(&sandbox, &["--lang", "fr"]), "captions.fr");
        assert_eq!(text(&sandbox, &["--audio-lang", "fr"]), "auto.fr-orig");
    });
    assert_eq!(calls, 0);
}

#[test]
fn human_automatic_and_translated_tracks_are_three_entries() {
    let sandbox = video();
    let french = |args: &[&str]| {
        let document = read(&sandbox, args);
        (
            document["caption_track"]["type"].clone(),
            document["language"].clone(),
            document["segments"][0]["text"].clone(),
        )
    };
    // The translation is read while the other two have no text.
    sandbox.fake("captions.fr.json3", &track(&[]));
    sandbox.fake("auto.fr-orig.json3", &track(&[]));
    let translated = (
        json!("machine_translation"),
        json!("fr-t-en"),
        json!("auto.fr"),
    );
    assert_eq!(french(&["--lang", "fr"]), translated);

    sandbox.fake("captions.fr.json3", &track(&["captions.fr"]));
    sandbox.fake("auto.fr-orig.json3", &track(&["auto.fr-orig"]));
    let automatic = (json!("automatic"), json!("fr"), json!("auto.fr-orig"));
    let human = (json!("manual"), json!("fr"), json!("captions.fr"));
    assert_eq!(french(&["--audio-lang", "fr"]), automatic);
    assert_eq!(french(&["--lang", "fr", "--refresh"]), human);

    let (calls, ()) = extractions(&sandbox, || {
        assert_eq!(french(&["--audio-lang", "fr"]), automatic);
        assert_eq!(french(&["--lang", "fr"]), human);
    });
    assert_eq!(calls, 0);
    let entries = ["auto.fr", "auto.fr-orig", "captions.fr"]
        .map(|text| entry(&sandbox, &format!("\"{text}\"")));
    assert_eq!(std::collections::HashSet::from(entries).len(), 3);
}

#[test]
fn a_track_without_text_is_remembered_as_such() {
    let sandbox = video();
    sandbox.fake("captions.en.json3", &track(&[]));
    assert_eq!(text(&sandbox, &[]), "auto.en-orig");

    let (calls, again) = extractions(&sandbox, || text(&sandbox, &[]));

    assert_eq!((calls, again.as_str()), (0, "auto.en-orig"));
}

#[test]
fn a_stream_that_just_ended_is_not_cached() {
    let sandbox = video();
    let mut info: Value = serde_json::from_str(INFO).unwrap();
    info["live_status"] = json!("post_live");
    sandbox.fake("info.json", &info.to_string());

    read(&sandbox, &[]);
    let (calls, _) = extractions(&sandbox, || read(&sandbox, &[]));

    assert_eq!(calls, 2);
}

#[test]
fn a_listing_with_withheld_captions_answers_only_for_human_ones() {
    let warning =
        "WARNING: There are missing subtitles languages because a PO token was not provided";
    let sandbox = video();
    sandbox.fake("stderr", warning);
    assert_eq!(text(&sandbox, &[]), "captions.en");
    let (calls, _) = extractions(&sandbox, || text(&sandbox, &[]));
    assert_eq!(calls, 0);

    // It does not replace a complete listing either.
    let sandbox = video();
    read(&sandbox, &["--lang", "fr"]);
    let mut info: Value = serde_json::from_str(INFO).unwrap();
    info["subtitles"].as_object_mut().unwrap().remove("fr");
    sandbox.fake("info.json", &info.to_string());
    sandbox.fake("stderr", warning);
    read(&sandbox, &["--refresh"]);
    let (calls, french) = extractions(&sandbox, || text(&sandbox, &["--lang", "fr"]));
    assert_eq!((calls, french.as_str()), (0, "captions.fr"));
}

#[test]
fn authenticated_requests_neither_read_nor_write() {
    for credentials in [
        &["--cookies", "cookies.txt"][..],
        &["--cookies-from-browser", "firefox"],
    ] {
        let sandbox = video();
        fs::write(sandbox.path("work/cookies.txt"), "# Netscape\n").unwrap();

        let (calls, ()) = extractions(&sandbox, || {
            read(&sandbox, credentials);
            read(&sandbox, credentials);
        });
        assert_eq!(calls, 4);
        assert_eq!(cached(&sandbox), Vec::<PathBuf>::new(), "{credentials:?}");

        // Nor do they see what others cached.
        read(&sandbox, &[]);
        let before = cached(&sandbox);
        sandbox.fake("captions.en.json3", &track(&["private"]));
        assert_eq!(text(&sandbox, credentials), "private");
        assert_eq!(cached(&sandbox), before);
        assert_eq!(text(&sandbox, &[]), "captions.en");
    }
}

/// Paths under the user's directories that name the video, or files there that
/// mention it, in plain text or in the hex the cache names directories with.
fn traces(sandbox: &Sandbox) -> Vec<PathBuf> {
    let id = "dQw4w9WgXcQ";
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    let names = |text: &str| text.contains(id) || text.contains(&hex);
    let mut found = Vec::new();
    let mut directories: Vec<PathBuf> = ["home", "config", "cache", "data", "hf", "tmp", "work"]
        .map(|name| sandbox.path(name))
        .into();
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let mentioned = if path.is_dir() {
                directories.push(path.clone());
                false
            } else {
                names(&String::from_utf8_lossy(&fs::read(&path).unwrap()))
            };
            if names(&name) || mentioned {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn configured_credentials_bypass_the_cache_too() {
    for setting in [
        "cookies_from_browser = 'firefox'",
        "cookies = 'cookies.txt'",
    ] {
        let sandbox = video();
        fs::create_dir(sandbox.path("config/nocap")).unwrap();
        fs::write(
            sandbox.path("config/nocap/config.toml"),
            format!("[auth]\n{setting}\n"),
        )
        .unwrap();
        fs::write(sandbox.path("config/nocap/cookies.txt"), "# Netscape\n").unwrap();

        let (calls, ()) = extractions(&sandbox, || {
            read(&sandbox, &[]);
            read(&sandbox, &[]);
            read(&sandbox, &["--refresh"]);
        });
        assert_eq!(calls, 6, "{setting}");
        assert_eq!(cached(&sandbox), Vec::<PathBuf>::new(), "{setting}");
        assert_eq!(traces(&sandbox), Vec::<PathBuf>::new(), "{setting}");

        // Without them this is an ordinary request.
        read(&sandbox, &["--no-cookies"]);
        assert!(!traces(&sandbox).is_empty());
        let (calls, _) = extractions(&sandbox, || read(&sandbox, &["--no-cookies"]));
        assert_eq!(calls, 0);
    }
}

#[test]
fn no_cache_neither_reads_nor_writes() {
    let sandbox = video();
    let (calls, ()) = extractions(&sandbox, || {
        read(&sandbox, &["--no-cache"]);
    });
    assert_eq!(calls, 2);
    assert_eq!(cached(&sandbox), Vec::<PathBuf>::new());

    read(&sandbox, &[]);
    sandbox.fake("captions.en.json3", &track(&["new"]));
    assert_eq!(text(&sandbox, &["--no-cache"]), "new");
    assert_eq!(text(&sandbox, &[]), "captions.en");
}

#[test]
fn refresh_replaces_the_entry_and_a_failed_one_keeps_it() {
    let sandbox = video();
    read(&sandbox, &[]);
    sandbox.fake("captions.en.json3", &track(&["new"]));
    assert_eq!(text(&sandbox, &["--refresh"]), "new");
    assert_eq!(text(&sandbox, &[]), "new");

    sandbox.fake("stderr", "ERROR: Video unavailable");
    sandbox.fake("exit", "1");
    let failed = run(&sandbox, &["--refresh"]);
    assert_eq!((failed.code, failed.stdout.as_str()), (3, ""));
    assert_eq!(text(&sandbox, &[]), "new");
}

#[test]
fn contradictory_cache_options_are_rejected() {
    let sandbox = video();
    for args in [
        &["--refresh", "--no-cache"][..],
        &["--info", "--refresh"],
        &["--chapters", "--no-cache"],
        &["--refresh", "models", "list"],
        &["--no-cache", "setup"],
        &["--refresh", "cache", "list"],
        &["cache", "clear", "--no-cache"],
    ] {
        let run = run(&sandbox, args);
        assert_eq!(run.code, 2, "{args:?}: {}", run.stderr);
    }
    assert!(sandbox.calls().is_empty());
}

#[test]
fn info_and_chapters_always_ask_the_video() {
    let sandbox = video();
    read(&sandbox, &[]);
    for args in [&["--info"], &["--chapters"]] {
        let (calls, result) = extractions(&sandbox, || run(&sandbox, args));
        assert_eq!((calls, result.code), (1, 0));
    }
}

#[test]
fn the_cache_is_private_and_holds_no_links() {
    let sandbox = video();
    read(&sandbox, &[]);
    read(&sandbox, &["--lang", "de"]);

    let found = cached(&sandbox);
    assert!(!found.is_empty());
    for path in found {
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let private = if path.is_dir() { 0o700 } else { 0o600 };
        assert_eq!(mode, private, "{}", path.display());
        if path.is_file() {
            let contents = fs::read_to_string(&path).unwrap();
            for link in ["SECRET", "example.invalid", "timedtext"] {
                assert!(!contents.contains(link), "{contents}");
            }
        }
    }
}

/// The entry as another version of nocap would have written it.
fn outdated(entry: &str) -> String {
    let (before, after) = entry.split_once("\"version\":").unwrap();
    let rest = after.trim_start_matches(|c: char| c.is_ascii_digit());
    format!("{before}\"version\":0{rest}")
}

#[test]
fn damaged_and_outdated_entries_are_misses() {
    let damage: [fn(&str) -> String; 4] = [
        |_| "not json".to_owned(),
        |entry| entry[..entry.len() / 2].to_owned(),
        outdated,
        |entry| entry.replace("dQw4w9WgXcQ", "aaaaaaaaaaa"),
    ];
    for damage in damage {
        let sandbox = video();
        read(&sandbox, &[]);
        let path = entry(&sandbox, "captions.en");
        let damaged = damage(&fs::read_to_string(&path).unwrap());
        fs::write(&path, damaged).unwrap();

        let (calls, again) = extractions(&sandbox, || text(&sandbox, &[]));
        assert_eq!((calls, again.as_str()), (2, "captions.en"));
        let (calls, _) = extractions(&sandbox, || text(&sandbox, &[]));
        assert_eq!(calls, 0, "the entry was not replaced");
    }
}

#[test]
fn a_partial_entry_never_answers_a_broader_request() {
    let sandbox = video();
    read(&sandbox, &[]);
    let path = entry(&sandbox, "captions.en");
    let full = fs::read_to_string(&path).unwrap();
    let partial = full.replace(
        "\"coverage\":\"full\"",
        "\"coverage\":{\"partial\":{\"start\":0.0,\"end\":1.0}}",
    );
    assert_ne!(partial, full);
    fs::write(&path, partial).unwrap();

    let (calls, document) = extractions(&sandbox, || read(&sandbox, &[]));

    assert_eq!(calls, 2);
    assert_eq!(document["segments"][1]["text"], "second");
}

#[test]
fn an_unwritable_cache_still_gives_the_transcript() {
    let sandbox = video();
    // A file where the cache directory belongs.
    fs::write(sandbox.path("cache/nocap"), "").unwrap();

    assert_eq!(text(&sandbox, &[]), "captions.en");
    assert_eq!(text(&sandbox, &[]), "captions.en");

    let sandbox = video();
    read(&sandbox, &[]);
    for path in cached(&sandbox).into_iter().filter(|path| path.is_dir()) {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o500)).unwrap();
    }
    assert_eq!(text(&sandbox, &["--lang", "fr"]), "captions.fr");
    for path in cached(&sandbox).into_iter().filter(|path| path.is_dir()) {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

/// A running nocap, killed if the test ends first.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Running {
    fn start(sandbox: &Sandbox, args: &[&str]) -> Self {
        let mut command: Command = sandbox.command();
        command
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Self(command.spawn().unwrap())
    }

    /// Return once it reports waiting for another process.
    fn wait_until_waiting(&mut self) {
        let stderr = self.0.stderr.take().unwrap();
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                // Keeps reading, so that the process can keep writing.
                let _ = send.send(line.unwrap_or_default());
            }
        });
        loop {
            let line = receive.recv_timeout(DEADLINE).expect("it did not wait");
            if line.contains("Waiting for an identical request") {
                break;
            }
        }
    }

    /// Its exit status and stdout.
    fn finish(mut self) -> (i32, String) {
        let deadline = Instant::now() + DEADLINE;
        let status = loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "it did not finish");
            thread::sleep(Duration::from_millis(5));
        };
        let mut stdout = String::new();
        std::io::Read::read_to_string(&mut self.0.stdout.take().unwrap(), &mut stdout).unwrap();
        (status.code().unwrap(), stdout)
    }
}

/// Make yt-dlp wait whenever its arguments contain `text`.
fn hold(sandbox: &Sandbox, text: &str) {
    sandbox.fake("hold", text);
}

fn release(sandbox: &Sandbox) {
    fs::remove_file(sandbox.path("fake/hold")).unwrap();
}

fn wait_for_calls(sandbox: &Sandbox, count: usize) {
    let deadline = Instant::now() + DEADLINE;
    while sandbox.calls().len() < count {
        assert!(Instant::now() < deadline, "yt-dlp was not run");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn identical_concurrent_requests_cause_one_extraction() {
    for args in [&[][..], &["--refresh"]] {
        let sandbox = video();
        hold(&sandbox, "");
        let args = [args, &[URL]].concat();
        let leader = Running::start(&sandbox, &args);
        wait_for_calls(&sandbox, 1);
        let mut waiters = [(); 3].map(|()| Running::start(&sandbox, &args));
        waiters.iter_mut().for_each(Running::wait_until_waiting);
        release(&sandbox);

        let (code, stdout) = leader.finish();
        assert_eq!(code, 0);
        for waiter in waiters {
            assert_eq!(waiter.finish(), (0, stdout.clone()));
        }
        assert_eq!(sandbox.calls().len(), 2);
    }
}

#[test]
fn a_waiting_request_takes_over_from_a_killed_one() {
    let sandbox = video();
    hold(&sandbox, "");
    let leader = Running::start(&sandbox, &[URL]);
    wait_for_calls(&sandbox, 1);
    let mut waiter = Running::start(&sandbox, &[URL]);
    waiter.wait_until_waiting();

    drop(leader);
    wait_for_calls(&sandbox, 2);
    release(&sandbox);

    let (code, stdout) = waiter.finish();
    assert_eq!(code, 0);
    assert!(stdout.contains("captions.en"), "{stdout}");
}

/// Unlike a kill, these let nocap clean up, which must not leave waiters with
/// a failure. A terminal signals the whole group, so yt-dlp dies on its own.
#[test]
fn a_waiting_request_takes_over_from_a_signalled_one() {
    for (name, group) in [
        ("INT", false),
        ("TERM", false),
        ("HUP", false),
        ("INT", true),
        ("TERM", true),
        ("HUP", true),
    ] {
        let sandbox = video();
        hold(&sandbox, "");
        let mut command = sandbox.command();
        command.arg(URL).stdout(Stdio::null()).stderr(Stdio::null());
        command.process_group(0);
        let mut leader = Running(command.spawn().unwrap());
        wait_for_calls(&sandbox, 1);
        let mut waiter = Running::start(&sandbox, &[URL]);
        waiter.wait_until_waiting();

        let target = if group { "-" } else { "" };
        let kill = Command::new("/bin/kill")
            .args(["-s", name, "--", &format!("{target}{}", leader.0.id())])
            .status()
            .unwrap();
        assert!(kill.success());
        wait_for_calls(&sandbox, 2);
        release(&sandbox);

        assert!(!leader.0.wait().unwrap().success(), "{name} {group}");
        let (code, stdout) = waiter.finish();
        assert_eq!(code, 0, "{name} {group}");
        assert!(stdout.contains("captions.en"), "{stdout}");
    }
}

#[test]
fn waiters_get_the_failure_instead_of_retrying_in_turn() {
    let sandbox = video();
    sandbox.fake("stderr", "ERROR: HTTP Error 503");
    sandbox.fake("exit", "1");
    hold(&sandbox, "");
    let leader = Running::start(&sandbox, &[URL]);
    wait_for_calls(&sandbox, 1);
    let mut waiters = [(); 2].map(|()| Running::start(&sandbox, &[URL]));
    waiters.iter_mut().for_each(Running::wait_until_waiting);
    release(&sandbox);

    assert_eq!(leader.finish(), (4, String::new()));
    for waiter in waiters {
        assert_eq!(waiter.finish(), (4, String::new()));
    }
    // One request and its two retries.
    assert_eq!(sandbox.calls().len(), 3);

    // Someone asking afterwards tries again.
    fs::remove_file(sandbox.path("fake/exit")).unwrap();
    fs::remove_file(sandbox.path("fake/stderr")).unwrap();
    read(&sandbox, &[]);
}

#[test]
fn unrelated_requests_do_not_wait() {
    let sandbox = video();
    hold(&sandbox, "dQw4w9WgXcQ");
    let held = Running::start(&sandbox, &["--quiet", URL]);
    wait_for_calls(&sandbox, 1);

    let other = Running::start(&sandbox, &["--quiet", "aaaaaaaaaaa"]);
    assert_eq!(other.finish().0, 0);

    release(&sandbox);
    assert_eq!(held.finish().0, 0);
}

/// Where the transcripts of the video at `URL` are kept.
const VIDEO: &str = "cache/nocap/transcripts/6451773477395767586351";

/// A successful `cache` command, giving its stdout.
fn manage(sandbox: &Sandbox, args: &[&str]) -> String {
    let run = sandbox.run(&[&["cache"], args].concat());
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
    run.stdout
}

fn listing(sandbox: &Sandbox) -> Value {
    serde_json::from_str(&manage(sandbox, &["list", "--json"])).unwrap()
}

/// The bytes in the files under `relative`.
fn bytes(sandbox: &Sandbox, relative: &str) -> u64 {
    fs::read_dir(sandbox.path(relative))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let metadata = entry.metadata().unwrap();
            if metadata.is_dir() {
                bytes(
                    sandbox,
                    &format!("{relative}/{}", entry.file_name().display()),
                )
            } else {
                metadata.len()
            }
        })
        .sum()
}

#[test]
fn the_cache_is_listed_and_cleared() {
    let sandbox = video();
    assert_eq!(manage(&sandbox, &["list"]), "No cached transcripts.\n");
    assert_eq!(manage(&sandbox, &["clear"]), "Nothing to clear.\n");

    read(&sandbox, &[]);
    assert_eq!(sandbox.run(&["--quiet", "aaaaaaaaaaa"]).code, 0);
    let title = read(&sandbox, &[])["title"].as_str().unwrap().to_owned();
    let total = bytes(&sandbox, "cache/nocap/transcripts");

    let list = listing(&sandbox);
    assert_eq!(
        (&list["version"], &list["kind"], &list["size_bytes"]),
        (&json!(1), &json!("cache"), &json!(total))
    );
    let entries = list["transcripts"].as_array().unwrap();
    let ids: Vec<_> = entries.iter().map(|e| &e["id"]).collect();
    assert_eq!(ids, ["aaaaaaaaaaa", "dQw4w9WgXcQ"]);
    assert_eq!(entries[1]["title"], json!(title));
    assert_eq!(entries[1]["size_bytes"], json!(bytes(&sandbox, VIDEO)));

    let human = manage(&sandbox, &["list"]);
    let size = bytes(&sandbox, VIDEO);
    assert!(
        human.contains(&format!("dQw4w9WgXcQ  {size} B  {title}\n")),
        "{human}"
    );
    assert!(human.ends_with(&format!("\nTotal: {total} B\n")), "{human}");

    let before = sandbox.calls().len();
    assert_eq!(
        manage(&sandbox, &["clear"]),
        format!("Cleared the transcript cache, freeing {total} B.\n")
    );
    assert!(!sandbox.path(VIDEO).exists());
    assert_eq!(listing(&sandbox)["transcripts"], json!([]));
    assert_eq!(sandbox.calls().len(), before);
    assert_eq!(extractions(&sandbox, || read(&sandbox, &[])).0, 2);
}

#[test]
fn a_failed_request_is_not_listed_as_cached() {
    let sandbox = video();
    sandbox.fail_attempt(1, "ERROR: x: Private video\n");
    assert_eq!(run(&sandbox, &[]).code, 3);

    assert_eq!(listing(&sandbox)["transcripts"], json!([]));
    assert_eq!(manage(&sandbox, &["list"]), "No cached transcripts.\n");
}

#[test]
fn only_what_the_transcript_cache_created_is_deleted() {
    let sandbox = video();
    read(&sandbox, &[]);
    let kept = [
        "cache/nocap/transcripts/notes.json",
        "cache/nocap/transcripts/other/video.json",
        &format!("{VIDEO}/notes.json"),
        &format!("{VIDEO}/notes.lock"),
        &format!("{VIDEO}/.tmp-mine"),
        &format!("{VIDEO}/sub/video.json"),
        "cache/nocap/verified/1-2",
        "cache/huggingface/hub/models--a--b/blobs/c",
        "config/nocap/config.toml",
        "hf/hub/models--a--b/blobs/c",
    ];
    for path in kept {
        let path = sandbox.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }
    // What a killed write leaves.
    let temporary = sandbox.path(&format!("{VIDEO}/.tmpAb12Cd"));
    fs::write(&temporary, "half a record").unwrap();

    manage(&sandbox, &["clear"]);

    for path in kept {
        assert!(sandbox.path(path).exists(), "{path}");
    }
    assert!(!temporary.exists());
    assert_eq!(listing(&sandbox)["transcripts"], json!([]));
}

#[test]
fn links_in_the_cache_are_never_followed() {
    let sandbox = video();
    read(&sandbox, &[]);
    let outside = sandbox.path("outside");
    fs::rename(sandbox.path(VIDEO), &outside).unwrap();
    let intact = || fs::read_dir(&outside).unwrap().count();
    let files = intact();

    // A linked video directory.
    symlink(&outside, sandbox.path(VIDEO)).unwrap();
    assert_eq!(listing(&sandbox)["transcripts"], json!([]));
    let out = manage(&sandbox, &["clear"]);
    assert!(out.contains("is a symbolic link"), "{out}");
    assert!(sandbox.path(VIDEO).is_symlink());
    assert_eq!(intact(), files);

    // Linked files, one of them a lock.
    fs::remove_file(sandbox.path(VIDEO)).unwrap();
    fs::create_dir(sandbox.path(VIDEO)).unwrap();
    let target = outside.join("video.json");
    let contents = fs::read_to_string(&target).unwrap();
    for name in ["video.json", "0123456789abcdef0123456789abcdef.lock"] {
        symlink(&target, sandbox.path(&format!("{VIDEO}/{name}"))).unwrap();
    }
    assert_eq!(manage(&sandbox, &["clear"]), "Nothing to clear.\n");
    assert!(sandbox.path(&format!("{VIDEO}/video.json")).is_symlink());
    assert_eq!(fs::read_to_string(&target).unwrap(), contents);

    // A linked transcript directory.
    let root = sandbox.path("cache/nocap/transcripts");
    fs::remove_dir_all(&root).unwrap();
    let elsewhere = sandbox.path("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::rename(&outside, elsewhere.join("6451773477395767586351")).unwrap();
    symlink(&elsewhere, &root).unwrap();
    for args in [&["cache", "list", "--json"][..], &["cache", "clear"]] {
        let run = sandbox.run(args);
        assert_eq!((run.code, run.stdout.as_str()), (7, ""), "{args:?}");
        assert!(run.stderr.contains("CACHE_ERROR"), "{}", run.stderr);
        assert!(run.stderr.contains("symbolic link"), "{}", run.stderr);
    }
    let survivors = fs::read_dir(elsewhere.join("6451773477395767586351")).unwrap();
    assert_eq!(survivors.count(), files);
}

#[test]
fn a_listed_title_cannot_drive_the_terminal() {
    let sandbox = video();
    let mut info: Value =
        serde_json::from_str(&fs::read_to_string(sandbox.path("fake/info.json")).unwrap()).unwrap();
    let title = "\u{1b}[31mRed\u{1b}[0m\u{1b}]0;owned\u{7} \u{9b}2Jtail\r\nforged\u{8}\u{1b}";
    info["title"] = json!(title);
    sandbox.fake("info.json", &info.to_string());
    read(&sandbox, &[]);

    let human = manage(&sandbox, &["list"]);
    assert!(human.contains("  Red tail forged\n"), "{human:?}");
    assert!(!human.chars().any(|c| c.is_control() && c != '\n'));
    assert_eq!(listing(&sandbox)["transcripts"][0]["title"], json!(title));
}

#[test]
fn damaged_and_outdated_entries_are_listed_and_cleared() {
    let sandbox = video();
    read(&sandbox, &[]);
    let written = entry(&sandbox, "captions.en");
    let old = outdated(&fs::read_to_string(&written).unwrap());
    fs::write(&written, old).unwrap();
    fs::write(sandbox.path(&format!("{VIDEO}/video.json")), [0xff, b'{']).unwrap();
    fs::write(sandbox.path(&format!("{VIDEO}/manual.de.json")), "[1, 2").unwrap();
    // A kind of entry that does not exist yet.
    fs::write(
        sandbox.path(&format!("{VIDEO}/transcription.a.en.json")),
        "{}",
    )
    .unwrap();
    let size = bytes(&sandbox, VIDEO);

    assert_eq!(
        listing(&sandbox)["transcripts"][0]["size_bytes"],
        json!(size)
    );
    assert_eq!(
        manage(&sandbox, &["clear"]),
        format!("Cleared the transcript cache, freeing {size} B.\n")
    );
    assert!(!sandbox.path(VIDEO).exists());
}

#[test]
fn what_cannot_be_removed_is_reported() {
    let sandbox = video();
    read(&sandbox, &[]);
    let mode = |mode| fs::set_permissions(sandbox.path(VIDEO), Permissions::from_mode(mode));
    mode(0o500).unwrap();

    let run = sandbox.run(&["cache", "clear"]);
    mode(0o700).unwrap();

    assert_eq!((run.code, run.stdout.as_str()), (7, ""));
    assert!(run.stderr.contains("CACHE_ERROR"), "{}", run.stderr);
    assert!(run.stderr.contains("freeing 0 B"), "{}", run.stderr);
    assert!(run.stderr.contains("video.json"), "{}", run.stderr);
}

#[test]
fn clearing_leaves_a_video_in_use_to_its_processes() {
    let sandbox = video();
    assert_eq!(sandbox.run(&["--quiet", "aaaaaaaaaaa"]).code, 0);
    read(&sandbox, &[]);
    let idle = bytes(&sandbox, "cache/nocap/transcripts") - bytes(&sandbox, VIDEO);
    hold(&sandbox, "");
    let before = sandbox.calls().len();
    let leader = Running::start(&sandbox, &["--refresh", URL]);
    wait_for_calls(&sandbox, before + 1);
    let mut waiter = Running::start(&sandbox, &["--refresh", URL]);
    waiter.wait_until_waiting();
    let used = bytes(&sandbox, VIDEO);

    let out = manage(&sandbox, &["clear"]);
    assert!(out.contains(&format!("freeing {idle} B")), "{out}");
    assert!(out.contains("Retained: dQw4w9WgXcQ is in use"), "{out}");
    assert_eq!(bytes(&sandbox, VIDEO), used);
    release(&sandbox);

    let (code, stdout) = leader.finish();
    assert_eq!(code, 0);
    assert_eq!(waiter.finish(), (0, stdout));
    // The waiter used what the leader saved.
    assert_eq!(sandbox.calls().len(), before + 2);
}

/// Between a process opening its lock file and locking it, `cache clear` may
/// delete it. The test plays both sides of that.
#[test]
fn a_request_never_holds_a_deleted_lock() {
    let sandbox = video();
    read(&sandbox, &[]);
    let lock = fs::read_dir(sandbox.path(VIDEO))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|e| e == "lock"))
        .unwrap();
    let held = || {
        let file = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock);
        let file = file.unwrap();
        file.lock().unwrap();
        file
    };

    let deleted = held();
    let mut command = sandbox.command();
    command
        .args(["--refresh", URL])
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut request = Running(command.spawn().unwrap());
    let stderr = request.0.stderr.take().unwrap();
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            let _ = send.send(line.unwrap_or_default());
        }
    });
    let waits = || loop {
        let line = receive.recv_timeout(DEADLINE).expect("it did not wait");
        if line.contains("Waiting for an identical request") {
            break;
        }
    };
    waits();
    let before = sandbox.calls().len();

    fs::remove_file(&lock).unwrap();
    let replacement = held();
    drop(deleted);
    // It waits for the file everyone else would lock.
    waits();
    assert_eq!(sandbox.calls().len(), before);
    drop(replacement);
    assert!(request.0.wait().unwrap().success());
}
