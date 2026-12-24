//! Progress on stderr. Silent until [`enable`] is called.

use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicU8, Ordering};

const SILENT: u8 = 0;
/// One line per step.
const PLAIN: u8 = 1;
/// One status line, redrawn in place.
const TERMINAL: u8 = 2;
const CLEAR: &str = "\r\x1b[2K";

static MODE: AtomicU8 = AtomicU8::new(SILENT);

pub fn enable() {
    let dumb = std::env::var_os("TERM").is_some_and(|term| term == "dumb");
    let mode = if io::stderr().is_terminal() && !dumb {
        TERMINAL
    } else {
        PLAIN
    };
    MODE.store(mode, Ordering::Relaxed);
}

pub fn step(message: &str) {
    match MODE.load(Ordering::Relaxed) {
        PLAIN => write(&format!("{message}\n")),
        TERMINAL => write(&format!("{CLEAR}{message}…")),
        _ => {}
    }
}

/// Remove the status line before anything else is printed.
pub fn finish() {
    if MODE.load(Ordering::Relaxed) == TERMINAL {
        write(CLEAR);
    }
}

fn write(text: &str) {
    // Losing progress is not a failure.
    let _ = io::stderr().write_all(text.as_bytes());
}
