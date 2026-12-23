//! `cache list` and `cache clear`.
//!
//! Only regular files with the names the transcript cache gives them count, in
//! its own video directories, so anything else stays. Links are never followed.
//! What an entry contains only supplies a title.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::models::size;
use crate::output::one_line;
use crate::{Error, ErrorCode, cache};

/// The output of `cache list`.
pub fn list(json: bool) -> Result<String, Error> {
    let mut transcripts = Vec::new();
    for directory in Directories::find()?.real {
        let mut files = match files(&directory) {
            // Another process cleared it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => result.map_err(|error| unreadable(&directory, &error))?,
        };
        if files.is_empty() {
            continue;
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let title = files
            .iter()
            .filter(|file| !file.lock)
            .find_map(|file| title(&file.path));
        let bytes: u64 = files.iter().map(|file| file.size).sum();
        transcripts.push((id(&directory), title, bytes));
    }
    let total: u64 = transcripts.iter().map(|(.., bytes)| bytes).sum();

    if json {
        let transcripts: Vec<_> = transcripts
            .iter()
            .map(|(id, title, bytes)| json!({ "id": id, "title": title, "size_bytes": bytes }))
            .collect();
        let document = json!({
            "version": 1,
            "kind": "cache",
            "transcripts": transcripts,
            "size_bytes": total,
        });
        return Ok(format!("{document}\n"));
    }
    if transcripts.is_empty() {
        return Ok("No cached transcripts.\n".to_owned());
    }
    let mut out = String::new();
    for (id, title, bytes) in transcripts {
        let title = title.map(|title| one_line(&without_escapes(&title)));
        let title = title
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "(no title)".to_owned());
        out.push_str(&format!(
            "{}  {}  {title}\n",
            one_line(&without_escapes(&id)),
            size(bytes)
        ));
    }
    out.push_str(&format!("\nTotal: {}\n", size(total)));
    Ok(out)
}

#[derive(Default)]
struct Clearing {
    removed: bool,
    /// Bytes the file system got back.
    freed: u64,
    /// What was left on purpose, and why.
    retained: Vec<String>,
    failed: Vec<String>,
}

/// The output of `cache clear`.
pub fn clear() -> Result<String, Error> {
    let directories = Directories::find()?;
    let mut clearing = Clearing::default();
    for link in directories.links {
        clearing.retained.push(format!(
            "{} is a symbolic link, which nocap does not delete through",
            link.display()
        ));
    }
    for directory in directories.real {
        // Not found means that another `cache clear` got there first.
        if let Err(error) = clearing.video(&directory)
            && error.kind() != io::ErrorKind::NotFound
        {
            clearing.fail(&directory, &error);
        }
    }

    if !clearing.failed.is_empty() {
        return Err(Error::new(
            ErrorCode::CacheError,
            format!(
                "cleared only part of the transcript cache, freeing {}; could not remove {}",
                size(clearing.freed),
                clearing.failed.join(", ")
            ),
            "Check the permissions of the transcript cache.",
        ));
    }
    if !clearing.removed && clearing.retained.is_empty() {
        return Ok("Nothing to clear.\n".to_owned());
    }
    let mut out = format!(
        "Cleared the transcript cache, freeing {}.\n",
        size(clearing.freed)
    );
    for reason in clearing.retained {
        out.push_str(&format!("Retained: {reason}\n"));
    }
    Ok(out)
}

impl Clearing {
    /// Empty one video directory, unless another process is working in it.
    fn video(&mut self, directory: &Path) -> io::Result<()> {
        // Listed before the locks: whoever is writing one of these temporary
        // files took its lock first, so the second listing has that lock.
        let data = files(directory)?;
        let mut locks = Vec::new();
        for found in files(directory)?.into_iter().filter(|file| file.lock) {
            let file = File::options()
                .write(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&found.path)?;
            match file.try_lock() {
                Ok(()) => {
                    // Whoever finds this taken before it is deleted must not
                    // read an old failure as the outcome of a wait.
                    file.set_len(0)?;
                    locks.push((found, file));
                }
                Err(fs::TryLockError::WouldBlock) => {
                    self.retained.push(format!(
                        "{} is in use by another nocap; run `nocap cache clear` again when it \
                         finishes",
                        one_line(&without_escapes(&id(directory)))
                    ));
                    return Ok(());
                }
                Err(fs::TryLockError::Error(error)) => return Err(error),
            }
        }
        for found in data.iter().filter(|file| !file.lock) {
            self.delete(&found.path, found.size);
        }
        // Deleted while held: see `cache::Video::share`.
        for (found, _held) in &locks {
            self.delete(&found.path, found.size);
        }
        // Fails, rightly, if anything else is in it.
        let _ = fs::remove_dir(directory);
        Ok(())
    }

