//! Transcripts on disk, and the locks that make identical requests share one
//! extraction or transcription.
//!
//! One private directory per video, or per local file, holds an entry for each
//! caption track and each transcription, the record of what a video offers (see
//! `youtube`) and the lock files. Anything unreadable, damaged or written by
//! another version is simply not there.
//!
//! Locks are taken in one order, so they cannot deadlock: that of a whole
//! request that may transcribe, then that of reading its captions, which is
//! released before transcribing, then the download lock of the weights, then a
//! job slot (see `slot`).
//!
//! `storage` lists and clears these files by name, so a new kind of entry must
//! be named `<kind>.<key>.json`, with a kind of lowercase letters and `_`.

use std::env;
use std::fs::{self, DirBuilder, File, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::section::Window;
use crate::transcript::Transcript;
use crate::youtube::TrackKind;
use crate::{Error, ErrorCode, progress};

/// Bumped when records change shape or text is processed differently.
const VERSION: u32 = 3;

/// What a request may do with the cache. Authenticated requests never use it,
/// whatever this says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reuse {
    Cached,
    /// Extract again and replace what is cached.
    Refresh,
    /// Neither read nor write.
    Bypass,
}

#[derive(Serialize, Deserialize)]
struct Record<T> {
    version: u32,
    video_id: String,
    data: T,
}

/// How much of the recording an entry's text covers.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Coverage {
    Full,
    /// Seconds of the recording. Without an `end`, to where it ends.
    Partial {
        start: f64,
        end: Option<f64>,
    },
}

impl Coverage {
    /// Of a transcript of `window` in a recording `duration` seconds long.
    pub(crate) fn of(window: Window, duration: Option<f64>) -> Self {
        let to_the_end = window.end.is_infinite() || duration.is_some_and(|d| window.end >= d);
        if window.start <= 0.0 && to_the_end {
            Self::Full
        } else {
            Self::Partial {
                start: window.start,
                end: (!to_the_end).then_some(window.end),
            }
        }
    }

    /// Whether all of `window` is covered.
    pub(crate) fn covers(&self, window: Window, duration: Option<f64>) -> bool {
        let Self::Partial { start, end } = *self else {
            return true;
        };
        let wanted = duration.map_or(window.end, |d| d.min(window.end));
        start <= window.start && end.is_none_or(|end| wanted <= end)
    }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    coverage: Coverage,
    /// `None` records that the track has no text.
    transcript: Option<Transcript>,
}

/// What the process holding a lock leaves for those waiting on it.
#[derive(Serialize, Deserialize)]
enum Outcome {
    Saved,
    Failed(Error),
}

/// The cached data of one video.
pub struct Video {
    directory: PathBuf,
    id: String,
}

impl Video {
    /// `None` when there is nowhere to cache.
    pub fn open(id: &str) -> Option<Self> {
        // In hex, because IDs differ by case and file systems may not.
        let name: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
        Some(Self {
            directory: root()?.join(name),
            id: id.to_owned(),
        })
    }

