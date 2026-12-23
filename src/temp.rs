//! Temporary files and the tools writing them, none of which outlive nocap.
//!
//! A signal ends the process without dropping anything, so one thread waits for
//! SIGINT, SIGTERM or SIGHUP, stops the tools still running, removes every
//! temporary directory and then lets the signal kill the process. It never
//! waits for the main thread, which may be deep in native inference. A signal
//! that was already ignored stays ignored.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

struct Owned {
    directories: Vec<PathBuf>,
    tools: Vec<u32>,
    watching: bool,
}

static OWNED: Mutex<Owned> = Mutex::new(Owned {
    directories: Vec::new(),
    tools: Vec::new(),
    watching: false,
});

/// A directory only this user can read, removed when dropped or on a signal.
pub struct Dir(PathBuf);

impl Dir {
    pub fn new() -> io::Result<Self> {
        // Created under the lock, so no signal can fall before it is listed.
        let mut owned = watched()?;
        let path = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?
            .keep();
        owned.directories.push(path.clone());
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let mut owned = lock();
        let _ = fs::remove_dir_all(&self.0);
        owned.directories.retain(|path| *path != self.0);
    }
}

/// Like [`Command::output`], but a signal to nocap also stops the tool.
pub fn output(command: &mut Command) -> io::Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut owned = watched()?;
    let child = command.spawn()?;
    let id = child.id();
    owned.tools.push(id);
    drop(owned);
    let output = child.wait_with_output();
    // Blocks for good if a signal stopped the tool, so no error is reported.
    lock().tools.retain(|tool| *tool != id);
    output
}

fn lock() -> MutexGuard<'static, Owned> {
    OWNED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The lock, with the signal thread started.
fn watched() -> io::Result<MutexGuard<'static, Owned>> {
    let mut owned = lock();
    if !owned.watching {
        let handled = [SIGHUP, SIGINT, SIGTERM]
            .into_iter()
            .filter(|&signal| !ignored(signal));
        let mut signals = Signals::new(handled)?;
        thread::spawn(move || {
            if let Some(signal) = signals.forever().next() {
                // Held until the process ends, so nothing new is created.
                let owned = lock();
                for &tool in &owned.tools {
                    // SAFETY: kill has no memory effects.
                    unsafe { libc::kill(tool as libc::pid_t, libc::SIGKILL) };
                }
                for directory in &owned.directories {
                    let _ = fs::remove_dir_all(directory);
                }
                let _ = signal_hook::low_level::emulate_default_handler(signal);
            }
        });
        owned.watching = true;
    }
    Ok(owned)
}

/// `nohup`, and scripts running a background job, ignore a signal so that it
/// does not end the program. Handling it would undo that.
fn ignored(signal: libc::c_int) -> bool {
    // SAFETY: with no new action, sigaction only writes the current one, for
    // which all zeros is a valid starting value.
    unsafe {
        let mut current: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut current) == 0
            && current.sa_sigaction == libc::SIG_IGN
    }
}
