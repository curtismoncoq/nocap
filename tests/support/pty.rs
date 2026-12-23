//! Drives an interactive command through a pseudo-terminal: stdin and stderr
//! are the terminal, stdout stays a pipe.
#![allow(dead_code)] // Each test file uses a different subset.

use std::fs::File;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::support::{Run, openpty};

const END: &str = "<end>";
const PATIENCE: Duration = Duration::from_secs(30);

pub struct Terminal {
    child: Child,
    controller: File,
    /// Held open: macOS discards unread output once this side is closed.
    terminal: File,
    output: mpsc::Receiver<Vec<u8>>,
    /// Everything received, and how much of it `expect` has consumed.
    seen: String,
    read: usize,
}

impl Terminal {
    pub fn spawn(mut command: Command) -> Self {
        let (controller, terminal) = openpty();
        let child = command
            .env("TERM", "xterm")
            .stdin(terminal.try_clone().unwrap())
            .stdout(Stdio::piped())
            .stderr(terminal.try_clone().unwrap())
            .spawn()
            .unwrap();
        let (send, output) = mpsc::channel();
        let mut reader = File::from(controller.try_clone().unwrap());
        thread::spawn(move || {
            let mut buffer = [0; 1024];
            while let Ok(count @ 1..) = reader.read(&mut buffer) {
                if send.send(buffer[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            controller: File::from(controller),
            terminal: File::from(terminal),
            output,
            seen: String::new(),
            read: 0,
        }
    }

    /// Wait until `text` appears after what was last expected.
    pub fn expect(&mut self, text: &str) {
        loop {
            if let Some(at) = self.seen[self.read..].find(text) {
                self.read += at + text.len();
                return;
            }
            let bytes = self
                .output
                .recv_timeout(PATIENCE)
                .unwrap_or_else(|_| panic!("never saw {text:?} in:\n{}", &self.seen[self.read..]));
            self.seen.push_str(&String::from_utf8_lossy(&bytes));
        }
    }

    pub fn answer(&mut self, line: &str) {
        self.send(&format!("{line}\n"));
    }

    /// Ctrl-D at the start of a line, which ends standard input.
    pub fn end_input(&mut self) {
        self.send("\x04");
    }

    pub fn interrupt(&mut self) {
        // SAFETY: signalling our own child, which has not been waited for.
        unsafe { libc::kill(self.child.id() as i32, libc::SIGINT) };
    }

    fn send(&mut self, text: &str) {
        self.controller.write_all(text.as_bytes()).unwrap();
    }

    /// Wait for the exit; `stderr` is everything the terminal showed.
    pub fn finish(mut self) -> Run {
        // Drain while waiting, so a long output cannot block the child.
        let mut status = None;
        let deadline = std::time::Instant::now() + PATIENCE;
        while status.is_none() {
            assert!(std::time::Instant::now() < deadline, "nocap did not exit");
            status = self.child.try_wait().unwrap();
            while let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(5)) {
                self.seen.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
        self.terminal.write_all(END.as_bytes()).unwrap();
        self.expect(END);
        let mut stdout = String::new();
        self.child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        Run {
            // -1 for death by signal.
            code: status.unwrap().code().unwrap_or(-1),
            stdout,
            stderr: self.seen.replace(END, "").replace("\r\n", "\n"),
        }
    }
}
