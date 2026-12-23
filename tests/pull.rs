//! `nocap models pull` against a local stand-in for the Hub. The overrides
//! exist only in debug builds.
#![cfg(debug_assertions)]

mod support;
#[path = "support/stub_hub.rs"]
mod stub_hub;

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use stub_hub::*;
use support::{Run, Sandbox};

const PULL: [&str; 4] = ["models", "pull", NANO, "--quiet"];

/// The one standard Hub layout every successful pull leaves behind.
fn assert_installed(sandbox: &Sandbox, run: &Run) {
    let path = snapshot_file(sandbox);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{}", run.stderr);
    assert_eq!(
        run.stdout,
        format!("{NANO}: installed at {}\n", path.display())
    );
    assert_eq!(
        fs::read_link(&path).unwrap(),
        Path::new("../../blobs").join(SHA256)
    );
    assert!(fs::symlink_metadata(blob(sandbox)).unwrap().is_file());
    assert_eq!(fs::read_to_string(&path).unwrap(), WEIGHTS);
    assert!(!partial(sandbox).exists());
}

fn assert_failed(run: &Run, code: i32, error: &str) {
    assert_eq!((run.code, run.stdout.as_str()), (code, ""), "{}", run.stderr);
    assert!(
        run.stderr.starts_with(&format!("error[{error}]: ")),
        "{}",
        run.stderr
    );
}

fn spawn(hub: &StubHub, sandbox: &Sandbox, args: &[&str]) -> Child {
    hub.command(sandbox)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Wait for a line of progress, returning the channel so the pipe stays open.
fn await_line(child: &mut Child, start: &str) -> mpsc::Receiver<String> {
    let stderr = BufReader::new(child.stderr.take().unwrap());
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        for line in stderr.lines() {
            let _ = send.send(line.unwrap());
        }
    });
    while !receive
        .recv_timeout(Duration::from_secs(30))
        .unwrap()
        .starts_with(start)
    {}
    receive
}

#[test]
fn downloads_into_the_standard_hub_layout_and_reuses_it() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());

    assert_installed(&sandbox, &hub.run(&sandbox, &PULL));
    assert_eq!(hub.ranges(), [None]);
    let asked = hub.requests().len();

    // An alias names the same model, and nothing is asked of the Hub again.
    let again = hub.run(&sandbox, &["models", "pull", "cohere-2-nano", "--quiet"]);
    assert_installed(&sandbox, &again);
    assert_eq!(hub.requests().len(), asked);
    assert!(sandbox.calls().is_empty());
}

#[test]
fn reuses_verified_weights_of_another_revision_without_the_network() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    let other = repo(&sandbox).join("snapshots").join(OTHER);
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("renamed.gguf"), WEIGHTS).unwrap();

    let run = hub.run(&sandbox, &PULL);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        format!(
            "{NANO}: installed at {}\n",
            other.join("renamed.gguf").display()
        )
    );
    assert!(hub.requests().is_empty());
}

#[test]
fn links_a_blob_another_download_left_without_fetching_it_again() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    fs::create_dir_all(repo(&sandbox).join("blobs")).unwrap();
    fs::write(blob(&sandbox), WEIGHTS).unwrap();

    assert_installed(&sandbox, &hub.run(&sandbox, &PULL));
    assert_eq!(hub.downloads(), 0);
}

#[test]
fn replaces_corrupt_cached_files() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    assert_installed(&sandbox, &hub.run(&sandbox, &PULL));
    fs::write(blob(&sandbox), "tiny nano weightz").unwrap();

    assert_installed(&sandbox, &hub.run(&sandbox, &PULL));
    assert_eq!(hub.downloads(), 2);
}

#[test]
fn progress_names_the_download_unless_quiet() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());

    let run = hub.run(&sandbox, &["models", "pull", NANO]);

    assert_eq!(run.code, 0);
    assert_eq!(run.stderr, format!("Downloading {NANO} (17 B)\n"));
}

