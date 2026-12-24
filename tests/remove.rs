//! `nocap models remove` against a synthetic Hub cache: what goes, what stays,
//! and how much space really came back.
#![cfg(debug_assertions)]

#[path = "support/stub_hub.rs"]
mod stub_hub;
mod support;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use stub_hub::*;
use support::{Run, Sandbox};

const WARNING: &str = "Warning: other apps share the Hugging Face Hub cache and may need \
                       to download these weights again.\n";
const XET: &str = "0b41922a0b41922a0b41922a0b41922a0b41922a0b41922a0b41922a0b41922a";
const OTHER_REPO: &str = "models--someone--else";

fn remove(sandbox: &Sandbox) -> Run {
    StubHub::new().run(sandbox, &["models", "remove", NANO])
}

fn assert_removed(run: &Run, freed: &str) {
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{}", run.stderr);
    assert!(
        run.stdout
            .starts_with(&format!("{NANO}: removed, freeing {freed}\n{WARNING}")),
        "{}",
        run.stdout
    );
}

fn assert_nothing_to_remove(run: &Run) {
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{}", run.stderr);
    assert_eq!(
        run.stdout,
        format!("{NANO}: not installed; nothing removed\n")
    );
}

fn write(path: impl AsRef<Path>, contents: &str) -> PathBuf {
    let path = path.as_ref();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
    path.to_owned()
}

fn link(target: impl AsRef<Path>, path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    symlink(target, path).unwrap();
    path.to_owned()
}

fn gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err()
}

fn kept(paths: &[PathBuf]) {
    for path in paths {
        assert!(!gone(path), "{} was deleted", path.display());
    }
}

/// The Hub layout of an installed model.
fn install(sandbox: &Sandbox) -> (PathBuf, PathBuf) {
    let blob = write(blob(sandbox), WEIGHTS);
    let file = link(format!("../../blobs/{SHA256}"), snapshot_file(sandbox));
    (file, blob)
}

#[test]
fn deletes_the_weights_and_their_links_and_nothing_else() {
    let sandbox = Sandbox::new();
    let (file, blob) = install(&sandbox);
    let repo = repo(&sandbox);
    let hub = sandbox.path("hf/hub");
    let lock = write(lock(&sandbox), "");
    write(repo.join("refs/main"), PINNED);
    // Another revision holding the same weights under another name, next to a
    // different file of its own.
    let twin = link(
        format!("../../blobs/{SHA256}"),
        repo.join("snapshots").join(OTHER).join("renamed.gguf"),
    );
    let others_blob = write(repo.join("blobs").join("c".repeat(64)), "other weights");
    let others_file = link(
        format!("../../blobs/{}", "c".repeat(64)),
        repo.join("snapshots").join(OTHER).join("other.gguf"),
    );
    let survivors = [
        others_blob,
        others_file,
        lock,
        write(repo.join("refs/other"), OTHER),
        write(repo.join("refs/empty"), ""),
        write(
            repo.join("blobs")
                .join(format!("{SHA256}.0badcafe.incomplete")),
            WEIGHTS,
        ),
        write(
            repo.join("blobs").join(format!("{SHA256}.incomplete")),
            WEIGHTS,
        ),
        write(hub.join(OTHER_REPO).join("blobs").join(SHA256), WEIGHTS),
        link(
            format!("../../blobs/{SHA256}"),
            hub.join(OTHER_REPO)
                .join("snapshots")
                .join(PINNED)
                .join(FILE),
        ),
        write(hub.join(".locks").join(OTHER_REPO).join("x.lock"), ""),
        write(sandbox.path("work").join(FILE), WEIGHTS),
    ];

    let run = remove(&sandbox);

    assert_removed(&run, "17 B");
    assert_eq!(run.stdout.lines().count(), 2, "{}", run.stdout);
    for path in [&file, &blob, &twin, &repo.join("refs/main")] {
        assert!(gone(path), "{} is still there", path.display());
    }
    assert!(gone(file.parent().unwrap()), "the emptied snapshot stays");
    kept(&survivors);

    assert_nothing_to_remove(&remove(&sandbox));
}

#[test]
fn removing_what_was_never_pulled_creates_nothing() {
    let sandbox = Sandbox::new();

    assert_nothing_to_remove(&remove(&sandbox));
    assert!(gone(&sandbox.path("hf/hub")));
}

