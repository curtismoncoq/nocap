//! Shared CLI harness: runs the real `nocap` binary with an isolated
//! environment and a substitute yt-dlp that replays fixtures.
#![allow(dead_code)] // Each test file uses a different subset.

pub mod speech;

use std::fs;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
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
            // No test may reach the real Hub; a stub overrides this.
            .env("NOCAP_TEST_HUB", "http://127.0.0.1:9")
            // Nor the real YouTube, for `doctor --network`.
            .env("NOCAP_TEST_YOUTUBE", "http://127.0.0.1:9")
            // Retry backoff without real waiting.
            .env("NOCAP_TEST_RETRY_UNIT_MS", "1");
        // Background jobs of a script and `nohup` ignore these, and children
        // inherit that.
        // SAFETY: signal is async-signal-safe and touches only the child.
        unsafe {
            command.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                libc::signal(libc::SIGQUIT, libc::SIG_DFL);
                libc::signal(libc::SIGHUP, libc::SIG_DFL);
                Ok(())
            });
        }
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
        let (controller, terminal) = openpty();
        let mut command = self.command();
        command
            .args(args)
            .env("TERM", "xterm")
            .stdout(std::process::Stdio::null())
            .stderr(terminal.try_clone().unwrap());
        let mut child = command.spawn().unwrap();
        assert!(child.wait().unwrap().success());
        // macOS discards unread output once the terminal side is closed, so
        // read while it is still open, up to a marker written after the child
        // has exited. The output is far smaller than the terminal's buffer.
        const END: &[u8] = b"<end>";
        let mut terminal = fs::File::from(terminal);
        terminal.write_all(END).unwrap();
        let mut controller = fs::File::from(controller);
        let mut received = Vec::new();
        while !received.ends_with(END) {
            let mut buffer = [0; 1024];
            let count = controller.read(&mut buffer).unwrap();
            assert_ne!(count, 0, "the terminal closed early");
            received.extend_from_slice(&buffer[..count]);
        }
        received.truncate(received.len() - END.len());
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

/// A new pseudo-terminal: the controlling side and the terminal side.
pub fn openpty() -> (OwnedFd, OwnedFd) {
    let (mut controller, mut terminal) = (0, 0);
    // SAFETY: openpty writes two new descriptors, which are then owned here.
    unsafe {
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
    }
}