#[test]
fn wrong_bytes_are_never_published() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    hub.serve("tiny nano weightz");

    let run = hub.run(&sandbox, &PULL);

    assert_failed(&run, 6, "MODEL_INTEGRITY_FAILED");
    assert!(!blob(&sandbox).exists() && !partial(&sandbox).exists());
    assert!(fs::symlink_metadata(snapshot_file(&sandbox)).is_err());
}

#[test]
fn a_hub_describing_other_content_is_refused_before_downloading() {
    for (etag, size) in [(SHA256, 18), (&"0".repeat(64), 17), ("../../escape", 17)] {
        let (sandbox, hub) = (Sandbox::new(), StubHub::new());
        hub.claim(etag, size);

        let run = hub.run(&sandbox, &PULL);

        assert_failed(&run, 6, "MODEL_INTEGRITY_FAILED");
        assert_eq!(hub.downloads(), 0, "{etag} {size}");
    }
}

#[test]
fn a_download_larger_than_promised_is_refused() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    hub.serve("tiny nano weights and much more");

    assert_failed(&hub.run(&sandbox, &PULL), 6, "MODEL_INTEGRITY_FAILED");
    assert!(!blob(&sandbox).exists() && !partial(&sandbox).exists());
}

#[test]
fn a_dropped_connection_resumes_where_it_stopped() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    hub.script(&[Get::Cut(5), Get::Cut(4)]);

    assert_installed(&sandbox, &hub.run(&sandbox, &PULL));
    assert_eq!(
        hub.ranges(),
        [None, Some("bytes=5-".into()), Some("bytes=9-".into())]
    );
    // Signed addresses expire, so each attempt asks the Hub again.
    let resolved = hub
        .requests()
        .iter()
        .filter(|r| r.method == "GET" && r.path.contains("/resolve/"))
        .count();
    assert_eq!(resolved, 3);
}

#[test]
fn gives_up_after_two_retries_and_keeps_the_partial_for_next_time() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    hub.script(&[Get::Cut(5), Get::Status(503, 0), Get::Status(503, 0)]);

    let run = hub.run(&sandbox, &PULL);

    assert_failed(&run, 4, "NETWORK_ERROR");
    assert!(!run.stderr.contains("secret"), "{}", run.stderr);
    assert_eq!(fs::read_to_string(partial(&sandbox)).unwrap(), "tiny ");
    assert!(!blob(&sandbox).exists());

    assert_installed(&sandbox, &hub.run(&sandbox, &PULL));
    assert_eq!(hub.ranges().last().unwrap().as_deref(), Some("bytes=5-"));
}

#[test]
fn a_server_ignoring_the_range_restarts_from_the_beginning() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    hub.script(&[Get::Cut(5), Get::IgnoreRange]);

    assert_installed(&sandbox, &hub.run(&sandbox, &PULL));
}

#[test]
fn hub_refusals_are_reported_without_pointless_retries() {
    for (head, get, code, error) in [
        (404, Get::Full, 5, "MODEL_UNAVAILABLE"),
        (302, Get::Status(403, 0), 5, "MODEL_UNAVAILABLE"),
        (302, Get::Status(429, 3600), 4, "RATE_LIMITED"),
    ] {
        let (sandbox, hub) = (Sandbox::new(), StubHub::new());
        hub.head_status(head);
        hub.script(&[get]);

        assert_failed(&hub.run(&sandbox, &PULL), code, error);
        assert_eq!(hub.descriptions(), 1);
    }
}

#[test]
fn a_killed_download_is_resumed_by_the_next_process() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    hub.script(&[Get::Stall(7)]);
    let mut child = spawn(&hub, &sandbox, &PULL);
    wait_until("seven bytes are on disk", || {
        fs::metadata(partial(&sandbox)).is_ok_and(|m| m.len() == 7)
    });
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!blob(&sandbox).exists());

    assert_installed(&sandbox, &hub.run(&sandbox, &PULL));
    assert_eq!(hub.ranges(), [None, Some("bytes=7-".into())]);
    hub.release();
}

