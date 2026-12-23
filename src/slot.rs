//! How many transcriptions run at once, across all processes of this user.
//!
//! Each running one holds an exclusive lock on one file of
//! `$XDG_CACHE_HOME/nocap/jobs`, which the system releases however the process
//! ends. A process starts only while fewer than its own `transcription.jobs`
//! are held, whatever allowed the others to start: one that allows a single
//! job waits for all of them, and one that allows more may join them.
//!
//! Nothing else is locked while a slot is held, so whoever holds one always
//! finishes.

use std::fs::{self, DirBuilder, File, TryLockError};
use std::io;
use std::num::NonZeroUsize;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::thread;
use std::time::Duration;

use crate::{cache, progress};

/// How often a waiting process looks for a free slot.
const POLL: Duration = Duration::from_millis(50);

/// Wait for a slot, held until the file is closed. `None` if there is nowhere
/// to lock, which is no reason to fail a request.
pub(crate) fn wait(jobs: NonZeroUsize) -> Option<File> {
    let directory = cache::root()?.with_file_name("jobs");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .ok()?;
    let mut waiting = false;
    loop {
        if let Some(slot) = free(&directory, jobs).ok()? {
            return Some(slot);
        }
        if !waiting {
            progress::step("Waiting for another transcription to finish");
            waiting = true;
        }
        thread::sleep(POLL);
    }
}

/// A slot, if fewer than `jobs` are taken. Only one process looks at a time.
fn free(directory: &Path, jobs: NonZeroUsize) -> io::Result<Option<File>> {
    let open = |name: &str| {
        File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(directory.join(name))
    };
    let gate = open("gate.lock")?;
    gate.lock()?;
    let (mut running, mut slot) = (0, None);
    // Slots are never deleted, and a new one is made only when all before it
    // are taken, so there are no gaps to look past.
    for number in 0.. {
        let name = format!("{number}.lock");
        let known = fs::exists(directory.join(&name))?;
        if !known && slot.is_some() {
            break;
        }
        let file = open(&name)?;
        match file.try_lock() {
            // Only the first free one is kept locked.
            Ok(()) => {
                slot.get_or_insert(file);
            }
            Err(TryLockError::WouldBlock) => running += 1,
            Err(TryLockError::Error(error)) => return Err(error),
        }
        if !known {
            break;
        }
    }
    Ok(slot.filter(|_| running < jobs.get()))
}
