//! Shared CLI harness: runs the real `nocap` binary with an isolated
//! environment and a substitute yt-dlp that replays fixtures.
#![allow(dead_code)] // Each test file uses a different subset.

use std::fs;
use std::io::Read;
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

pub struct Sandbox {
    root: TempDir,
}

#[derive(Debug)]
pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Sandbox {
    /// An isolated environment with the substitute yt-dlp as the only tool on PATH.
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for dir in [
            "bin", "home", "config", "cache", "data", "hf", "tmp", "work", "fake",
        ] {
            fs::create_dir(root.path().join(dir)).unwrap();
        }
        let sandbox = Self { root };
        // A symlink, not a copy: executing a file that a parallel test has
        // just written can fail with "text file busy".
        std::os::unix::fs::symlink(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake-yt-dlp"),
            sandbox.path("bin/yt-dlp"),
        )
        .unwrap();
        sandbox
    }

    /// A sandbox whose yt-dlp replays `tests/fixtures/<name>/`.
    pub fn with_fixture(name: &str) -> Self {
        let sandbox = Self::new();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        for entry in fs::read_dir(fixture).unwrap() {
            let entry = entry.unwrap();
            let target = sandbox.path("fake").join(entry.file_name());
            fs::copy(entry.path(), target).unwrap();
        }
        sandbox
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    /// Write or replace a file the substitute yt-dlp reads.
    pub fn fake(&self, name: &str, contents: &str) {
        fs::write(self.path("fake").join(name), contents).unwrap();
    }

    /// Make the nth yt-dlp invocation fail with this stderr.
    pub fn fail_attempt(&self, n: usize, stderr: &str) {
        self.fake(&format!("attempt.{n}.stderr"), stderr);
        self.fake(&format!("attempt.{n}.exit"), "1");
    }

    /// The command under test, for tests that need to adjust it.
    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_nocap"));
        command
            .env_clear()
            .current_dir(self.path("work"))
            .env("PATH", self.path("bin"))
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("HF_HOME", self.path("hf"))
            .env("TMPDIR", self.path("tmp"))
            .env("NOCAP_FAKE_DIR", self.path("fake"))
            // Retry backoff without real waiting.
            .env("NOCAP_RETRY_UNIT_MS", "1");
        command
    }

    pub fn run(&self, args: &[&str]) -> Run {
        let output = self.command().args(args).output().unwrap();
        Run {
            code: output.status.code().expect("nocap was killed by a signal"),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    /// Run with stderr connected to a pseudo-terminal and return what it received.
    pub fn stderr_on_terminal(&self, args: &[&str]) -> String {
        let (mut controller, mut terminal) = (0, 0);
        // SAFETY: openpty writes two new descriptors, which are then owned here.
        let (controller, terminal) = unsafe {
            let status = libc::openpty(
                &mut controller,
                &mut terminal,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            assert_eq!(status, 0, "openpty failed");
            (
                OwnedFd::from_raw_fd(controller),
                OwnedFd::from_raw_fd(terminal),
            )
        };
        let mut command = self.command();
        command
            .args(args)
            .env("TERM", "xterm")
            .stdout(std::process::Stdio::null())
            .stderr(terminal.try_clone().unwrap());
        let mut child = command.spawn().unwrap();
        // macOS discards unread output once the terminal side is closed, so
        // keep it open here until the child has exited. The output is far
        // smaller than the terminal's buffer.
        assert!(child.wait().unwrap().success());
        drop((command, terminal));
        let mut received = Vec::new();
        // Linux reports the closed terminal as an error after the last byte.
        let _ = fs::File::from(controller).read_to_end(&mut received);
        String::from_utf8(received).unwrap()
    }

    /// The arguments of every yt-dlp invocation, in order.
    pub fn calls(&self) -> Vec<Vec<String>> {
        (1..)
            .map(|n| self.path(&format!("fake/calls/{n}/argv")))
            .map_while(|path| fs::read_to_string(path).ok())
            .map(|argv| argv.split_terminator('\0').map(String::from).collect())
            .collect()
    }
}