#[test]
fn a_pulled_model_can_be_removed_along_with_a_partial_download() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    let run = hub.run(&sandbox, &["models", "pull", NANO, "--quiet"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    write(partial(&sandbox), "tiny");

    let run = hub.run(&sandbox, &["models", "remove", "cohere-2-nano"]);

    assert_removed(&run, "21 B");
    for path in [snapshot_file(&sandbox), blob(&sandbox), partial(&sandbox)] {
        assert!(gone(&path), "{}", path.display());
    }
}

#[test]
fn space_still_held_by_a_hard_link_is_not_counted() {
    let sandbox = Sandbox::new();
    let (_, blob) = install(&sandbox);
    fs::hard_link(&blob, sandbox.path("work/kept.gguf")).unwrap();

    assert_removed(&remove(&sandbox), "0 B");
}

/// The layout newer Hub clients use: the repository's blob links into a store
/// shared by the whole cache, which lists who links to each entry.
struct Store {
    file: PathBuf,
    refs: PathBuf,
}

fn shared(sandbox: &Sandbox, references: &[&str]) -> Store {
    let store = sandbox.path("hf/hub/blobs");
    write(store.join(".huggingface-shared-blobs"), "1\n");
    let file = write(store.join("0b").join(XET), WEIGHTS);
    let ours = format!("{REPO}/blobs/{SHA256}");
    link(format!("../../blobs/0b/{XET}"), blob(sandbox));
    link(format!("../../blobs/{SHA256}"), snapshot_file(sandbox));
    let mut lines = format!("{ours}\n");
    for reference in references {
        lines += &format!("{reference}\n");
    }
    let refs = write(store.join("0b").join(format!("{XET}.refs")), &lines);
    Store { file, refs }
}

#[test]
fn a_shared_blob_nobody_else_lists_is_freed() {
    let sandbox = Sandbox::new();
    // A stale entry, naming a repository that no longer links here.
    let store = shared(&sandbox, &[&format!("{OTHER_REPO}/blobs/{SHA256}")]);

    assert_removed(&remove(&sandbox), "17 B");

    assert!(gone(&store.file) && gone(&store.refs) && gone(&blob(&sandbox)));
    // The lock Hub clients share stays.
    kept(&[store.file.with_file_name(format!("{XET}.lock"))]);
}

#[test]
fn a_shared_blob_another_repository_links_to_is_retained() {
    let sandbox = Sandbox::new();
    let theirs = format!("{OTHER_REPO}/blobs/{SHA256}");
    let store = shared(&sandbox, &[&theirs]);
    let link = link(
        format!("../../blobs/0b/{XET}"),
        sandbox.path("hf/hub").join(&theirs),
    );
    fs::set_permissions(&store.refs, fs::Permissions::from_mode(0o640)).unwrap();

    let run = remove(&sandbox);

    assert_removed(&run, "0 B");
    let mode = fs::metadata(&store.refs).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    assert!(
        run.stdout.contains("Retained: ") && run.stdout.contains(&theirs),
        "{}",
        run.stdout
    );
    kept(&[store.file.clone(), link]);
    assert!(gone(&blob(&sandbox)) && gone(&snapshot_file(&sandbox)));
    assert_eq!(
        fs::read_to_string(store.refs).unwrap(),
        format!("{theirs}\n")
    );
}

#[test]
fn a_shared_blob_is_never_deleted_without_a_trustworthy_reference_list() {
    type Damage = fn(&Sandbox, &Store);
    let cases: [(&str, Damage); 7] = [
        ("missing", |_, store| fs::remove_file(&store.refs).unwrap()),
        ("unreadable", |_, store| {
            fs::set_permissions(&store.refs, fs::Permissions::from_mode(0o000)).unwrap();
        }),
        ("not text", |_, store| {
            fs::write(&store.refs, [0xff, 0xfe]).unwrap()
        }),
        ("nonsense", |_, store| {
            fs::write(&store.refs, "../../x\n").unwrap()
        }),
        ("a link", |sandbox, store| {
            let elsewhere = write(sandbox.path("work/refs"), "");
            fs::remove_file(&store.refs).unwrap();
            symlink(elsewhere, &store.refs).unwrap();
        }),
        ("unmarked store", |sandbox, _| {
            fs::remove_file(sandbox.path("hf/hub/blobs/.huggingface-shared-blobs")).unwrap();
        }),
        ("planted lock", |sandbox, store| {
            let victim = sandbox.path("work/victim");
            symlink(victim, store.file.with_file_name(format!("{XET}.lock"))).unwrap();
        }),
    ];
    for (name, damage) in cases {
        let sandbox = Sandbox::new();
        let store = shared(&sandbox, &[]);
        damage(&sandbox, &store);

        let run = remove(&sandbox);

        assert_removed(&run, "0 B");
        assert!(run.stdout.contains("Retained: "), "{name}: {}", run.stdout);
        kept(&[store.file]);
        assert!(gone(&sandbox.path("work/victim")), "{name}");
    }
}

#[test]
fn a_blob_link_to_somewhere_else_in_the_cache_only_loses_the_link() {
    let sandbox = Sandbox::new();
    let theirs = write(
        sandbox
            .path("hf/hub")
            .join(OTHER_REPO)
            .join("blobs")
            .join(SHA256),
        WEIGHTS,
    );
    link(&theirs, blob(&sandbox));
    link(format!("../../blobs/{SHA256}"), snapshot_file(&sandbox));

    let run = remove(&sandbox);

    assert_removed(&run, "0 B");
    assert!(run.stdout.contains("Retained: "), "{}", run.stdout);
    kept(&[theirs]);
    assert!(gone(&blob(&sandbox)));
}

#[test]
fn never_deletes_outside_the_cache() {
    let sandbox = Sandbox::new();
    let outside = write(sandbox.path("work/outside").join(FILE), WEIGHTS);
    let repo = repo(&sandbox);
    // A snapshot file, a blob, and a whole snapshot leading out of the cache.
    let file = link(&outside, snapshot_file(&sandbox));
    let blob = link(&outside, blob(&sandbox));
    let snapshot = link(
        outside.parent().unwrap(),
        repo.join("snapshots").join(OTHER),
    );

    assert_nothing_to_remove(&remove(&sandbox));
    kept(&[outside, file, blob, snapshot]);
}

#[test]
fn refuses_to_delete_through_linked_cache_directories() {
    for name in ["", "blobs", "snapshots"] {
        for inside in [false, true] {
            let sandbox = Sandbox::new();
            install(&sandbox);
            // Move the directory away, outside the cache or into another
            // model's part of it, and leave a link behind.
            let directory = match name {
                "" => repo(&sandbox),
                name => repo(&sandbox).join(name),
            };
            let target = if inside {
                sandbox.path("hf/hub").join(OTHER_REPO)
            } else {
                sandbox.path("work/moved")
            };
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::rename(&directory, &target).unwrap();
            link(&target, &directory);
            let held = fs::read_dir(&target).unwrap().count();

            let run = remove(&sandbox);

            assert_eq!((run.code, run.stdout.as_str()), (7, ""), "{name} {inside}");
            assert!(
                run.stderr.starts_with("error[CACHE_ERROR]: "),
                "{}",
                run.stderr
            );
            assert_eq!(fs::read_dir(&target).unwrap().count(), held, "{name}");
        }
    }
}

#[test]
fn a_snapshot_linked_to_another_models_snapshot_is_left_alone() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    let theirs = sandbox.path("hf/hub").join(OTHER_REPO);
    let blob = write(theirs.join("blobs").join(SHA256), WEIGHTS);
    let file = link(
        format!("../../blobs/{SHA256}"),
        theirs.join("snapshots").join(PINNED).join(FILE),
    );
    link(
        file.parent().unwrap(),
        repo(&sandbox).join("snapshots").join(OTHER),
    );

    assert_removed(&remove(&sandbox), "17 B");

    kept(&[file, blob]);
}