#[test]
fn competing_pulls_download_once() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    hub.script(&[Get::Stall(7)]);
    let first = spawn(&hub, &sandbox, &PULL);
    wait_until("the first download is under way", || hub.downloads() == 1);

    let mut second = spawn(&hub, &sandbox, &["models", "pull", NANO]);
    let _progress = await_line(&mut second, "Waiting");
    hub.release();

    assert_installed(&sandbox, &finished(first.wait_with_output().unwrap()));
    let second = second.wait_with_output().unwrap();
    assert!(second.status.success());
    assert_eq!(hub.downloads(), 1);
}

#[test]
fn waits_for_another_hub_clients_lock() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    fs::create_dir_all(lock(&sandbox).parent().unwrap()).unwrap();
    let held = fs::File::create(lock(&sandbox)).unwrap();
    held.lock().unwrap();

    let mut child = spawn(&hub, &sandbox, &["models", "pull", NANO]);
    let _progress = await_line(&mut child, "Waiting");
    assert_eq!(hub.downloads(), 0);
    drop(held);

    assert!(child.wait_with_output().unwrap().status.success());
    // Hub clients share the lock file, so it stays.
    assert!(lock(&sandbox).exists());
}

#[test]
fn leaves_other_downloads_partial_files_alone() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    fs::create_dir_all(repo(&sandbox).join("blobs")).unwrap();
    let theirs = repo(&sandbox)
        .join("blobs")
        .join(format!("{SHA256}.0badcafe.incomplete"));
    let old_style = repo(&sandbox)
        .join("blobs")
        .join(format!("{SHA256}.incomplete"));
    fs::write(&theirs, "theirs").unwrap();
    fs::write(&old_style, "old").unwrap();

    assert_installed(&sandbox, &hub.run(&sandbox, &PULL));
    assert_eq!(fs::read_to_string(theirs).unwrap(), "theirs");
    assert_eq!(fs::read_to_string(old_style).unwrap(), "old");
}

#[test]
fn never_writes_through_links_that_leave_the_cache() {
    for link in ["", "blobs", "snapshots", "snapshots/pinned", "partial"] {
        let (sandbox, hub) = (Sandbox::new(), StubHub::new());
        let outside = sandbox.path("work/outside");
        fs::create_dir(&outside).unwrap();
        let target = match link {
            "" => repo(&sandbox),
            "snapshots/pinned" => repo(&sandbox).join("snapshots").join(PINNED),
            "partial" => partial(&sandbox),
            name => repo(&sandbox).join(name),
        };
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        if link == "partial" {
            fs::write(outside.join("victim"), "keep").unwrap();
            symlink(outside.join("victim"), &target).unwrap();
        } else {
            symlink(&outside, &target).unwrap();
        }

        let run = hub.run(&sandbox, &PULL);

        let found: Vec<_> = fs::read_dir(&outside).unwrap().collect();
        if link == "partial" {
            // The planted link is replaced, never written through.
            assert_installed(&sandbox, &run);
            assert_eq!(
                fs::read_to_string(outside.join("victim")).unwrap(),
                "keep"
            );
        } else {
            assert_failed(&run, 7, "CACHE_ERROR");
            assert!(found.is_empty(), "{link}: {found:?}");
        }
    }
}

#[test]
fn unknown_models_are_refused_and_pull_has_help() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());

    for args in [&["models", "pull", "nope"] as &[&str], &["models", "pull"]] {
        assert_failed(&hub.run(&sandbox, args), 2, "INVALID_INPUT");
    }
    assert!(hub.requests().is_empty());
    let help = hub.run(&sandbox, &["models", "pull", "--help"]);
    assert_eq!(help.code, 0);
    assert!(help.stdout.contains("Usage: nocap models pull"));
}