    pub fn read<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let bytes = fs::read(self.directory.join(name)).ok()?;
        let record: Record<T> = serde_json::from_slice(&bytes).ok()?;
        (record.version == VERSION && record.video_id == self.id).then_some(record.data)
    }

    /// Replace the file atomically. False if the cache cannot be written,
    /// which is no reason to fail a request.
    pub fn write(&self, name: &str, data: impl Serialize) -> bool {
        let record = Record {
            version: VERSION,
            video_id: self.id.clone(),
            data,
        };
        let write = || -> io::Result<()> {
            private_directory(&self.directory)?;
            // Only this user can read a temporary file.
            let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
            file.write_all(&serde_json::to_vec(&record)?)?;
            file.persist(self.directory.join(name))?;
            Ok(())
        };
        write().is_ok()
    }

    /// Every entry of one kind, the newest first.
    pub(crate) fn newest<T: DeserializeOwned>(&self, kind: &str) -> Vec<T> {
        let prefix = format!("{kind}.");
        let mut names: Vec<(SystemTime, String)> = fs::read_dir(&self.directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let written = entry.metadata().ok()?.modified().ok()?;
                (name.starts_with(&prefix) && name.ends_with(".json")).then_some((written, name))
            })
            .collect();
        names.sort_by(|a, b| b.cmp(a));
        names
            .iter()
            .filter_map(|(_, name)| self.read(name))
            .collect()
    }

    /// The complete transcript of one track: `Some(None)` when the track is
    /// known to have no text.
    pub fn transcript(&self, kind: TrackKind, key: &str) -> Option<Option<Transcript>> {
        let entry: Entry = self.read(&entry_name(kind, key))?;
        (entry.coverage == Coverage::Full).then_some(entry.transcript)
    }

    /// Keep a complete transcript of one track, or that it has no text.
    pub fn save_transcript(
        &self,
        kind: TrackKind,
        key: &str,
        transcript: Option<&Transcript>,
    ) -> bool {
        let entry = Entry {
            coverage: Coverage::Full,
            transcript: transcript.cloned(),
        };
        self.write(&entry_name(kind, key), entry)
    }

    /// Answer a request from the cache with `cached`, or else with `extract`,
    /// which also says whether it saved its result. Processes making the same
    /// `request` take turns: whoever waited uses what the first one saved, or
    /// gets its failure rather than repeating its retries. A process that was
    /// killed leaves neither, so the next one extracts.
    pub fn share<T>(
        &self,
        request: &[Option<&str>],
        refresh: bool,
        cached: impl Fn() -> Option<T>,
        extract: impl FnOnce() -> Result<(T, bool), Error>,
    ) -> Result<T, Error> {
        if !refresh && let Some(found) = cached() {
            return Ok(found);
        }
        // Without a lock, requests merely do not wait for each other.
        let Ok((mut lock, waited)) = self.lock(request) else {
            return extract().map(|(result, _)| result);
        };
        // Not to be read by whoever waits for a holder that extracts nothing.
        let clear = |lock: &mut File| lock.set_len(0).and_then(|()| lock.rewind());
        if waited {
            let mut left = Vec::new();
            let _ = lock.read_to_end(&mut left);
            match serde_json::from_slice(&left) {
                Ok(Outcome::Failed(error)) => return Err(error),
                Ok(Outcome::Saved) if refresh => {
                    if let Some(found) = cached() {
                        return Ok(found);
                    }
                }
                _ => {}
            }
        } else {
            let _ = clear(&mut lock);
        }
        // Someone else may have saved it since the first look.
        if !refresh && let Some(found) = cached() {
            return Ok(found);
        }
        let _ = clear(&mut lock);
        let result = extract();
        let outcome = match &result {
            Ok((_, true)) => Some(Outcome::Saved),
            // These depend on the process that had them: its machine or its
            // settings. All come cheaply to the next one.
            Err(error)
                if !matches!(
                    error.code,
                    ErrorCode::MissingDependency
                        | ErrorCode::IoError
                        | ErrorCode::CacheError
                        | ErrorCode::InvalidConfig
                        | ErrorCode::DurationLimit
                        | ErrorCode::UnsupportedPlatform
                        | ErrorCode::ModelUnavailable
                ) =>
            {
                Some(Outcome::Failed(error.clone()))
            }
            _ => None,
        };
        if let Some(outcome) = outcome {
            let _ = serde_json::to_writer(&mut lock, &outcome);
        }
        result.map(|(result, _)| result)
    }

    /// The lock of one request, held until the file is closed, and whether
    /// another process had it first. Everyone must lock the same file, so only
    /// `cache clear` deletes it, and only while holding it.
    fn lock(&self, request: &[Option<&str>]) -> io::Result<(File, bool)> {
        let mut hasher = Sha256::new();
        for part in request {
            // Languages are matched regardless of case.
            hasher.update(part.unwrap_or_default().to_ascii_lowercase());
            hasher.update([0, u8::from(part.is_some())]);
        }
        let name: String = hasher.finalize()[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let path = self.directory.join(format!("{name}.lock"));
        let mut waited = false;
        // Bounded, for a directory that cannot be created for good.
        for _ in 0..100 {
            private_directory(&self.directory)?;
            let file = match File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(&path)
            {
                // `cache clear` removed the directory in between.
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                result => result?,
            };
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => {
                    progress::step("Waiting for an identical request");
                    file.lock()?;
                    waited = true;
                }
                Err(TryLockError::Error(error)) => return Err(error),
            }
            // `cache clear` may have deleted it before it was locked.
            if file.metadata()?.nlink() > 0 {
                return Ok((file, waited));
            }
        }
        Err(io::Error::other("the lock file keeps disappearing"))
    }
}

/// Where transcripts are cached, if anywhere.
pub(crate) fn root() -> Option<PathBuf> {
    let absolute = |name: &str| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let cache = absolute("XDG_CACHE_HOME").or_else(|| Some(absolute("HOME")?.join(".cache")))?;
    Some(cache.join("nocap/transcripts"))
}

fn entry_name(kind: TrackKind, key: &str) -> String {
    format!("{}.{key}.json", kind.as_str())
}

/// Create `directory` and whatever leads to it, for this user only.
fn private_directory(directory: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
}