    fn delete(&mut self, path: &Path, size: u64) {
        match fs::remove_file(path) {
            Ok(()) => {
                self.removed = true;
                self.freed += size;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => self.fail(path, &error),
        }
    }

    fn fail(&mut self, path: &Path, error: &io::Error) {
        self.failed.push(format!("{} ({error})", path.display()));
    }
}

/// The video directories, which are named for their video IDs in hex.
#[derive(Default)]
struct Directories {
    real: Vec<PathBuf>,
    links: Vec<PathBuf>,
}

impl Directories {
    fn find() -> Result<Self, Error> {
        let root = cache::root().ok_or_else(|| {
            Error::new(
                ErrorCode::CacheError,
                "cannot locate the transcript cache",
                "Set HOME or XDG_CACHE_HOME.",
            )
        })?;
        let fail = |error: io::Error| unreadable(&root, &error);
        let mut found = Self::default();
        match fs::symlink_metadata(&root) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(found),
            Err(error) => return Err(fail(error)),
            Ok(metadata) if metadata.is_symlink() => {
                return Err(Error::new(
                    ErrorCode::CacheError,
                    format!("{} is a symbolic link", root.display()),
                    "nocap does not list or clear through links; manage its target yourself.",
                ));
            }
            Ok(_) => {}
        }
        for entry in fs::read_dir(&root).map_err(fail)? {
            let entry = entry.map_err(fail)?;
            let name = entry.file_name();
            let name = name.as_encoded_bytes();
            if name.is_empty() || name.len() % 2 != 0 || !name.iter().all(|&b| is_hex(b)) {
                continue;
            }
            let kind = entry.file_type().map_err(fail)?;
            if kind.is_dir() {
                found.real.push(entry.path());
            } else if kind.is_symlink() {
                found.links.push(entry.path());
            }
        }
        found.real.sort();
        Ok(found)
    }
}

struct Found {
    path: PathBuf,
    /// Bytes deleting it frees.
    size: u64,
    lock: bool,
}

/// The files of one video directory that the cache created: `video.json`,
/// entries named `<kind>.<key>.json`, locks, and the temporary files of
/// writes that were killed.
fn files(directory: &Path) -> io::Result<Vec<Found>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let lock = name
            .strip_suffix(".lock")
            .is_some_and(|stem| stem.len() == 32 && stem.bytes().all(is_hex));
        let data = name == "video.json"
            || name
                .strip_suffix(".json")
                .and_then(|stem| stem.split_once('.'))
                .is_some_and(|(kind, key)| {
                    !kind.is_empty()
                        && kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                        && !key.is_empty()
                })
            || name.strip_prefix(".tmp").is_some_and(|random| {
                random.len() == 6 && random.bytes().all(|b| b.is_ascii_alphanumeric())
            });
        if !lock && !data {
            continue;
        }
        // Does not follow a link.
        let metadata = match entry.metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if metadata.is_file() {
            found.push(Found {
                path: entry.path(),
                // Removing one of several names of a file frees nothing.
                size: if metadata.nlink() == 1 {
                    metadata.len()
                } else {
                    0
                },
                lock,
            });
        }
    }
    Ok(found)
}

fn is_hex(byte: u8) -> bool {
    matches!(byte, b'0'..=b'9' | b'a'..=b'f')
}

/// The video ID a directory is named for.
fn id(directory: &Path) -> String {
    let name = directory.file_name().unwrap_or_default().to_string_lossy();
    let bytes: Option<Vec<u8>> = (0..name.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(name.get(i..i + 2)?, 16).ok())
        .collect();
    bytes
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_else(|| name.into_owned())
}

/// The title an entry holds, whatever its version and kind.
fn title(path: &Path) -> Option<String> {
    let record: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    Some(
        record
            .pointer("/data/transcript/title")?
            .as_str()?
            .to_owned(),
    )
}

/// Without whole terminal escape sequences, so that dropping control
/// characters afterwards leaves none of their parameters behind.
fn without_escapes(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        // The second character of `ESC x`, also spelled as one C1 character.
        let introducer = match c {
            '\u{1b}' => chars.next(),
            '\u{9b}' => Some('['),
            '\u{9d}' => Some(']'),
            _ => {
                out.push(c);
                continue;
            }
        };
        match introducer {
            // A control sequence ends at its first letter or symbol.
            Some('[') => {
                chars.find(|c| matches!(c, '@'..='~'));
            }
            // An operating system command ends at BEL or ST.
            Some(']') => {
                let end = chars.find(|c| matches!(c, '\u{7}' | '\u{1b}' | '\u{9c}'));
                if end == Some('\u{1b}') {
                    chars.next();
                }
            }
            _ => {}
        }
    }
    out
}

fn unreadable(path: &Path, error: &io::Error) -> Error {
    Error::new(
        ErrorCode::CacheError,
        format!("cannot read {}: {error}", path.display()),
        "Check the permissions of the transcript cache.",
    )
}