#[test]
fn a_lock_held_by_another_client_protects_the_weights() {
    let sandbox = Sandbox::new();
    let (file, blob) = install(&sandbox);
    fs::create_dir_all(lock(&sandbox).parent().unwrap()).unwrap();
    let held = fs::File::create(lock(&sandbox)).unwrap();
    held.lock().unwrap();

    let run = remove(&sandbox);

    assert_eq!((run.code, run.stdout.as_str()), (7, ""));
    assert!(
        run.stderr.starts_with("error[CACHE_ERROR]: "),
        "{}",
        run.stderr
    );
    kept(&[file, blob]);
    drop(held);
    assert_removed(&remove(&sandbox), "17 B");
}

#[test]
fn an_active_download_is_left_to_finish() {
    let (sandbox, hub) = (Sandbox::new(), StubHub::new());
    hub.script(&[Get::Stall(7)]);
    let child = hub
        .command(&sandbox)
        .args(["models", "pull", NANO, "--quiet"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until("seven bytes are on disk", || {
        fs::metadata(partial(&sandbox)).is_ok_and(|m| m.len() == 7)
    });

    let run = remove(&sandbox);

    assert_eq!(run.code, 7, "{}", run.stdout);
    kept(&[partial(&sandbox)]);
    hub.release();
    assert_eq!(finished(child.wait_with_output().unwrap()).code, 0);
    assert_eq!(
        fs::read_to_string(snapshot_file(&sandbox)).unwrap(),
        WEIGHTS
    );
}

#[test]
fn needs_a_known_model_and_has_help() {
    let sandbox = Sandbox::new();

    for args in [
        &["models", "remove", "nope"] as &[&str],
        &["models", "remove"],
    ] {
        let run = sandbox.run(args);
        assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{args:?}");
        assert!(
            run.stderr.starts_with("error[INVALID_INPUT]: "),
            "{}",
            run.stderr
        );
    }
    let help = sandbox.run(&["models", "remove", "--help"]);
    assert_eq!(help.code, 0);
    assert!(help.stdout.contains("Usage: nocap models remove"));
}
